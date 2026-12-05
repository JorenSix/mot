use mlua::prelude::*;
use mlua::{HookTriggers, VmState};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct LuaProcessor {
    lua: Lua,
}

impl LuaProcessor {
    /// Create a new Lua processor and load a script file
    pub fn new(script_path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        Self::new_with_running(script_path, Arc::new(AtomicBool::new(true)))
    }

    /// Loads a script with cancellation active during initialization and processing.
    /// Initialization also has a two-second execution budget.
    pub fn new_with_running(script_path: &str, running: Arc<AtomicBool>) -> Result<Self, Box<dyn std::error::Error>> {
        let lua = Lua::new();
        let script_content = fs::read_to_string(script_path)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let loading_flag = running.clone();
        lua.set_hook(HookTriggers::new().every_nth_instruction(10_000), move |_, _| {
            if !loading_flag.load(Ordering::Relaxed) {
                Err(LuaError::RuntimeError("Lua script interrupted: the flow was stopped".into()))
            } else if std::time::Instant::now() >= deadline {
                Err(LuaError::RuntimeError("Lua script initialization exceeded two seconds".into()))
            } else {
                Ok(VmState::Continue)
            }
        })?;
        lua.load(&script_content).exec()?;
        let _: LuaFunction = lua.globals().get("process_midi")?;
        let processor = LuaProcessor { lua };
        processor.stop_when_cleared(running)?;
        Ok(processor)
    }

    /// Interrupts a running script, for example one stuck in an endless loop,
    /// once `running` becomes false. The interrupted call returns an error.
    pub fn stop_when_cleared(&self, running: Arc<AtomicBool>) -> LuaResult<()> {
        self.lua.set_hook(HookTriggers::new().every_nth_instruction(10_000), move |_, _| {
            if running.load(Ordering::Relaxed) {
                Ok(VmState::Continue)
            } else {
                Err(LuaError::RuntimeError("Lua script interrupted: the flow was stopped".into()))
            }
        })
    }

    /// Process a MIDI message through the Lua script
    /// Returns a vector of processed MIDI messages (can be empty, single, or multiple messages)
    pub fn process_message(&self, message: &[u8]) -> LuaResult<Vec<Vec<u8>>> {
        // Get the process_midi function from Lua
        let process_fn: LuaFunction = self.lua.globals().get("process_midi")?;
        
        // Convert message to Lua table
        let message_table = self.lua.create_table()?;
        for (i, &byte) in message.iter().enumerate() {
            message_table.set(i + 1, byte)?; // Lua uses 1-based indexing
        }
        
        // Call the Lua function with the message
        let result: LuaValue = process_fn.call(message_table)?;
        
        match result {
            LuaValue::Nil => Ok(Vec::new()),
            LuaValue::Table(table) => {
                let values = dense_values(table)?;
                match values.first() {
                    None => Ok(Vec::new()),
                    Some(LuaValue::Integer(_) | LuaValue::Number(_)) => {
                        Ok(vec![midi_bytes(values)?])
                    }
                    Some(LuaValue::Table(_)) => values.into_iter().map(|value| {
                        match value {
                            LuaValue::Table(table) => midi_bytes(dense_values(table)?),
                            _ => Err(invalid_result()),
                        }
                    }).collect(),
                    _ => Err(invalid_result()),
                }
            }
            _ => Err(invalid_result()),
        }
    }
}

fn invalid_result() -> LuaError {
    LuaError::RuntimeError(
        "process_midi must return nil, a dense table of bytes, or a dense array of byte tables".into(),
    )
}

fn dense_values(table: LuaTable) -> LuaResult<Vec<LuaValue>> {
    let mut entries = Vec::new();
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair?;
        match key {
            LuaValue::Integer(index) if index > 0 => entries.push((index, value)),
            _ => return Err(invalid_result()),
        }
    }
    entries.sort_unstable_by_key(|(index, _)| *index);
    if entries.iter().enumerate().any(|(i, (index, _))| *index != (i + 1) as i64) {
        return Err(invalid_result());
    }
    Ok(entries.into_iter().map(|(_, value)| value).collect())
}

fn midi_bytes(values: Vec<LuaValue>) -> LuaResult<Vec<u8>> {
    values.into_iter().map(|value| match value {
        LuaValue::Integer(n) if (0..=255).contains(&n) => Ok(n as u8),
        LuaValue::Number(n) if n.fract() == 0.0 && (0.0..=255.0).contains(&n) => Ok(n as u8),
        _ => Err(invalid_result()),
    }).collect()

}

