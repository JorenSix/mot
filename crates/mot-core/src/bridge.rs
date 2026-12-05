//! Conversions between MIDI bytes, OSC messages and text, shared by the CLI
//! subcommands and the flow runtime.

use rosc::{OscPacket, OscType};
use std::net::SocketAddrV4;
use std::str::FromStr;

/// Forwards OSC messages sent to one address as MIDI bytes.
pub struct OscToMidi<F> {
    pub send_midi: F,
    pub verbose: bool,
    pub osc_path_address: String,
}

impl<F> OscToMidi<F>
where
    F: FnMut(&[u8]) -> Result<(), String>,
{
    /// Returns 0 to keep listening and 1 when sending MIDI failed.
    pub fn forward_osc_packet_to_midi(&mut self, packet: OscPacket) -> u32 {
        match packet {
            OscPacket::Message(msg) => {
                if msg.addr == self.osc_path_address {
                    if self.verbose {
                        println!("OSC msg received: {:?}", msg);
                    }
                    match osc_midi_bytes(&msg.args) {
                        Some(midi_data) => {
                            if let Err(error) = (self.send_midi)(&midi_data) {
                                eprintln!("{error}");
                                return 1;
                            }
                        }
                        None if self.verbose => eprintln!("Ignored invalid MIDI byte arguments"),
                        None => {}
                    }
                } else if self.verbose {
                    println!("Ignored message on OSC address: {:?}", msg.addr.as_str());
                }
            }
            OscPacket::Bundle(bundle) => {
                println!("OSC Bundle: {:?}", bundle);
            }
        }
        0
    }
}

/// Converts OSC integer arguments to MIDI bytes. Returns `None` when there are
/// no arguments or any argument is not an integer in 0..=255.
pub fn osc_midi_bytes(args: &[OscType]) -> Option<Vec<u8>> {
    if args.is_empty() {
        return None;
    }
    args.iter()
        .map(|arg| match arg {
            OscType::Int(value) => u8::try_from(*value).ok(),
            _ => None,
        })
        .collect()
}

/// Converts MIDI bytes to OSC integer arguments, one per byte.
pub fn midi_to_osc_args(message: &[u8]) -> Vec<OscType> {
    message.iter().map(|&x| OscType::Int(x.into())).collect()
}

/// Parses a line of text into an OSC address and arguments. The first token is
/// the address (a leading `/` is added when missing); the remaining tokens
/// become ints, floats or strings. Returns `None` for an empty line.
pub fn parse_osc_line(line: &str) -> Option<(String, Vec<OscType>)> {
    let mut tokens = line.split_whitespace();
    let first = tokens.next()?;
    let address = if first.starts_with('/') {
        first.to_string()
    } else {
        format!("/{first}")
    };
    let args = tokens
        .map(|token| {
            if let Ok(int) = token.parse::<i32>() {
                OscType::Int(int)
            } else if let Ok(float) = token.parse::<f32>() {
                OscType::Float(float)
            } else {
                OscType::String(token.to_string())
            }
        })
        .collect();
    Some((address, args))
}

/// Validates an IPv4 `host:port` string.
pub fn is_host_with_port(v: &str) -> Result<String, String> {
    match SocketAddrV4::from_str(v) {
        Ok(_) => Ok(String::from(v)),
        Err(_) => Err(String::from(
            "Expects a valid IPv4 address with UDP port: xxx.xxx.xxx.xxx:port",
        )),
    }
}

