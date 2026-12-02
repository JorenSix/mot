use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use std::net::UdpSocket;
use std::net::SocketAddrV4;
use std::str::FromStr;

use rand::Rng; // 0.8.0

use rosc::OscPacket;
use rosc::OscMessage;
use rosc::encoder;
use rosc::OscType;

pub struct OscSender {
    sock: UdpSocket,
    to_addr: SocketAddrV4
}

impl OscSender {
    pub fn new(osc_target_address: String) -> OscSender {
        let num = rand::thread_rng().gen_range(12000..13000);
        let sock = UdpSocket::bind("0.0.0.0:".to_owned() + &num.to_string()).unwrap();
        let to_addr = SocketAddrV4::from_str(&osc_target_address).unwrap();
        OscSender {
            sock: sock,
            to_addr: to_addr
        }
    }

    pub fn send(&self, addr: String, osc_args: Vec<OscType>) {
        let msg_buf = encoder::encode(&OscPacket::Message(OscMessage {
            addr: addr,
            args: osc_args,
        })).unwrap();
        self.sock.send_to(&msg_buf, self.to_addr).unwrap();
    }
}

pub struct OscServer {
    sock_addr: String,
    packet_handler: fn(OscPacket) -> u32,
    pub last_returned: u32,
    pub is_listening: bool,
}

impl OscServer {
    pub fn new(sock_addr: &str, packet_handler: fn(OscPacket) -> u32) -> OscServer {
        OscServer {
            sock_addr: sock_addr.to_string(),
            packet_handler: packet_handler,
            last_returned: 0,
            is_listening: false,
        }
    }

    // New method that accepts a running flag
    pub fn listen_with_interrupt(&mut self, running: Arc<AtomicBool>) -> u32 {
        self.listen_and_stop_with_interrupt(-1, running)
    }

    // Modified method that checks the running flag
    pub fn listen_and_stop_with_interrupt(
        &mut self, 
        max_nr_of_messages: i32, 
        running: Arc<AtomicBool>
    ) -> u32 {
        let addr = match SocketAddrV4::from_str(&self.sock_addr.to_string()) {
            Ok(addr) => addr,
            Err(_) => panic!("Invalid OSC ip address addr"),
        };

        let sock = UdpSocket::bind(addr).unwrap();
        
        println!("Listening to {}", addr);
        self.listen_on_socket(sock, max_nr_of_messages, running)
    }

    fn listen_on_socket(
        &mut self,
        sock: UdpSocket,
        max_nr_of_messages: i32,
        running: Arc<AtomicBool>,
    ) -> u32 {
        self.is_listening = true;
        sock.set_read_timeout(Some(Duration::from_millis(100))).unwrap();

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
                    self.last_returned = return_value;
                    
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
                            println!("Error receiving from socket: {}", e);
                            break;
                        }
                    }
                }
            }
        }

        self.is_listening = false;
        println!("OSC Server stopped gracefully");
        return_value
    }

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
    fn osc_sender_sends_a_decodable_message() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let sender = OscSender::new(receiver.local_addr().unwrap().to_string());
        sender.send("/test".into(), vec![OscType::Int(42)]);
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
            OscServer::new(&address.to_string(), handler).listen_on_socket(socket, 1, running)
        });
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let bytes = encoder::encode(&OscPacket::Message(OscMessage {
            addr: "/test".into(),
            args: vec![],
        })).unwrap();
        sender.send_to(&bytes, address).unwrap();
        assert_eq!(thread.join().unwrap(), 42);
    }

    #[test]
    fn idle_server_stops_when_interrupted() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let running = Arc::new(AtomicBool::new(true));
        let server_running = running.clone();
        let thread = thread::spawn(move || {
            OscServer::new("127.0.0.1:0", |_| 0)
                .listen_on_socket(socket, -1, server_running)
        });
        running.store(false, Ordering::SeqCst);
        assert_eq!(thread.join().unwrap(), 0);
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
            let result = OscServer::new(&address.to_string(), handler)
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
        assert_eq!(result.unwrap(), 42);
    }
}
