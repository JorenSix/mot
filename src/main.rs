mod mdns_service_manager;
mod midi_io;
mod osc_io;
mod lua_processor;

use clap::{Arg, Command};
use osc_io::OscSender;
use std::io::{self, BufRead};
use std::net::{SocketAddrV4, UdpSocket};
use std::str::FromStr;

use rosc::OscPacket;
use rosc::OscType;

use once_cell::sync::OnceCell;

use std::sync::Mutex;

use std::ops::DerefMut;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use std::thread;

fn midi_error<T>(error: String) -> T {
    eprintln!("{error}");
    std::process::exit(1);
}

// MIDI callbacks run on a backend thread. Report a send failure on the main
// thread after the listener has stopped and released its connection.
fn record_callback_error(
    result: Result<(), String>,
    failure: &Mutex<Option<String>>,
    running: &AtomicBool,
) {
    if let Err(error) = result {
        *failure.lock().unwrap() = Some(error);
        running.store(false, Ordering::SeqCst);
    }
}

fn check_callback_error(failure: &Mutex<Option<String>>) {
    if let Some(error) = failure.lock().unwrap().take() {
        midi_error::<()>(error);
    }
}

struct MidiRoundTrip {
    midi_in: midi_io::MidiIn,
    midi_out: midi_io::MidiOut,
}

impl MidiRoundTrip {
    fn new(midi_in_port_index: usize, midi_out_port_index: usize) -> MidiRoundTrip {
        MidiRoundTrip {
            midi_in: midi_io::MidiIn::new(midi_in_port_index).unwrap_or_else(midi_error),
            midi_out: midi_io::MidiOut::new(midi_out_port_index).unwrap_or_else(midi_error),
        }
    }

    fn respond_to_midi(mut self, running: Arc<AtomicBool>) {
        let failure = Arc::new(Mutex::new(None));
        let callback_failure = failure.clone();
        let callback_running = running.clone();
        self.midi_in.listen(
            move |_time_stamp, message, _| {
                record_callback_error(
                    self.midi_out.send_full(message), &callback_failure, &callback_running,
                );
            },
            (),
            running,
        ).unwrap_or_else(midi_error);
        check_callback_error(&failure);
    }
}

struct MidiEcho {
    midi_in: midi_io::MidiIn,
}

impl MidiEcho {
    fn new(midi_in_port_index: usize) -> MidiEcho {
        MidiEcho {
            midi_in: midi_io::MidiIn::new(midi_in_port_index).unwrap_or_else(midi_error),
        }
    }

    fn echo_midi(self, running: Arc<AtomicBool>) {
        let mut message_index = 0;
        self.midi_in.listen(
            move |time_stamp, message, _| {
                println!("{} {} {:?}", message_index, time_stamp, message);
                message_index = message_index + 1;
            },
            (),
            running,
        ).unwrap_or_else(midi_error);
    }
}

struct OscToMidi {
    midi_out: midi_io::MidiOut,
    verbose: bool,
    osc_host_address: String,
    osc_path_address: String,
}

unsafe impl Sync for OscToMidi {}

impl core::fmt::Debug for OscToMidi {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OSC to MIDI")
            .field("verbose", &self.verbose)
            .field("osc_host_address", &self.osc_host_address)
            .finish()
    }
}

static INSTANCE: OnceCell<Mutex<OscToMidi>> = OnceCell::new();

impl OscToMidi {
    fn new(
        osc_host_address: &str,
        midi_out_port_index: usize,
        verbose: bool,
        osc_path_address: &str,
    ) -> OscToMidi {
        OscToMidi {
            osc_host_address: osc_host_address.to_string(),
            verbose: verbose,
            midi_out: midi_io::MidiOut::new(midi_out_port_index).unwrap_or_else(midi_error),
            osc_path_address: osc_path_address.to_string(),
        }
    }


    fn send_midi_message(message: &[u8]) -> Result<(), String> {
        INSTANCE
            .get()
            .expect("OSC to MIDI not initialized")
            .lock()
            .unwrap()
            .deref_mut()
            .midi_out
            .send_full(message)
    }

    fn osc_path_address() -> String {
        return INSTANCE
            .get()
            .expect("OSC to MIDI not initialized")
            .lock()
            .unwrap()
            .deref_mut()
            .osc_path_address
            .to_string();
    }

