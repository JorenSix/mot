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

    pub fn list_midi_input_ports() {
        let mut midi_in = match MidiInput::new("midir reading input") {
            Ok(input) => input,
            Err(error) => {
                eprintln!("Could not initialize MIDI input: {error}");
                return;
            }
        };
        midi_in.ignore(Ignore::None);
        println!("Available MIDI input ports:");
        for (i, port) in midi_in.ports().iter().enumerate() {
            println!("{}: {}", i, midi_in.port_name(port).unwrap_or_else(|_| "<unknown>".into()));
        }
        if cfg!(target_family = "unix") {
            println!("{VIRTUAL_PORT}: Virtual mot input port");
        }
        println!();
    }

    pub fn check_midi_input_port_index(index: usize) -> bool {
        let midi_in = match MidiInput::new("midir reading input") {
            Ok(input) => input,
            Err(error) => {
                eprintln!("Could not initialize MIDI input: {error}");
                return false;
            }
        };
        let valid = valid_port_index(index, midi_in.ports().len(), cfg!(target_family = "unix"));
        if !valid {
            eprintln!("{index} is an invalid MIDI input port index.");
            MidiIn::list_midi_input_ports();
        }
        valid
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

    pub fn send_full(&mut self, message: &[u8]) {
        self.conn_out.send(message).unwrap();
    }

    pub fn list_midi_output_ports() {
        let midi_out = match MidiOutput::new("midir writing output") {
            Ok(output) => output,
            Err(error) => {
                eprintln!("Could not initialize MIDI output: {error}");
                return;
            }
        };
        println!("Available MIDI output ports:");
        for (i, port) in midi_out.ports().iter().enumerate() {
            println!("{}: {}", i, midi_out.port_name(port).unwrap_or_else(|_| "<unknown>".into()));
        }
        if cfg!(target_family = "unix") {
            println!("{VIRTUAL_PORT}: Virtual mot output port");
        }
        println!();
    }

    pub fn check_midi_output_port_index(index: usize) -> bool {
        let midi_out = match MidiOutput::new("midir writing output") {
            Ok(output) => output,
            Err(error) => {
                eprintln!("Could not initialize MIDI output: {error}");
                return false;
            }
        };
        let valid = valid_port_index(index, midi_out.ports().len(), cfg!(target_family = "unix"));
        if !valid {
            eprintln!("{index} is an invalid MIDI output port index.");
            MidiOut::list_midi_output_ports();
        }
        valid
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
        output.send_full(&[0x90, 60, 100]);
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