#[cfg(test)]
mod baseline_tests {
    use super::*;

    #[test]
    fn bundled_scripts_load_and_process_midi_under_lua_54() {
        for name in [
            "arpeggiator.lua", "cc_to_pitch_bend.lua", "channel_router.lua",
            "chord_generator.lua", "example_processor.lua", "passthrough.lua",
            "test.lua", "velocity_filter.lua",
        ] {
            let path = format!("{}/../../scripts/{name}", env!("CARGO_MANIFEST_DIR"));
            let processor = LuaProcessor::new(&path).unwrap();
            assert_eq!(processor.lua.globals().get::<String>("_VERSION").unwrap(), "Lua 5.4");
            for message in [&[0x90, 60, 100][..], &[0x80, 60, 0], &[0xb0, 80, 64]] {
                processor.process_message(message).unwrap();
            }
        }
    }

    #[test]
    fn passthrough_preserves_midi_message() {
        let processor = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/passthrough.lua")).unwrap();
        assert_eq!(processor.process_message(&[0x90, 60, 100]).unwrap(), vec![vec![0x90, 60, 100]]);
    }

    #[test]
    fn chord_script_generates_notes_and_releases() {
        let processor = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/chord_generator.lua")).unwrap();
        let on = processor.process_message(&[0x90, 60, 100]).unwrap();
        let off = processor.process_message(&[0x80, 60, 0]).unwrap();
        assert_eq!(on.len(), 3);
        assert_eq!(off.len(), 3);
        assert!(on.contains(&vec![0x90, 60, 100]));
        assert!(off.contains(&vec![0x80, 60, 0]));
    }

    #[test]
    fn velocity_filter_drops_quiet_note() {
        let processor = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/velocity_filter.lua")).unwrap();
        assert!(processor.process_message(&[0x90, 60, 10]).unwrap().is_empty());
    }
}

#[cfg(test)]
mod correctness_tests {
    use super::*;