/// Formats an OSC packet on one line, as the echo tools print it.
pub fn describe_osc_packet(packet: &OscPacket) -> String {
    match packet {
        OscPacket::Message(msg) => format!("msg: {:?}", msg),
        OscPacket::Bundle(bundle) => format!("OSC Bundle: {:?}", bundle),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(path: &str, args: Vec<OscType>) -> OscPacket {
        OscPacket::Message(rosc::OscMessage {
            addr: path.to_string(),
            args,
        })
    }

    #[test]
    fn bridge_preserves_order_and_filters_invalid_messages() {
        let mut sent = Vec::new();
        {
            let mut bridge = OscToMidi {
                send_midi: |bytes: &[u8]| {
                    sent.push(bytes.to_vec());
                    Ok(())
                },
                verbose: false,
                osc_path_address: "/midi".into(),
            };
            assert_eq!(bridge.forward_osc_packet_to_midi(message("/midi", vec![OscType::Int(144), OscType::Int(60), OscType::Int(100)])), 0);
            assert_eq!(bridge.forward_osc_packet_to_midi(message("/other", vec![OscType::Int(1)])), 0);
            assert_eq!(bridge.forward_osc_packet_to_midi(message("/midi", vec![OscType::Int(1), OscType::Int(256)])), 0);
            assert_eq!(bridge.forward_osc_packet_to_midi(message("/midi", vec![OscType::Int(128), OscType::Int(60), OscType::Int(0)])), 0);
        }
        assert_eq!(sent, vec![vec![144, 60, 100], vec![128, 60, 0]]);
    }

    #[test]
    fn bridge_stops_on_midi_send_failure() {
        let mut bridge = OscToMidi {
            send_midi: |_: &[u8]| Err("send failed".to_string()),
            verbose: false,
            osc_path_address: "/midi".into(),
        };
        assert_eq!(bridge.forward_osc_packet_to_midi(message("/midi", vec![OscType::Int(144)])), 1);
    }

    #[test]
    fn rejects_invalid_messages_as_a_unit() {
        assert_eq!(osc_midi_bytes(&[OscType::Int(0), OscType::Int(255)]), Some(vec![0, 255]));
        assert_eq!(osc_midi_bytes(&[]), None);
        assert_eq!(osc_midi_bytes(&[OscType::Int(144), OscType::Int(256)]), None);
        assert_eq!(osc_midi_bytes(&[OscType::Int(-1)]), None);
        assert_eq!(osc_midi_bytes(&[OscType::Int(144), OscType::Float(1.0)]), None);
    }

    #[test]
    fn midi_bytes_round_trip_through_osc_args() {
        let bytes = [0x90, 60, 127, 0, 255];
        let args = midi_to_osc_args(&bytes);
        assert_eq!(args, vec![OscType::Int(144), OscType::Int(60), OscType::Int(127), OscType::Int(0), OscType::Int(255)]);
        assert_eq!(osc_midi_bytes(&args), Some(bytes.to_vec()));
        assert!(midi_to_osc_args(&[]).is_empty());
    }

    #[test]
    fn parses_osc_lines() {
        assert_eq!(parse_osc_line(""), None);
        assert_eq!(parse_osc_line("   \t "), None);
        assert_eq!(parse_osc_line("/a"), Some(("/a".into(), vec![])));
        assert_eq!(parse_osc_line("note"), Some(("/note".into(), vec![])));
        assert_eq!(
            parse_osc_line("  /synth 1 -2 0.5 hello 1e3 "),
            Some((
                "/synth".into(),
                vec![
                    OscType::Int(1),
                    OscType::Int(-2),
                    OscType::Float(0.5),
                    OscType::String("hello".into()),
                    OscType::Float(1000.0),
                ]
            ))
        );
    }

    #[test]
    fn validates_host_with_port() {
        assert_eq!(is_host_with_port("127.0.0.1:1234"), Ok("127.0.0.1:1234".into()));
        assert!(is_host_with_port("127.0.0.1").is_err());
        assert!(is_host_with_port("localhost:1234").is_err());
        assert!(is_host_with_port("127.0.0.1:99999").is_err());
        assert!(is_host_with_port("[::1]:1234").is_err());
    }

    #[test]
    fn describes_packets() {
        let text = describe_osc_packet(&message("/x", vec![OscType::Int(1)]));
        assert!(text.starts_with("msg: ") && text.contains("/x"), "{text}");
    }
}