    fn verbose() -> bool {
        return INSTANCE
            .get()
            .expect("OSC to MIDI not initialized")
            .lock()
            .unwrap()
            .deref_mut()
            .verbose;
    }

    fn forward_osc_packet_to_midi(packet: OscPacket) -> u32 {
        match packet {
            OscPacket::Message(msg) => {
                let path_address = OscToMidi::osc_path_address();

                if msg.addr.as_str() == path_address {
                    if OscToMidi::verbose() {
                        println!("OSC msg received: {:?}", msg);
                    }
                    match osc_midi_bytes(&msg.args) {
                        Some(midi_data) => {
                            if let Err(error) = OscToMidi::send_midi_message(&midi_data) {
                                eprintln!("{error}");
                                return 1;
                            }
                        }
                        None if OscToMidi::verbose() => eprintln!("Ignored invalid MIDI byte arguments"),
                        None => {}
                    }
                } else {
                    if OscToMidi::verbose() {
                        println!("Ignored message on OSC address: {:?}", msg.addr.as_str());
                    }
                }
            }

            OscPacket::Bundle(bundle) => {
                println!("OSC Bundle: {:?}", bundle);
            }
        }
        return 0;
    }
}

fn osc_midi_bytes(args: &[OscType]) -> Option<Vec<u8>> {
    if args.is_empty() {
        return None;
    }
    args.iter().map(|arg| match arg {
        OscType::Int(value) => u8::try_from(*value).ok(),
        _ => None,
    }).collect()
}

#[cfg(test)]
mod osc_bridge_tests {
    use super::*;

    #[test]
    fn rejects_invalid_messages_as_a_unit() {
        assert_eq!(osc_midi_bytes(&[OscType::Int(0), OscType::Int(255)]), Some(vec![0, 255]));
        assert_eq!(osc_midi_bytes(&[]), None);
        assert_eq!(osc_midi_bytes(&[OscType::Int(144), OscType::Int(256)]), None);
        assert_eq!(osc_midi_bytes(&[OscType::Int(-1)]), None);
        assert_eq!(osc_midi_bytes(&[OscType::Int(144), OscType::Float(1.0)]), None);
    }
}

struct MidiToOsc {
    osc_sender: osc_io::OscSender,
    midi_in: midi_io::MidiIn,
    verbose: bool,
    osc_path_address: String,
}

impl MidiToOsc {
    fn new(
        osc_host_address: &str,
        midi_in_port_index: usize,
        verbose: bool,
        osc_path_address: &str,
    ) -> MidiToOsc {
        MidiToOsc {
            osc_sender: osc_io::OscSender::new(osc_host_address.to_string()).unwrap_or_else(midi_error),
            verbose: verbose,
            midi_in: midi_io::MidiIn::new(midi_in_port_index).unwrap_or_else(midi_error),
            osc_path_address: osc_path_address.to_string(),
        }
    }

    fn midi_to_osc(self, running: Arc<AtomicBool>) {
        let mut message_index = 0;
        let failure = Arc::new(Mutex::new(None));
        let callback_failure = failure.clone();
        let callback_running = running.clone();

        self.midi_in.listen(
            move |time_stamp, message, _| {
                message_index = message_index + 1;
                if self.verbose {
                    println!("{} {:?}", time_stamp, message);
                }
                let osc_args = message
                    .iter()
                    .map(|&x| OscType::Int(x.into()))
                    .collect::<Vec<_>>();
                record_callback_error(
                    self.osc_sender.send(self.osc_path_address.to_string(), osc_args),
                    &callback_failure,
                    &callback_running,
                );
            },
            (),
            running,
        ).unwrap_or_else(midi_error);
        check_callback_error(&failure);
    }
}

struct LuaMidiProcessor {
    midi_in: midi_io::MidiIn,
    midi_out: midi_io::MidiOut,
    lua_processor: lua_processor::LuaProcessor,
    verbose: bool,
}

