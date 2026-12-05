use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use std::net::UdpSocket;
use std::net::SocketAddrV4;
use std::str::FromStr;

use rosc::OscPacket;
use rosc::OscMessage;
use rosc::encoder;
use rosc::OscType;

pub struct OscSender {
    sock: UdpSocket,
    to_addr: SocketAddrV4
}

impl OscSender {
    pub fn new(osc_target_address: String) -> Result<OscSender, String> {
        let to_addr = SocketAddrV4::from_str(&osc_target_address)
            .map_err(|error| format!("Invalid OSC destination {osc_target_address}: {error}"))?;
        let sock = UdpSocket::bind("0.0.0.0:0")
            .map_err(|error| format!("Could not bind OSC sender socket: {error}"))?;
        Ok(OscSender { sock, to_addr })
    }

    pub fn send(&self, addr: String, osc_args: Vec<OscType>) -> Result<(), String> {
        let msg_buf = encoder::encode(&OscPacket::Message(OscMessage {
            addr,
            args: osc_args,
        })).map_err(|error| format!("Could not encode OSC message: {error}"))?;
        self.sock.send_to(&msg_buf, self.to_addr)
            .map_err(|error| format!("Could not send OSC message to {}: {error}", self.to_addr))?;
        Ok(())
    }

    /// Sends an already built OSC message or bundle.
    pub fn send_packet(&self, packet: &OscPacket) -> Result<(), String> {
        let msg_buf = encoder::encode(packet)
            .map_err(|error| format!("Could not encode OSC packet: {error}"))?;
        self.sock.send_to(&msg_buf, self.to_addr)
            .map_err(|error| format!("Could not send OSC packet to {}: {error}", self.to_addr))?;
        Ok(())
    }

    /// The destination address.
    pub fn target(&self) -> SocketAddrV4 {
        self.to_addr
    }
}

pub struct OscServer<F> {
    packet_handler: F,
}

impl<F> OscServer<F>
where
    F: FnMut(OscPacket) -> u32,
{
    pub fn new(packet_handler: F) -> OscServer<F> {
        OscServer {
            packet_handler: packet_handler,
        }
    }

    pub fn listen_on_socket(
        &mut self,
        sock: UdpSocket,
        max_nr_of_messages: i32,
        running: Arc<AtomicBool>,
    ) -> Result<u32, String> {
        sock.set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|error| format!("Could not configure OSC listener: {error}"))?;

        // A full-size buffer accepts the maximum IPv4 UDP payload (65,507 bytes).
        // Unlike an MTU-sized buffer, it cannot silently truncate a valid datagram.
        let mut buf = [0u8; 65535];
        let mut return_value: u32 = 0;
        let mut msg_counter = 0;

        while running.load(Ordering::SeqCst) && 
              (max_nr_of_messages == -1 || msg_counter < max_nr_of_messages) {
            
            match sock.recv_from(&mut buf) {
                Ok((size, _addr)) => {
                    // Check running flag again before processing
                    if !running.load(Ordering::SeqCst) {
                        break;
                    }

                    let packet = match rosc::decoder::decode_udp(&buf[..size]) {
                        Ok(([], packet)) => packet,
                        _ => { eprintln!("Ignoring malformed OSC packet"); continue; }
                    };
                    return_value = (self.packet_handler)(packet);
                    
                    msg_counter = msg_counter + 1;
                    
                    // If handler returns non-zero, it might signal to stop
                    if return_value != 0 {
                        break;
                    }
                }
                Err(e) => {
                    match e.kind() {
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                            // Timeout occurred, check running flag and continue
                            continue;
                        }
                        _ => {
                            return Err(format!("Error receiving OSC packet: {e}"));
                        }
                    }
                }
            }
        }

        println!("OSC Server stopped gracefully");
        Ok(return_value)
    }

}

impl OscServer<fn(OscPacket) -> u32> {
    pub fn echo_osc_packet(packet: OscPacket) -> u32 {
        match packet {
            OscPacket::Message(msg) => {
                match msg.addr.as_str() {
                    _ => {
                        println!("msg: {:?}", msg);
                    }
                }
            }

            OscPacket::Bundle(bundle) => {
                println!("OSC Bundle: {:?}", bundle);
            }
        }

        0
    }
}

