use midir::{Ignore, MidiInput, MidiOutput, MidiOutputConnection};

#[cfg(target_family = "unix")]
use midir::os::unix::{VirtualInput, VirtualOutput};

use std::io::{stdin, IsTerminal};
use std::sync::{mpsc, Arc};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const VIRTUAL_PORT: usize = 6666;

fn valid_port_index(index: usize, port_count: usize, supports_virtual: bool) -> bool {
    if index == VIRTUAL_PORT {
        supports_virtual
    } else {
        index < port_count
    }
}

fn wait_for_stop(
    running: &AtomicBool,
    receiver: Option<mpsc::Receiver<Result<bool, String>>>,
) -> Result<(), String> {
    let mut receiver = receiver;
    while running.load(Ordering::SeqCst) {
        if let Some(ref channel) = receiver {
            match channel.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(true)) => return Ok(()),
                Ok(Ok(false)) | Err(mpsc::RecvTimeoutError::Disconnected) => receiver = None,
                Ok(Err(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

pub struct MidiIn {
    midi_in: MidiInput,
    midi_in_index: usize,
}

impl MidiIn {
    pub fn new(midi_in_index: usize) -> Result<MidiIn, String> {
        let mut midi_in = MidiInput::new("midir reading input")
            .map_err(|error| format!("Could not initialize MIDI input: {error}"))?;
        midi_in.ignore(Ignore::None);
        Ok(MidiIn { midi_in, midi_in_index })
    }

    pub fn listen<F, T: 'static + Send>(self, callback: F, data: T, running: Arc<AtomicBool>) -> Result<(), String>
    where
        F: FnMut(u64, &[u8], &mut T) + Send + 'static,
    {
        #[cfg(target_family = "unix")]
        let connection = if self.midi_in_index == VIRTUAL_PORT {
            println!("#Receiving MIDI from virtual mot port");
            self.midi_in
                .create_virtual("mot virtual port", callback, data)
                .map_err(|error| format!("Could not create virtual MIDI input: {error}"))?
        } else {
            let ports = self.midi_in.ports();
            let port = ports.get(self.midi_in_index)
                .ok_or_else(|| format!("MIDI input port {} is no longer available", self.midi_in_index))?;
            let name = self.midi_in.port_name(port).unwrap_or_else(|_| "<unknown>".into());
            println!("#Receiving MIDI from {name:?}");
            self.midi_in.connect(port, "midir-read-input", callback, data)
                .map_err(|error| format!("Could not connect MIDI input: {error}"))?
        };

        #[cfg(not(target_family = "unix"))]
        let connection = {
            if self.midi_in_index == VIRTUAL_PORT {
                return Err("Virtual MIDI input is not supported on this platform".into());
            }
            let ports = self.midi_in.ports();
            let port = ports.get(self.midi_in_index)
                .ok_or_else(|| format!("MIDI input port {} is no longer available", self.midi_in_index))?;
            let name = self.midi_in.port_name(port).unwrap_or_else(|_| "<unknown>".into());
            println!("#Receiving MIDI from {name:?}");
            self.midi_in.connect(port, "midir-read-input", callback, data)
                .map_err(|error| format!("Could not connect MIDI input: {error}"))?
        };

        let receiver = if stdin().is_terminal() {
            let (sender, receiver) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let mut input = String::new();
                let result = stdin().read_line(&mut input)
                    .map(|count| count > 0)
                    .map_err(|error| format!("Could not read from stdin: {error}"));
                let _ = sender.send(result);
            });
            Some(receiver)
        } else {
            None
        };
        wait_for_stop(&running, receiver)?;
        drop(connection);
        println!("Closing MIDI port");
        Ok(())
    }

    pub fn list_midi_input_ports() -> Result<(), String> {
        let mut midi_in = MidiInput::new("midir reading input")
            .map_err(|error| format!("Could not initialize MIDI input: {error}"))?;
        midi_in.ignore(Ignore::None);
        println!("Available MIDI input ports:");
        for (i, port) in midi_in.ports().iter().enumerate() {
            println!("{}: {}", i, midi_in.port_name(port).unwrap_or_else(|_| "<unknown>".into()));
        }
        if cfg!(target_family = "unix") {
            println!("{VIRTUAL_PORT}: Virtual mot input port");
        }
        println!();
        Ok(())
    }

    pub fn check_midi_input_port_index(index: usize) -> Result<bool, String> {
        let midi_in = MidiInput::new("midir reading input")
            .map_err(|error| format!("Could not initialize MIDI input: {error}"))?;
        if valid_port_index(index, midi_in.ports().len(), cfg!(target_family = "unix")) {
            Ok(true)
        } else {
            Err(format!("{index} is an invalid MIDI input port index. Use -l to list available ports."))
        }
    }

}

pub struct MidiOut {
    conn_out: MidiOutputConnection,
}

impl MidiOut {
    pub fn new(index: usize) -> Result<MidiOut, String> {
        let midi_out = MidiOutput::new("midir writing output")
            .map_err(|error| format!("Could not initialize MIDI output: {error}"))?;

        #[cfg(target_family = "unix")]
        let connection = if index == VIRTUAL_PORT {
            println!("#Sending MIDI to virtual mot port");
            midi_out.create_virtual("mot virtual port")
                .map_err(|error| format!("Could not create virtual MIDI output: {error}"))?
        } else {
            let ports = midi_out.ports();
            let port = ports.get(index)
                .ok_or_else(|| format!("MIDI output port {index} is no longer available"))?;
            midi_out.connect(port, "mot-out")
                .map_err(|error| format!("Could not connect MIDI output: {error}"))?
        };

        #[cfg(not(target_family = "unix"))]
        let connection = {
            if index == VIRTUAL_PORT {
                return Err("Virtual MIDI output is not supported on this platform".into());
            }
            let ports = midi_out.ports();
            let port = ports.get(index)
                .ok_or_else(|| format!("MIDI output port {index} is no longer available"))?;
            midi_out.connect(port, "mot-out")
                .map_err(|error| format!("Could not connect MIDI output: {error}"))?
        };

        Ok(MidiOut { conn_out: connection })
    }

    pub fn send_full(&mut self, message: &[u8]) -> Result<(), String> {
        self.conn_out.send(message).map_err(|error| format!("Could not send MIDI message: {error}"))
    }

    pub fn list_midi_output_ports() -> Result<(), String> {
        let midi_out = MidiOutput::new("midir writing output")
            .map_err(|error| format!("Could not initialize MIDI output: {error}"))?;
        println!("Available MIDI output ports:");
        for (i, port) in midi_out.ports().iter().enumerate() {
            println!("{}: {}", i, midi_out.port_name(port).unwrap_or_else(|_| "<unknown>".into()));
        }
        if cfg!(target_family = "unix") {
            println!("{VIRTUAL_PORT}: Virtual mot output port");
        }
        println!();
        Ok(())
    }

    pub fn check_midi_output_port_index(index: usize) -> Result<bool, String> {
        let midi_out = MidiOutput::new("midir writing output")
            .map_err(|error| format!("Could not initialize MIDI output: {error}"))?;
        if valid_port_index(index, midi_out.ports().len(), cfg!(target_family = "unix")) {
            Ok(true)
        } else {
            Err(format!("{index} is an invalid MIDI output port index. Use -l to list available ports."))
        }
    }

}

/// Selects a MIDI port by index, by name, or as a new virtual port (Unix only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortSelector {
    Index(usize),
    Name(String),
    Virtual(String),
}

/// Finds a port by exact name, or else by case-insensitive substring.
pub fn find_port_by_name(names: &[String], wanted: &str) -> Option<usize> {
    names.iter().position(|name| name == wanted).or_else(|| {
        let wanted = wanted.to_lowercase();
        names.iter().position(|name| name.to_lowercase().contains(&wanted))
    })
}

fn resolve_port(names: &[String], selector: &PortSelector, kind: &str) -> Result<usize, String> {
    match selector {
        PortSelector::Index(index) => {
            if *index < names.len() {
                Ok(*index)
            } else {
                Err(format!("MIDI {kind} port {index} is not available"))
            }
        }
        PortSelector::Name(name) => find_port_by_name(names, name).ok_or_else(|| {
            let available = if names.is_empty() { "none".to_string() } else { names.join(", ") };
            format!(
                "MIDI {kind} port {name:?} is not available (available {kind} ports: {available}). \
                 Use a virtual port to create a new port with this name."
            )
        }),
        PortSelector::Virtual(_) => unreachable!("virtual ports are not resolved"),
    }
}

/// Names of the available MIDI input ports, in index order.
pub fn input_port_names() -> Result<Vec<String>, String> {
    let midi_in = MidiInput::new("mot port list")
        .map_err(|error| format!("Could not initialize MIDI input: {error}"))?;
    Ok(midi_in.ports().iter()
        .map(|port| midi_in.port_name(port).unwrap_or_else(|_| "<unknown>".into()))
        .collect())
}

/// Names of the available MIDI output ports, in index order.
pub fn output_port_names() -> Result<Vec<String>, String> {
    let midi_out = MidiOutput::new("mot port list")
        .map_err(|error| format!("Could not initialize MIDI output: {error}"))?;
    Ok(midi_out.ports().iter()
        .map(|port| midi_out.port_name(port).unwrap_or_else(|_| "<unknown>".into()))
        .collect())
}

/// An open MIDI input. Messages are delivered to the callback until it is dropped.
pub struct MidiInConnection {
    _connection: midir::MidiInputConnection<()>,
}

/// Opens a MIDI input without blocking. The callback receives the timestamp
/// in microseconds and the message bytes on a MIDI backend thread.
pub fn connect_input<F>(selector: &PortSelector, mut callback: F) -> Result<MidiInConnection, String>
where
    F: FnMut(u64, &[u8]) + Send + 'static,
{
    let mut midi_in = MidiInput::new("mot input")
        .map_err(|error| format!("Could not initialize MIDI input: {error}"))?;
    midi_in.ignore(Ignore::None);
    let handler = move |time: u64, message: &[u8], _: &mut ()| callback(time, message);
    let connection = match selector {
        #[cfg(target_family = "unix")]
        PortSelector::Virtual(name) => midi_in
            .create_virtual(name, handler, ())
            .map_err(|error| format!("Could not create virtual MIDI input {name:?}: {error}"))?,
        #[cfg(not(target_family = "unix"))]
        PortSelector::Virtual(_) => {
            return Err("Virtual MIDI input is not supported on this platform".into())
        }
        _ => {
            let ports = midi_in.ports();
            let names: Vec<String> = ports.iter()
                .map(|port| midi_in.port_name(port).unwrap_or_else(|_| "<unknown>".into()))
                .collect();
            let index = resolve_port(&names, selector, "input")?;
            midi_in.connect(&ports[index], "mot-input", handler, ())
                .map_err(|error| format!("Could not connect MIDI input: {error}"))?
        }
    };
    Ok(MidiInConnection { _connection: connection })
}

impl MidiOut {
    /// Opens a MIDI output selected by index, name or as a virtual port.
    pub fn open(selector: &PortSelector) -> Result<MidiOut, String> {
        let midi_out = MidiOutput::new("mot output")
            .map_err(|error| format!("Could not initialize MIDI output: {error}"))?;
        let connection = match selector {
            #[cfg(target_family = "unix")]
            PortSelector::Virtual(name) => midi_out
                .create_virtual(name)
                .map_err(|error| format!("Could not create virtual MIDI output {name:?}: {error}"))?,
            #[cfg(not(target_family = "unix"))]
            PortSelector::Virtual(_) => {
                return Err("Virtual MIDI output is not supported on this platform".into())
            }
            _ => {
                let ports = midi_out.ports();
                let names: Vec<String> = ports.iter()
                    .map(|port| midi_out.port_name(port).unwrap_or_else(|_| "<unknown>".into()))
                    .collect();
                let index = resolve_port(&names, selector, "output")?;
                midi_out.connect(&ports[index], "mot-out")
                    .map_err(|error| format!("Could not connect MIDI output: {error}"))?
            }
        };
        Ok(MidiOut { conn_out: connection })
    }
}

#[cfg(test)]
mod selector_tests {
    use super::*;

    #[test]
    fn finds_ports_by_exact_name_before_substring() {
        let names = vec!["IAC Driver Bus 10".to_string(), "IAC Driver Bus 1".to_string()];
        assert_eq!(find_port_by_name(&names, "IAC Driver Bus 1"), Some(1));
        assert_eq!(find_port_by_name(&names, "bus 10"), Some(0));
        assert_eq!(find_port_by_name(&names, "missing"), None);
    }

    #[test]
    fn resolves_indices_and_names() {
        let names = vec!["a".to_string(), "b".to_string()];
        assert_eq!(resolve_port(&names, &PortSelector::Index(1), "input"), Ok(1));
        assert!(resolve_port(&names, &PortSelector::Index(2), "input").unwrap_err().contains("not available"));
        assert_eq!(resolve_port(&names, &PortSelector::Name("b".into()), "output"), Ok(1));
        let error = resolve_port(&names, &PortSelector::Name("c".into()), "output").unwrap_err();
        assert!(error.contains("available output ports: a, b") && error.contains("virtual port"), "{error}");
    }

    #[test]
    fn missing_ports_are_errors() {
        // Works with or without a MIDI backend: either initialization or lookup fails.
        assert!(connect_input(&PortSelector::Index(usize::MAX), |_, _| {}).is_err());
        assert!(MidiOut::open(&PortSelector::Name("no such mot port".into())).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires access to the macOS MIDI server"]
    fn sends_and_receives_on_a_virtual_midi_port() {
        use std::sync::mpsc::channel;
        use std::time::Duration;

        let (sender, receiver) = channel();
        let input = MidiInput::new("mot test input").unwrap();
        let _connection = input.create_virtual("mot test destination", move |_, message, _| {
            sender.send(message.to_vec()).unwrap();
        }, ()).unwrap();
        let output = MidiOutput::new("mot test discovery").unwrap();
        let ports = output.ports();
        let index = ports.iter().position(|port| {
            output.port_name(port).unwrap_or_default().contains("mot test destination")
        }).expect("virtual destination should be visible");
        drop(output);
        let mut output = MidiOut::new(index).unwrap();
        output.send_full(&[0x90, 60, 100]).unwrap();
        assert_eq!(receiver.recv_timeout(Duration::from_secs(2)).unwrap(), vec![0x90, 60, 100]);
    }

    #[test]
    fn unavailable_input_is_reported_without_waiting_for_stdin() {
        let Ok(input) = MidiIn::new(usize::MAX) else {
            eprintln!("MIDI backend unavailable; skipping input port check");
            return;
        };
        let result = input.listen(|_, _, _: &mut ()| {}, (), Arc::new(AtomicBool::new(true)));
        assert!(result.unwrap_err().contains("no longer available"));
    }

    #[test]
    fn unavailable_output_is_reported() {
        let result = MidiOut::new(usize::MAX);
        assert!(matches!(result, Err(error) if error.contains("no longer available") || error.contains("Could not initialize")));
    }

    #[test]
    fn stop_waits_for_interrupt_after_input_eof() {
        let running = Arc::new(AtomicBool::new(true));
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(false)).unwrap();
        let other = running.clone();
        let handle = std::thread::spawn(move || wait_for_stop(&other, Some(receiver)));
        std::thread::sleep(Duration::from_millis(150));
        assert!(!handle.is_finished());
        running.store(false, Ordering::SeqCst);
        assert!(handle.join().unwrap().is_ok());
    }

    #[test]
    fn stop_returns_when_enter_is_pressed() {
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(true)).unwrap();
        assert!(wait_for_stop(&AtomicBool::new(true), Some(receiver)).is_ok());
    }

    #[test]
    fn port_indices_check_availability_and_platform() {
        assert!(valid_port_index(0, 1, false));
        assert!(!valid_port_index(1, 1, true));
        assert!(valid_port_index(VIRTUAL_PORT, 0, true));
        assert!(!valid_port_index(VIRTUAL_PORT, 0, false));
        assert!(!valid_port_index(VIRTUAL_PORT, VIRTUAL_PORT + 1, false));
    }
}