impl LuaMidiProcessor {
    fn new(
        midi_in_port_index: usize,
        midi_out_port_index: usize,
        lua_processor: lua_processor::LuaProcessor,
        verbose: bool,
    ) -> Self {
        LuaMidiProcessor {
            midi_in: midi_io::MidiIn::new(midi_in_port_index).unwrap_or_else(midi_error),
            midi_out: midi_io::MidiOut::new(midi_out_port_index).unwrap_or_else(midi_error),
            lua_processor,
            verbose,
        }
    }

    fn process_midi(mut self, running: Arc<AtomicBool>) {
        let mut message_count = 0;
        let failure = Arc::new(Mutex::new(None));
        let callback_failure = failure.clone();
        let callback_running = running.clone();

        self.midi_in.listen(
            move |_timestamp, message, _| {
                message_count += 1;
                
                if self.verbose {
                    println!("Received MIDI message #{}: {:?}", message_count, message);
                }
                
                // Process through Lua script
                match self.lua_processor.process_message(message) {
                    Ok(processed_messages) => {
                        if processed_messages.is_empty() {
                            if self.verbose {
                                println!("Message filtered by Lua script");
                            }
                        } else {
                            for processed_message in processed_messages {
                                if self.verbose {
                                    println!("Sending processed message: {:?}", processed_message);
                                }
                                let result = self.midi_out.send_full(&processed_message);
                                let failed = result.is_err();
                                record_callback_error(result, &callback_failure, &callback_running);
                                if failed {
                                    break;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("Lua processing error: {}", e);
                    }
                }
            },
            (),
            running,
        ).unwrap_or_else(midi_error);
        check_callback_error(&failure);
    }
}

fn is_host_with_port(v: &str) -> Result<String, String> {
    let addr = SocketAddrV4::from_str(v);
    match addr {
        Ok(_addr) => return Ok(String::from(v)),
        Err(_e) => Err(String::from(
            "Expects a valid IPv4 address with UDP port: xxx.xxx.xxx.xxx:port",
        )),
    }
}

fn osc_send(osc_target_host_address: &str, verbose: bool, running: Arc<AtomicBool>) {
    let (sender, receiver) = std::sync::mpsc::sync_channel(64);
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if sender.send(line).is_err() {
                break;
            }
        }
    });