#[cfg(test)]
mod baseline_tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::thread;

    #[test]
    fn osc_sender_binds_available_ephemeral_ports() {
        let senders: Vec<_> = (0..64)
            .map(|_| OscSender::new("127.0.0.1:1234".into()).unwrap())
            .collect();
        let ports: std::collections::HashSet<_> = senders.iter()
            .map(|sender| sender.sock.local_addr().unwrap().port())
            .collect();
        assert_eq!(ports.len(), senders.len());
        assert!(!ports.contains(&0));
    }

    #[test]
    fn osc_sender_reports_invalid_destination_and_send_failure() {
        assert!(OscSender::new("invalid".into()).err().unwrap().contains("Invalid OSC destination"));
        let sender = OscSender::new("127.0.0.1:1234".into()).unwrap();
        // An IPv4 UDP payload cannot exceed 65,507 bytes on any platform.
        let oversized = OscType::Blob(vec![0; 70_000]);
        assert!(sender.send("/test".into(), vec![oversized]).unwrap_err().contains("Could not send OSC message"));
    }

    #[test]
    fn osc_sender_sends_packets_including_bundles() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let sender = OscSender::new(receiver.local_addr().unwrap().to_string()).unwrap();
        assert_eq!(sender.target(), match receiver.local_addr().unwrap() {
            std::net::SocketAddr::V4(address) => address,
            _ => unreachable!(),
        });
        let bundle = OscPacket::Bundle(rosc::OscBundle {
            timetag: rosc::OscTime { seconds: 0, fractional: 1 },
            content: vec![OscPacket::Message(OscMessage { addr: "/b".into(), args: vec![OscType::Int(7)] })],
        });
        sender.send_packet(&bundle).unwrap();
        let mut buf = [0; 1536];
        let (size, _) = receiver.recv_from(&mut buf).unwrap();
        let (_, packet) = rosc::decoder::decode_udp(&buf[..size]).unwrap();
        assert_eq!(packet, bundle);
    }

    #[test]
    fn osc_sender_sends_a_decodable_message() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let sender = OscSender::new(receiver.local_addr().unwrap().to_string()).unwrap();
        sender.send("/test".into(), vec![OscType::Int(42)]).unwrap();
        let mut buf = [0; 1536];
        let (size, _) = receiver.recv_from(&mut buf).unwrap();
        let (_, packet) = rosc::decoder::decode_udp(&buf[..size]).unwrap();
        match packet {
            OscPacket::Message(message) => {
                assert_eq!(message.addr, "/test");
                assert_eq!(message.args, vec![OscType::Int(42)]);
            }
            _ => panic!("expected message"),
        }
    }

    #[test]
    fn osc_server_receives_message() {
        fn handler(packet: OscPacket) -> u32 {
            match packet {
                OscPacket::Message(message) if message.addr == "/test" => 42,
                _ => 1,
            }
        }

        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let running = Arc::new(AtomicBool::new(true));
        let thread = thread::spawn(move || {
            OscServer::new(handler).listen_on_socket(socket, 1, running)
        });
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let bytes = encoder::encode(&OscPacket::Message(OscMessage {
            addr: "/test".into(),
            args: vec![],
        })).unwrap();
        sender.send_to(&bytes, address).unwrap();
        assert_eq!(thread.join().unwrap().unwrap(), 42);
    }

    #[test]
    fn server_invokes_stateful_handler_in_arrival_order() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        for value in [1, 2] {
            let bytes = encoder::encode(&OscPacket::Message(OscMessage {
                addr: "/test".into(),
                args: vec![OscType::Int(value)],
            })).unwrap();
            sender.send_to(&bytes, address).unwrap();
        }

        let mut received = Vec::new();
        let mut server = OscServer::new(|packet| {
            if let OscPacket::Message(message) = packet {
                received.push(message.args);
            }
            0
        });
        let running = Arc::new(AtomicBool::new(true));
        let timeout_running = running.clone();
        let timeout = thread::spawn(move || {
            thread::sleep(Duration::from_secs(2));
            timeout_running.store(false, Ordering::SeqCst);
        });
        assert_eq!(server.listen_on_socket(socket, 2, running).unwrap(), 0);
        timeout.join().unwrap();
        drop(server);
        assert_eq!(received, vec![vec![OscType::Int(1)], vec![OscType::Int(2)]]);
    }

    #[test]
    fn idle_server_stops_when_interrupted() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let running = Arc::new(AtomicBool::new(true));
        let server_running = running.clone();
        let thread = thread::spawn(move || {
            OscServer::new(|_| 0)
                .listen_on_socket(socket, -1, server_running)
        });
        running.store(false, Ordering::SeqCst);
        assert_eq!(thread.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn malformed_packets_do_not_stop_the_server_and_large_packets_arrive_intact() {
        fn handler(packet: OscPacket) -> u32 {
            match packet {
                OscPacket::Message(message) if message.addr == "/large" => {
                    assert_eq!(message.args, vec![OscType::Blob(vec![7; 8_000])]);
                    42
                }
                _ => panic!("a malformed packet reached the handler"),
            }
        }

        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let running = Arc::new(AtomicBool::new(true));
        let server_running = running.clone();
        let (done_tx, done_rx) = channel();
        let thread = thread::spawn(move || {
            let result = OscServer::new(handler)
                .listen_on_socket(socket, 1, server_running);
            done_tx.send(result).unwrap();
        });

        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.send_to(b"invalid", address).unwrap();
        let mut trailing = encoder::encode(&OscPacket::Message(OscMessage {
            addr: "/bad".into(),
            args: vec![],
        })).unwrap();
        trailing.extend_from_slice(&[0, 0, 0, 0]);
        sender.send_to(&trailing, address).unwrap();
        let large = encoder::encode(&OscPacket::Message(OscMessage {
            addr: "/large".into(),
            args: vec![OscType::Blob(vec![7; 8_000])],
        })).unwrap();
        assert!(large.len() <= 65_507);
        assert!(large.len() > rosc::decoder::MTU);
        sender.send_to(&large, address).unwrap();

        let result = done_rx.recv_timeout(Duration::from_secs(3));
        running.store(false, Ordering::SeqCst);
        thread.join().unwrap();
        assert_eq!(result.unwrap().unwrap(), 42);
    }
}