    #[test]
    fn endless_initialization_has_an_execution_budget() {
        let path = std::env::temp_dir().join(format!("mot-lua-budget-{}.lua", std::process::id()));
        std::fs::write(&path, "while true do end").unwrap();
        let begin = std::time::Instant::now();
        let error = LuaProcessor::new(path.to_str().unwrap()).err().unwrap();
        assert!(error.to_string().contains("initialization exceeded"), "{error}");
        assert!(begin.elapsed() < std::time::Duration::from_secs(5));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn endless_scripts_are_interrupted_when_stopped() {
        let p = processor("function process_midi(m) while true do end end");
        let running = Arc::new(AtomicBool::new(true));
        p.stop_when_cleared(running.clone()).unwrap();
        let flag = running.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            flag.store(false, Ordering::SeqCst);
        });
        let error = p.process_message(&[144, 60, 100]).unwrap_err();
        assert!(error.to_string().contains("interrupted"), "{error}");
        stopper.join().unwrap();
    }

    fn processor(script: &str) -> LuaProcessor {
        let lua = Lua::new();
        lua.load(script).exec().unwrap();
        LuaProcessor { lua }
    }

    #[test]
    fn validates_dense_arrays_and_preserves_order() {
        let p = processor("function process_midi(_) return {[3]=3,[1]=1,[2]=2} end");
        assert_eq!(p.process_message(&[]).unwrap(), vec![vec![1, 2, 3]]);
        let p = processor("function process_midi(_) return {[2]={9,8},[1]={3,2,1}} end");
        assert_eq!(p.process_message(&[]).unwrap(), vec![vec![3, 2, 1], vec![9, 8]]);
        for result in ["{[2]=1}", "{1, [3]=2}", "{[1]=1, foo=2}", "{1.5}", "{256}", "{{1}, {false}}"] {
            let p = processor(&format!("function process_midi(_) return {} end", result));
            assert!(p.process_message(&[]).is_err(), "{result}");
        }
    }

    #[test]
    fn script_errors_do_not_prevent_later_messages() {
        let p = processor("function process_midi(m) if m[1] == 1 then error('bad') end return m end");
        assert!(p.process_message(&[1]).is_err());
        assert_eq!(p.process_message(&[2, 3]).unwrap(), vec![vec![2, 3]]);
        let empty = processor("function process_midi(_) return nil end");
        assert!(empty.process_message(&[]).unwrap().is_empty());
    }

    #[test]
    fn release_and_channel_behavior() {
        let filter = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/velocity_filter.lua")).unwrap();
        assert_eq!(filter.process_message(&[0x90, 60, 100]).unwrap(), vec![vec![0x90, 60, 100]]);
        assert_eq!(filter.process_message(&[0x80, 60, 0]).unwrap(), vec![vec![0x80, 60, 0]]);
        let router = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/channel_router.lua")).unwrap();
        assert_eq!(router.process_message(&[0xf0, 1, 0xf7]).unwrap(), vec![vec![0xf0, 1, 0xf7]]);
        assert_eq!(router.process_message(&[0x90, 60, 1]).unwrap(), vec![vec![0x95, 60, 1]]);
    }

    #[test]
    fn chords_track_channels_and_overlapping_notes() {
        let p = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/chord_generator.lua")).unwrap();
        p.process_message(&[0x90, 60, 100]).unwrap();
        p.process_message(&[0x91, 60, 100]).unwrap();
        p.process_message(&[0x90, 64, 100]).unwrap();
        let off = p.process_message(&[0x80, 60, 0]).unwrap();
        assert!(!off.contains(&vec![0x80, 64, 0]));
        assert_eq!(p.process_message(&[0x81, 60, 0]).unwrap().len(), 3);
        assert!(p.process_message(&[0x90, 64, 0]).unwrap().contains(&vec![0x80, 64, 0]));
    }

    #[test]
    fn overlapping_chords_emit_one_attack_and_release_per_pitch() {
        let p = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/chord_generator.lua")).unwrap();
        let first = p.process_message(&[0x90, 60, 100]).unwrap();
        let second = p.process_message(&[0x90, 64, 100]).unwrap();
        assert!(first.contains(&vec![0x90, 64, 100]));
        assert!(!second.contains(&vec![0x90, 64, 100]));
        assert!(!p.process_message(&[0x80, 60, 0]).unwrap().contains(&vec![0x80, 64, 0]));
        assert!(p.process_message(&[0x80, 64, 0]).unwrap().contains(&vec![0x80, 64, 0]));
    }

    #[test]
    fn repeated_arpeggiator_notes_are_balanced() {
        let p = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/arpeggiator.lua")).unwrap();
        assert_eq!(p.process_message(&[0x90, 60, 100]).unwrap(), vec![vec![0x90, 60, 100]]);
        assert!(p.process_message(&[0x90, 60, 100]).unwrap().is_empty());
        assert!(p.process_message(&[0x80, 60, 0]).unwrap().is_empty());
        assert_eq!(p.process_message(&[0x90, 60, 0]).unwrap(), vec![vec![0x80, 60, 0]]);
    }

    #[test]
    fn velocity_filter_matches_attacks_and_releases() {
        let p = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/velocity_filter.lua")).unwrap();
        assert!(p.process_message(&[0x90, 60, 20]).unwrap().is_empty());
        assert_eq!(p.process_message(&[0x90, 60, 100]).unwrap(), vec![vec![0x90, 60, 100]]);
        assert!(p.process_message(&[0x80, 60, 0]).unwrap().is_empty());
        assert_eq!(p.process_message(&[0x90, 60, 0]).unwrap(), vec![vec![0x90, 60, 0]]);
        assert_eq!(p.process_message(&[0x91, 60, 100]).unwrap(), vec![vec![0x91, 60, 100]]);
        assert_eq!(p.process_message(&[0x91, 60, 0]).unwrap(), vec![vec![0x91, 60, 0]]);
        assert_eq!(p.process_message(&[0x90, 61, 100]).unwrap(), vec![vec![0x90, 61, 100]]);
        assert!(p.process_message(&[0x90, 61, 100]).unwrap().is_empty());
        assert!(p.process_message(&[0x80, 61, 0]).unwrap().is_empty());
        assert_eq!(p.process_message(&[0x80, 61, 0]).unwrap(), vec![vec![0x80, 61, 0]]);
    }

    #[test]
    fn arpeggiator_releases_played_notes() {
        let p = LuaProcessor::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/arpeggiator.lua")).unwrap();
        assert_eq!(p.process_message(&[0x90, 60, 100]).unwrap(), vec![vec![0x90, 60, 100]]);
        assert_eq!(p.process_message(&[0x90, 64, 100]).unwrap(), vec![vec![0x90, 64, 100]]);
        assert_eq!(p.process_message(&[0x90, 60, 0]).unwrap(), vec![vec![0x80, 60, 0]]);
        assert_eq!(p.process_message(&[0x80, 64, 0]).unwrap(), vec![vec![0x80, 64, 0]]);
    }
}