    let osc_sender = OscSender::new(osc_target_host_address.to_string()).unwrap_or_else(midi_error);
    while running.load(Ordering::SeqCst) {
        let line = match receiver.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(Ok(line)) => line,
            Ok(Err(error)) => {
                eprintln!("Could not read from stdin: {error}");
                std::process::exit(1);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let mut tokens: Vec<&str> = line.split_whitespace().collect();

        // do not send empty messages
        if tokens.len() == 0 {
            if verbose {
                print!("Empty message; nothing send\n");
            }
            continue;
        }

        // else

        // check if the first token is a valid osc method (starts with '/')
        let osc_method = match tokens.get(0) {
            Some(v) => {
                if v.starts_with('/') {
                    v.to_string()
                } else {
                    format!("/{}", v)
                }
            }
            None => {
                println!("No OSC method provided");
                continue;
            }
        };

        // remove the first token
        tokens.remove(0);

        let mut osc_args: Vec<OscType> = Vec::new();

        for token in tokens {
            if let Ok(int) = token.parse::<i32>() {
                osc_args.push(OscType::Int(int));
            } else if let Ok(float) = token.parse::<f32>() {
                osc_args.push(OscType::Float(float));
            } else {
                osc_args.push(OscType::String(token.to_string()));
            }
        }

        osc_sender.send(osc_method.to_string(), osc_args.clone()).unwrap_or_else(midi_error);

        if verbose {
            print!(
                "Sent OSC message to {} with args {:?}\n",
                osc_target_host_address, osc_args
            );
        }
    }
}

fn listen_osc(address: &str, service_name: &str, handler: fn(OscPacket) -> u32, running: Arc<AtomicBool>) {
    let socket = UdpSocket::bind(address).unwrap_or_else(|error| {
        eprintln!("Could not bind OSC listener {address}: {error}");
        std::process::exit(1);
    });
    let bound_address = match socket.local_addr() {
        Ok(std::net::SocketAddr::V4(address)) => address,
        Ok(_) => unreachable!("OSC addresses are validated as IPv4"),
        Err(error) => {
            eprintln!("Could not determine OSC listener address: {error}");
            std::process::exit(1);
        }
    };
    let mdns_worker = match mdns_service_manager::MdnsService::new().and_then(|mut mdns| {
        mdns.register(service_name, "_osc._udp", bound_address)?;
        Ok(mdns)
    }) {
        Ok(mut mdns) => {
            let mdns_running = running.clone();
            Some(thread::spawn(move || {
                if let Err(error) = mdns.run_with_interrupt(mdns_running) {
                    eprintln!("mDNS worker failed: {error}");
                }
            }))
        }
        Err(error) => {
            eprintln!("Could not advertise OSC listener via mDNS: {error}");
            None
        }
    };

    println!("Listening to {bound_address}");
    let result = osc_io::OscServer::new(handler).listen_on_socket(socket, -1, running.clone());
    running.store(false, Ordering::SeqCst);
    if let Some(worker) = mdns_worker {
        if worker.join().is_err() {
            eprintln!("mDNS worker panicked");
        }
    }
    match result {
        Ok(0) => {}
        Ok(_) => std::process::exit(1),
        Err(error) => midi_error::<()>(error),
    }
}

fn setup_interrupt_handler() -> Arc<AtomicBool> {
    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    
    ctrlc::set_handler(move || {
        #[cfg(debug_assertions)]
        println!("\nReceived Ctrl+C, shutting down gracefully...");
        r.store(false, Ordering::SeqCst);
    })
    .expect("Error setting Ctrl-C handler");
    
    running
}

fn main() {
    let matches = Command::new("mot")
        .bin_name("mot")
        .version(env!("CARGO_PKG_VERSION"))
        .author("Joren Six. <joren.six@ugent.be>")
        .about("mot - Midi and OSC Tools")
        .subcommand_required(true)
        .subcommand(Command::new("midi_to_osc")
            .about("Send MIDI over OSC")
            .arg(Arg::new("verbose")
                .short('v')
                .num_args(0)
                .required(false)
                .help("print debug information verbosely"))
            .arg(Arg::new("host:port")
                .default_value("127.0.0.1:1234")
                .help("The host:port to send OSC data to")
                .value_name("host:port")
                .value_parser(is_host_with_port))
            .arg(Arg::new("osc_address")
                .default_value("/midi")
                .help("The OSC address to send MIDI to.")
                .value_name("OSC_address"))
            .arg(Arg::new("midi_input_index")
                .default_value("0") 
                .value_parser(clap::value_parser!(usize))
                .help("MIDI input device index. List the devices to get the correct index."))
            .arg(Arg::new("list")
                .short('l')
                .num_args(0)
                .required(false)
                .help("list midi input devices")))
        .subcommand(Command::new("osc_to_midi")
            .about("Translate OSC to MIDI")
            .arg(Arg::new("verbose")
                .short('v')
                .num_args(0)
                .required(false)
                .help("print debug information verbosely"))
            .arg(Arg::new("host:port")
                .default_value("127.0.0.1:1234")
                .help("The host:port to receive OSC data from")
                .value_name("host:port")
                .value_parser(is_host_with_port))
            .arg(Arg::new("osc_address")
                .default_value("/midi")
                .help("The OSC address to receive data from.")
                .value_name("OSC_address"))
            .arg(Arg::new("midi_output_index")
                .default_value("0") 
                .value_parser(clap::value_parser!(usize))
                .help("MIDI output device index. List the devices to get the correct index."))
            .arg(Arg::new("list")
                .short('l')
                .num_args(0)
                .required(false)
                .help("list MIDI output devices")))
        .subcommand(Command::new("midi_echo")
            .about("Print incoming MIDI messages.")
            .arg(Arg::new("list")
                .short('l')
                .num_args(0)
                .required(false)
                .help("list midi input devices"))
            .arg(Arg::new("midi_input_index")
                .default_value("0")
                .value_parser(clap::value_parser!(usize))
                .help("MIDI input device index. List the devices to get the correct index."))
            )
        .subcommand(Command::new("osc_echo")
            .about("Print incoming OSC messages.")
            .arg(Arg::new("verbose")
                .short('v')
                .help("print verbose information"))
            .arg(Arg::new("host:port")
                .default_value("0.0.0.0:1234")
                .help("the host:port to receive OSC data")
                .value_parser(is_host_with_port))
            )
        .subcommand(Command::new("osc_send")
            .about("Send OSC messages from STDIN. The first token of each line is the OSC method, the rest are the arguments. Only floats, ints and strings are converted to OSC types.")
            .arg(Arg::new("verbose")
                .short('v')
                .help("print verbose information"))
            .arg(Arg::new("host:port")
                .default_value("127.0.0.1:1234")
                .help("the host:port to send OSC data to")
                .value_parser(is_host_with_port))
            )
        .subcommand(Command::new("midi_roundtrip_latency")
            .about("Test MIDI roundtrip latency")
            .arg(Arg::new("list")
                .short('l')
                .num_args(0)
                .required(false)
                .help("list midi input and output devices"))
            .arg(Arg::new("midi_input_index")
                .default_value("0")
                .value_parser(clap::value_parser!(usize))
                .help("MIDI input device index. List the devices to get the correct index."))
            .arg(Arg::new("midi_output_index")
                .default_value("0")
                .value_parser(clap::value_parser!(usize))
                .help("MIDI output device index. List the devices to get the correct index."))
        )
        .subcommand(Command::new("midi_processor")
            .about("Process MIDI messages through a Lua script")
            .arg(Arg::new("verbose")
                .short('v')
                .num_args(0)
                .required(false)
                .help("print debug information verbosely"))
            .arg(Arg::new("list")
                .short('l')
                .num_args(0)
                .required(false)
                .help("list midi input and output devices"))
            .arg(Arg::new("midi_input_index")
                .default_value("0")
                .value_parser(clap::value_parser!(usize))
                .help("MIDI input device index. List the devices to get the correct index."))
            .arg(Arg::new("midi_output_index")
                .default_value("0")
                .value_parser(clap::value_parser!(usize))
                .help("MIDI output device index. List the devices to get the correct index."))
            .arg(Arg::new("script")
                .short('s')
                .long("script")
                .required_unless_present("list")
                .help("Path to the Lua script file"))
        ).get_matches();
    
    let running = setup_interrupt_handler();

    if let Some(sub_matches) = matches.subcommand_matches("midi_echo") {
        if sub_matches.value_source("list") == Some(clap::parser::ValueSource::CommandLine) {
            println! {"Listing MIDI input devices:"}
            midi_io::MidiIn::list_midi_input_ports().unwrap_or_else(midi_error);
        } else {
            let midi_input_index: usize = *sub_matches
                .get_one("midi_input_index")
                .expect("`midi_input_index` is required");
            //let midi_input_index = usize::from_str(sub_matches.value_of("midi_input_index").unwrap()).unwrap();
            if midi_io::MidiIn::check_midi_input_port_index(midi_input_index).unwrap_or_else(midi_error) {
                MidiEcho::new(midi_input_index).echo_midi(running.clone());
            }
        }
    }

    if let Some(sub_matches) = matches.subcommand_matches("osc_send") {
        let osc_target_host_address = sub_matches.get_one::<String>("host:port").unwrap();
        let verbose =
            sub_matches.value_source("verbose") == Some(clap::parser::ValueSource::CommandLine);
        osc_send(osc_target_host_address, verbose, running.clone());
    }

    if let Some(sub_matches) = matches.subcommand_matches("midi_to_osc") {
        if sub_matches.value_source("list") == Some(clap::parser::ValueSource::CommandLine) {
            midi_io::MidiIn::list_midi_input_ports().unwrap_or_else(midi_error);
        } else {
            let midi_input_index: usize = *sub_matches
                .get_one("midi_input_index")
                .expect("`midi_input_index` is required");
            let verbose =
                sub_matches.value_source("verbose") == Some(clap::parser::ValueSource::CommandLine);
            let osc_target_host_address = sub_matches.get_one::<String>("host:port").unwrap();
            let osc_target_osc_address = sub_matches.get_one::<String>("osc_address").unwrap();

            if midi_io::MidiIn::check_midi_input_port_index(midi_input_index).unwrap_or_else(midi_error) {
                MidiToOsc::new(
                    osc_target_host_address,
                    midi_input_index,
                    verbose,
                    osc_target_osc_address,
                )
                .midi_to_osc(running.clone());
            }
        }
    }

    if let Some(sub_matches) = matches.subcommand_matches("osc_to_midi") {
        if sub_matches.value_source("list") == Some(clap::parser::ValueSource::CommandLine) {
            midi_io::MidiOut::list_midi_output_ports().unwrap_or_else(midi_error);
        } else {
            let midi_output_index: usize = *sub_matches
                .get_one("midi_output_index")
                .expect("`midi_output_index` is required");
            let verbose =
                sub_matches.value_source("verbose") == Some(clap::parser::ValueSource::CommandLine);
            let osc_host_address = sub_matches.get_one::<String>("host:port").unwrap();
            let osc_method_address = sub_matches.get_one::<String>("osc_address").unwrap();

            if midi_io::MidiOut::check_midi_output_port_index(midi_output_index).unwrap_or_else(midi_error) {
                let osc_to_midi = OscToMidi::new(
                    osc_host_address,
                    midi_output_index,
                    verbose,
                    osc_method_address,
                );
                INSTANCE.set(Mutex::new(osc_to_midi)).unwrap();

                listen_osc(
                    osc_host_address,
                    "mot-osc-listener",
                    OscToMidi::forward_osc_packet_to_midi,
                    running.clone(),
                );
            }
        }
    }

    if let Some(sub_matches) = matches.subcommand_matches("osc_echo") {
        let addr = sub_matches.get_one::<String>("host:port").unwrap();
        
        listen_osc(
            addr,
            "mot-osc-echo",
            osc_io::OscServer::echo_osc_packet,
            running.clone(),
        );
    }

    if let Some(sub_matches) = matches.subcommand_matches("midi_roundtrip_latency") {
        if sub_matches.value_source("list") == Some(clap::parser::ValueSource::CommandLine) {
            midi_io::MidiIn::list_midi_input_ports().unwrap_or_else(midi_error);
            midi_io::MidiOut::list_midi_output_ports().unwrap_or_else(midi_error);
        } else {
            let midi_input_index: usize = *sub_matches
                .get_one("midi_input_index")
                .expect("`midi_input_index` is required");
            let midi_output_index: usize = *sub_matches
                .get_one("midi_output_index")
                .expect("`midi_output_index` is required");
            println! {"MIDI roundtrip latency application."}
            if midi_io::MidiIn::check_midi_input_port_index(midi_input_index).unwrap_or_else(midi_error)
                && midi_io::MidiOut::check_midi_output_port_index(midi_output_index).unwrap_or_else(midi_error)
            {
                MidiRoundTrip::new(midi_input_index, midi_output_index).respond_to_midi(running.clone());
            }
        }
    }

    if let Some(sub_matches) = matches.subcommand_matches("midi_processor") {
        if sub_matches.value_source("list") == Some(clap::parser::ValueSource::CommandLine) {
            midi_io::MidiIn::list_midi_input_ports().unwrap_or_else(midi_error);
            midi_io::MidiOut::list_midi_output_ports().unwrap_or_else(midi_error);
        } else {
            let midi_input_index: usize = *sub_matches
                .get_one("midi_input_index")
                .expect("`midi_input_index` is required");
            let midi_output_index: usize = *sub_matches
                .get_one("midi_output_index")
                .expect("`midi_output_index` is required");
            let script_path = sub_matches.get_one::<String>("script").unwrap();
            let verbose = 
                sub_matches.value_source("verbose") == Some(clap::parser::ValueSource::CommandLine);
            
            println!("MIDI Processor");
            println!("Loading Lua script: {}", script_path);
            
            let lua_processor = lua_processor::LuaProcessor::new(script_path).unwrap_or_else(|error| {
                eprintln!("Error loading Lua script {}: {}", script_path, error);
                std::process::exit(1);
            });

            if midi_io::MidiIn::check_midi_input_port_index(midi_input_index).unwrap_or_else(midi_error)
                && midi_io::MidiOut::check_midi_output_port_index(midi_output_index).unwrap_or_else(midi_error)
            {
                let processor = LuaMidiProcessor::new(
                    midi_input_index, midi_output_index, lua_processor, verbose,
                );
                println!("Lua script loaded successfully. Processing MIDI...");
                processor.process_midi(running.clone());
            }
        }
    }
}
