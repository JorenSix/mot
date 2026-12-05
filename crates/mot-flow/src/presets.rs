//! The CLI subcommands expressed as flows. Useful as starting points in the
//! GUI and to show that flows cover what the subcommands do.

use crate::model::{Flow, MidiPort, NodeKind};

/// `mot midi_to_osc host:port osc_address midi_input_index`
pub fn midi_to_osc(target: &str, address: &str, input: MidiPort) -> Flow {
    let mut flow = Flow::new();
    let midi = flow.add(NodeKind::MidiIn { port: input });
    let convert = flow.add(NodeKind::MidiToOsc { address: address.into() });
    let send = flow.add(NodeKind::OscSend { target: target.into() });
    flow.connect(midi, convert);
    flow.connect(convert, send);
    flow
}

/// `mot osc_to_midi host:port osc_address midi_output_index`
pub fn osc_to_midi(bind: &str, address: &str, output: MidiPort) -> Flow {
    let mut flow = Flow::new();
    let receive = flow.add(NodeKind::OscReceive { bind: bind.into(), mdns_name: Some("mot-osc-listener".into()) });
    let convert = flow.add(NodeKind::OscToMidi { address: address.into() });
    let midi = flow.add(NodeKind::MidiOut { port: output });
    flow.connect(receive, convert);
    flow.connect(convert, midi);
    flow
}

/// `mot midi_echo midi_input_index`
pub fn midi_echo(input: MidiPort) -> Flow {
    let mut flow = Flow::new();
    let midi = flow.add(NodeKind::MidiIn { port: input });
    let monitor = flow.add(NodeKind::Monitor);
    flow.connect(midi, monitor);
    flow
}

/// `mot osc_echo host:port`
pub fn osc_echo(bind: &str) -> Flow {
    let mut flow = Flow::new();
    let receive = flow.add(NodeKind::OscReceive { bind: bind.into(), mdns_name: Some("mot-osc-echo".into()) });
    let monitor = flow.add(NodeKind::Monitor);
    flow.connect(receive, monitor);
    flow
}

/// `mot osc_send host:port`, with a button instead of standard input.
pub fn osc_send(target: &str, message: &str) -> Flow {
    let mut flow = Flow::new();
    let manual = flow.add(NodeKind::ManualOsc { message: message.into() });
    let send = flow.add(NodeKind::OscSend { target: target.into() });
    flow.connect(manual, send);
    flow
}

/// `mot midi_roundtrip_latency midi_input_index midi_output_index`
pub fn midi_roundtrip_latency(input: MidiPort, output: MidiPort) -> Flow {
    let mut flow = Flow::new();
    let midi_in = flow.add(NodeKind::MidiIn { port: input });
    let midi_out = flow.add(NodeKind::MidiOut { port: output });
    flow.connect(midi_in, midi_out);
    flow
}

/// `mot midi_processor --script script midi_input_index midi_output_index`
pub fn midi_processor(input: MidiPort, output: MidiPort, script: &str) -> Flow {
    let mut flow = Flow::new();
    let midi_in = flow.add(NodeKind::MidiIn { port: input });
    let lua = flow.add(NodeKind::LuaProcessor { script: script.into() });
    let midi_out = flow.add(NodeKind::MidiOut { port: output });
    flow.connect(midi_in, lua);
    flow.connect(lua, midi_out);
    flow
}

/// All presets with their default CLI arguments, by subcommand name.
pub fn all() -> Vec<(&'static str, Flow)> {
    vec![
        ("midi_to_osc", midi_to_osc("127.0.0.1:1234", "/midi", MidiPort::Index(0))),
        ("osc_to_midi", osc_to_midi("127.0.0.1:1234", "/midi", MidiPort::Index(0))),
        ("midi_echo", midi_echo(MidiPort::Index(0))),
        ("osc_echo", osc_echo("0.0.0.0:1234")),
        ("osc_send", osc_send("127.0.0.1:1234", "/test 1")),
        ("midi_roundtrip_latency", midi_roundtrip_latency(MidiPort::Index(0), MidiPort::Index(0))),
        ("midi_processor", midi_processor(MidiPort::Index(0), MidiPort::Index(0), "scripts/passthrough.lua")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::validate;

    #[test]
    fn every_preset_is_valid_and_round_trips() {
        let presets = all();
        assert_eq!(presets.len(), 7);
        for (name, flow) in presets {
            assert_eq!(validate(&flow), vec![], "{name}");
            assert_eq!(Flow::from_json(&flow.to_json()).unwrap(), flow, "{name}");
            assert!(!flow.edges.is_empty(), "{name}");
        }
    }
}
