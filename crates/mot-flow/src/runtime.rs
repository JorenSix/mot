//! Headless flow runtime: one worker thread per node, messages passed over
//! channels. A failing node reports an error and stops; the rest keep running.
//! Nodes with inputs stop once every upstream node has stopped.

use crate::model::{Flow, NodeKind};
use crate::events::FlowEventSender;
#[cfg(test)]
use crate::events::{event_channel, FlowEventReceiver};
use crate::validate::{validate, FlowError};
use mot_core::bridge::{describe_osc_packet, midi_to_osc_args, osc_midi_bytes, parse_osc_line};
use mot_core::lua_processor::LuaProcessor;
use mot_core::mdns_service_manager::MdnsService;
use mot_core::midi_io::{self, MidiOut};
use mot_core::osc_io::{OscSender, OscServer};
use rosc::{OscMessage, OscPacket};
use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Each downstream node retains at most this many pending messages.
/// New messages are dropped when full; MIDI callbacks never wait for consumers.
const INPUT_CAPACITY: usize = 256;

const POLL: Duration = Duration::from_millis(50);
/// How long `stop` waits for workers. A worker blocked in a call that cannot
/// be interrupted is left to finish on its own instead of freezing the caller.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// A message travelling along an edge.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Midi(Vec<u8>),
    Osc(OscPacket),
}

impl Message {
    pub fn describe(&self) -> String {
        match self {
            Message::Midi(bytes) => format!("MIDI {bytes:?}"),
            Message::Osc(packet) => describe_osc_packet(packet),
        }
    }
}

/// What the runtime reports to the CLI or GUI.
#[derive(Clone, Debug, PartialEq)]
pub enum FlowEvent {
    /// The node opened its ports and is running.
    Started { node: u32 },
    /// An OSC Receive node is bound to this address.
    Listening { node: u32, address: SocketAddr },
    /// A Monitor node received a message.
    Monitor { node: u32, line: String },
    /// A problem that does not stop the node, such as a Lua error for one message.
    Warning { node: u32, message: String },
    /// The node failed and stopped.
    Error { node: u32, message: String },
    /// The node stopped.
    Stopped { node: u32 },
}

/// Sends to every downstream node and counts what the node produced.
#[derive(Clone)]
struct Outputs {
    targets: Vec<SyncSender<Message>>,
    count: Arc<AtomicU64>,
}

impl Outputs {
    fn send(&self, message: Message) {
        self.count.fetch_add(1, Ordering::Relaxed);
        if let Some((last, rest)) = self.targets.split_last() {
            for target in rest {
                // A stopped downstream node is not an error for this node.
                let _ = target.try_send(message.clone());
            }
            let _ = last.try_send(message);
        }
    }
}

/// Everything a worker needs.
struct Worker {
    id: u32,
    kind: NodeKind,
    input: Option<Receiver<Message>>,
    outputs: Outputs,
    trigger: Option<Receiver<()>>,
    events: FlowEventSender,
    running: Arc<AtomicBool>,
}

/// A running flow. Dropping it stops the flow.
pub struct FlowHandle {
    running: Arc<AtomicBool>,
    workers: Vec<(u32, JoinHandle<()>)>,
    triggers: HashMap<u32, SyncSender<()>>,
    activity: HashMap<u32, Arc<AtomicU64>>,
}

impl FlowHandle {
    /// Queues a Manual node message. At most one trigger may be pending.
    /// Returns false for other nodes, stopped nodes, or an already full queue.
    pub fn trigger(&self, node: u32) -> bool {
        self.triggers.get(&node).is_some_and(|trigger| trigger.try_send(()).is_ok())
    }

    /// Messages the node has received (sinks) or produced (all other nodes).
    pub fn activity(&self, node: u32) -> u64 {
        self.activity.get(&node).map_or(0, |count| count.load(Ordering::Relaxed))
    }

    /// True while at least one node is running and the flow was not stopped.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst) && self.workers.iter().any(|(_, worker)| !worker.is_finished())
    }

    /// Stops every node and waits for the workers to finish.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.triggers.clear();
        let deadline = std::time::Instant::now() + STOP_TIMEOUT;
        while self.workers.iter().any(|(_, worker)| !worker.is_finished())
            && std::time::Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(10));
        }
        for (_, worker) in self.workers.drain(..) {
            if worker.is_finished() {
                let _ = worker.join();
            }
            // Otherwise the thread is detached; it exits when its call returns.
        }
    }
}

impl Drop for FlowHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Validates and starts a flow.
pub fn start(flow: &Flow, events: FlowEventSender) -> Result<FlowHandle, Vec<FlowError>> {
    start_with_flag(flow, events, Arc::new(AtomicBool::new(true)))
}

/// Starts a flow that also stops when `running` is cleared, for example by Ctrl+C.
pub fn start_with_flag(
    flow: &Flow,
    events: FlowEventSender,
    running: Arc<AtomicBool>,
) -> Result<FlowHandle, Vec<FlowError>> {
    let errors = validate(flow);
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut inputs: HashMap<u32, (SyncSender<Message>, Receiver<Message>)> = HashMap::new();
    for node in &flow.nodes {
        if !node.kind.inputs().is_empty() {
            inputs.insert(node.id, sync_channel(INPUT_CAPACITY));
        }
    }
    let mut targets: HashMap<u32, Vec<SyncSender<Message>>> = HashMap::new();
    for edge in &flow.edges {
        let sender = inputs[&edge.to.node].0.clone();
        targets.entry(edge.from.node).or_default().push(sender);
    }

    let mut handle = FlowHandle {
        running: running.clone(),
        workers: Vec::new(),
        triggers: HashMap::new(),
        activity: HashMap::new(),
    };
    let mut workers = Vec::new();
    for node in &flow.nodes {
        let count = Arc::new(AtomicU64::new(0));
        handle.activity.insert(node.id, count.clone());
        let trigger = if node.kind.is_manual() {
            let (sender, receiver) = sync_channel(1);
            handle.triggers.insert(node.id, sender);
            Some(receiver)
        } else {
            None
        };
        workers.push(Worker {
            id: node.id,
            kind: node.kind.clone(),
            // Only the worker keeps its receiver; the original senders are
            // dropped below so inputs disconnect when upstream nodes stop.
            input: inputs.remove(&node.id).map(|(_, receiver)| receiver),
            outputs: Outputs { targets: targets.remove(&node.id).unwrap_or_default(), count },
            trigger,
            events: events.clone(),
            running: running.clone(),
        });
    }
    drop(inputs);

    for worker in workers {
        let id = worker.id;
        let spawned = thread::Builder::new()
            .name(format!("mot-node-{id}"))
            .spawn(move || run_worker(worker));
        match spawned {
            Ok(join) => handle.workers.push((id, join)),
            Err(error) => {
                let _ = events.send(FlowEvent::Error { node: id, message: format!("could not start thread: {error}") });
            }
        }
    }
    Ok(handle)
}

fn run_worker(worker: Worker) {
    let id = worker.id;
    let events = worker.events.clone();
    let result = match worker.kind.clone() {
        NodeKind::MidiIn { port } => run_midi_in(&worker, &port.selector()),
        NodeKind::MidiOut { port } => MidiOut::open(&port.selector())
            .and_then(|mut out| sink(&worker, |message| match message {
                Message::Midi(bytes) => out.send_full(&bytes),
                Message::Osc(_) => Ok(()),
            })),
        NodeKind::OscReceive { bind, mdns_name } => run_osc_receive(&worker, &bind, mdns_name.as_deref()),
        NodeKind::OscSend { target } => OscSender::new(target).and_then(|sender| {
            sink(&worker, |message| match message {
                Message::Osc(packet) => sender.send_packet(&packet),
                Message::Midi(_) => Ok(()),
            })
        }),
        NodeKind::LuaProcessor { script } => LuaProcessor::new_with_running(&script, worker.running.clone())
            .map_err(|error| format!("could not load Lua script {script}: {error}"))
            .and_then(|lua| {
                transform(&worker, |message, outputs| {
                    if let Message::Midi(bytes) = message {
                        let processed = lua.process_message(&bytes)
                            .map_err(|error| format!("Lua processing error: {error}"))?;
                        for bytes in processed {
                            outputs.send(Message::Midi(bytes));
                        }
                    }
                    Ok(())
                })
            }),
        NodeKind::MidiToOsc { address } => transform(&worker, |message, outputs| {
            if let Message::Midi(bytes) = message {
                outputs.send(Message::Osc(OscPacket::Message(OscMessage {
                    addr: address.clone(),
                    args: midi_to_osc_args(&bytes),
                })));
            }
            Ok(())
        }),
        NodeKind::OscToMidi { address } => transform(&worker, |message, outputs| {
            if let Message::Osc(packet) = message {
                for bytes in osc_packet_midi(&packet, &address) {
                    outputs.send(Message::Midi(bytes));
                }
            }
            Ok(())
        }),
        NodeKind::Monitor => sink(&worker, |message| {
            let _ = events.send(FlowEvent::Monitor { node: id, line: message.describe() });
            Ok(())
        }),
        NodeKind::ManualOsc { message } => {
            let (addr, args) = parse_osc_line(&message).expect("validated");
            run_manual(&worker, Message::Osc(OscPacket::Message(OscMessage { addr, args })))
        }
        NodeKind::ManualMidi { bytes } => run_manual(&worker, Message::Midi(bytes)),
    };
    if let Err(message) = result {
        let _ = events.send(FlowEvent::Error { node: id, message });
    }
    let _ = events.send(FlowEvent::Stopped { node: id });
}

/// Handling one message failed: report a warning and continue with the next message.
type Failure = String;

/// Collects MIDI bytes from OSC messages sent to `address`, including those in bundles.
fn osc_packet_midi(packet: &OscPacket, address: &str) -> Vec<Vec<u8>> {
    match packet {
        OscPacket::Message(message) if message.addr == address => {
            osc_midi_bytes(&message.args).into_iter().collect()
        }
        OscPacket::Message(_) => Vec::new(),
        OscPacket::Bundle(bundle) => bundle.content.iter().flat_map(|p| osc_packet_midi(p, address)).collect(),
    }
}

fn started(worker: &Worker) {
    let _ = worker.events.send(FlowEvent::Started { node: worker.id });
}

/// Receives messages until stopped or until every upstream node has stopped.
fn each_input<F>(worker: &Worker, mut handle: F) -> Result<(), String>
where
    F: FnMut(Message) -> Result<(), Failure>,
{
    started(worker);
    let input = worker.input.as_ref().expect("node with an input");
    while worker.running.load(Ordering::SeqCst) {
        match input.recv_timeout(POLL) {
            Ok(message) => {
                if let Err(message) = handle(message) {
                    let _ = worker.events.send(FlowEvent::Warning { node: worker.id, message });
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

/// A node that consumes messages; activity counts received messages.
fn sink<F>(worker: &Worker, mut handle: F) -> Result<(), String>
where
    F: FnMut(Message) -> Result<(), Failure>,
{
    let count = worker.outputs.count.clone();
    each_input(worker, |message| {
        count.fetch_add(1, Ordering::Relaxed);
        handle(message)
    })
}

/// A node that turns each input message into zero or more output messages.
fn transform<F>(worker: &Worker, mut handle: F) -> Result<(), String>
where
    F: FnMut(Message, &Outputs) -> Result<(), Failure>,
{
    let outputs = worker.outputs.clone();
    each_input(worker, |message| handle(message, &outputs))
}

fn wait_until_stopped(worker: &Worker) {
    while worker.running.load(Ordering::SeqCst) {
        thread::sleep(POLL);
    }
}

fn run_midi_in(worker: &Worker, selector: &midi_io::PortSelector) -> Result<(), String> {
    let outputs = worker.outputs.clone();
    let _connection = midi_io::connect_input(selector, move |_, bytes| outputs.send(Message::Midi(bytes.to_vec())))?;
    started(worker);
    wait_until_stopped(worker);
    Ok(())
}

fn run_osc_receive(worker: &Worker, bind: &str, mdns_name: Option<&str>) -> Result<(), String> {
    let socket = UdpSocket::bind(bind).map_err(|error| format!("Could not bind OSC listener {bind}: {error}"))?;
    let address = socket.local_addr().map_err(|error| format!("Could not determine OSC listener address: {error}"))?;
    let _ = worker.events.send(FlowEvent::Listening { node: worker.id, address });

    let mdns_running = Arc::new(AtomicBool::new(true));
    let mdns_worker = match (mdns_name, address) {
        (Some(name), SocketAddr::V4(v4)) => match MdnsService::new().and_then(|mut mdns| {
            mdns.register(name, "_osc._udp", v4)?;
            Ok(mdns)
        }) {
            Ok(mut mdns) => {
                let flag = mdns_running.clone();
                Some(thread::spawn(move || mdns.run_with_interrupt(flag).map_err(|error| error.to_string())))
            }
            Err(error) => {
                let _ = worker.events.send(FlowEvent::Warning {
                    node: worker.id,
                    message: format!("Could not advertise OSC listener via mDNS: {error}"),
                });
                None
            }
        },
        _ => None,
    };

    started(worker);
    let outputs = worker.outputs.clone();
    let result = OscServer::new(|packet| {
        outputs.send(Message::Osc(packet));
        0
    })
    .listen_on_socket(socket, -1, worker.running.clone());

    mdns_running.store(false, Ordering::SeqCst);
    if let Some(mdns) = mdns_worker {
        match mdns.join() {
            Ok(Err(error)) => {
                let _ = worker.events.send(FlowEvent::Warning { node: worker.id, message: format!("mDNS worker failed: {error}") });
            }
            Err(_) => {
                let _ = worker.events.send(FlowEvent::Warning { node: worker.id, message: "mDNS worker panicked".into() });
            }
            Ok(Ok(())) => {}
        }
    }
    result.map(|_| ())
}

fn run_manual(worker: &Worker, message: Message) -> Result<(), String> {
    started(worker);
    let trigger = worker.trigger.as_ref().expect("manual node");
    while worker.running.load(Ordering::SeqCst) {
        match trigger.recv_timeout(POLL) {
            Ok(()) => worker.outputs.send(message.clone()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => wait_until_stopped(worker),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MidiPort;
    use rosc::OscType;
    use std::time::Instant;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn script(name: &str) -> String {
        format!("{}/../../scripts/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn full_downstream_drops_new_messages_without_blocking_other_targets() {
        let (slow, slow_receiver) = sync_channel(INPUT_CAPACITY);
        let (fast, fast_receiver) = sync_channel(INPUT_CAPACITY);
        let output = Outputs {
            targets: vec![slow, fast],
            count: Arc::new(AtomicU64::new(0)),
        };
        let message = Message::Midi(vec![0x90, 60, 127]);
        for _ in 0..INPUT_CAPACITY {
            output.send(message.clone());
            assert_eq!(fast_receiver.try_recv().unwrap(), message);
        }
        // A full first target must neither block nor prevent delivery to others.
        for _ in 0..10_000 {
            output.send(message.clone());
            assert_eq!(fast_receiver.try_recv().unwrap(), message);
        }
        assert_eq!(slow_receiver.try_iter().count(), INPUT_CAPACITY);
        output.send(message.clone());
        assert_eq!(slow_receiver.try_recv().unwrap(), message);
    }

    #[test]
    fn manual_trigger_queue_rejects_repeated_pending_triggers() {
        let (sender, receiver) = sync_channel(1);
        let handle = FlowHandle {
            running: Arc::new(AtomicBool::new(true)),
            workers: Vec::new(),
            triggers: HashMap::from([(1, sender)]),
            activity: HashMap::new(),
        };
        assert!(handle.trigger(1));
        assert!(!handle.trigger(1));
        assert!(!handle.trigger(99));
        receiver.try_recv().unwrap();
        assert!(handle.trigger(1));
    }

    /// A UDP socket the flow can send OSC to.
    fn osc_sink() -> (UdpSocket, String) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        let address = socket.local_addr().unwrap().to_string();
        (socket, address)
    }

    fn receive(socket: &UdpSocket) -> OscPacket {
        let mut buf = [0u8; 65535];
        let (size, _) = socket.recv_from(&mut buf).expect("OSC packet from the flow");
        rosc::decoder::decode_udp(&buf[..size]).unwrap().1
    }

    /// Flow events seen by a test. Events that do not match one wait stay
    /// available for later waits, so the order in which nodes start is irrelevant.
    struct Events {
        receiver: FlowEventReceiver,
        seen: Vec<FlowEvent>,
    }

    fn events() -> (FlowEventSender, Events) {
        let (sender, receiver) = event_channel();
        (sender, Events { receiver, seen: Vec::new() })
    }

    fn wait_for<F: FnMut(&FlowEvent) -> bool>(events: &mut Events, mut wanted: F) -> FlowEvent {
        if let Some(index) = events.seen.iter().position(&mut wanted) {
            return events.seen.remove(index);
        }
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = events.receiver.recv_timeout(left).expect("expected flow event");
            if wanted(&event) {
                return event;
            }
            events.seen.push(event);
        }
    }

    fn listening(events: &mut Events, node: u32) -> SocketAddr {
        match wait_for(events, |e| matches!(e, FlowEvent::Listening { node: n, .. } if *n == node)) {
            FlowEvent::Listening { address, .. } => address,
            _ => unreachable!(),
        }
    }

    fn send_osc(to: SocketAddr, addr: &str, args: Vec<OscType>) {
        let sender = OscSender::new(to.to_string()).unwrap();
        sender.send(addr.into(), args).unwrap();
    }

    fn ints(values: &[i32]) -> Vec<OscType> {
        values.iter().map(|&v| OscType::Int(v)).collect()
    }

    fn message(packet: OscPacket) -> OscMessage {
        match packet {
            OscPacket::Message(message) => message,
            other => panic!("expected message, got {other:?}"),
        }
    }

    #[test]
    fn invalid_flows_do_not_start() {
        let mut flow = Flow::new();
        flow.add(NodeKind::OscSend { target: "nope".into() });
        let (tx, _rx) = events();
        let errors = start(&flow, tx).err().unwrap();
        assert!(errors[0].message.contains("invalid target"));
    }

    #[test]
    fn forwards_osc_and_fans_out_to_a_monitor() {
        let (sink_socket, sink_address) = osc_sink();
        let mut flow = Flow::new();
        let receive_node = flow.add(NodeKind::OscReceive { bind: "127.0.0.1:0".into(), mdns_name: None });
        let send = flow.add(NodeKind::OscSend { target: sink_address });
        let monitor = flow.add(NodeKind::Monitor);
        flow.connect(receive_node, send);
        flow.connect(receive_node, monitor);
        let (tx, mut rx) = events();
        let handle = start(&flow, tx).unwrap();
        let address = listening(&mut rx, receive_node);
        wait_for(&mut rx, |e| *e == FlowEvent::Started { node: send });

        send_osc(address, "/hello", vec![OscType::Int(1), OscType::String("x".into())]);
        let got = message(receive(&sink_socket));
        assert_eq!(got.addr, "/hello");
        assert_eq!(got.args, vec![OscType::Int(1), OscType::String("x".into())]);
        let FlowEvent::Monitor { line, .. } = wait_for(&mut rx, |e| matches!(e, FlowEvent::Monitor { .. })) else { unreachable!() };
        assert!(line.contains("/hello"), "{line}");
        assert_eq!(handle.activity(receive_node), 1);
        assert_eq!(handle.activity(send), 1);
        assert!(handle.is_running());

        let begin = Instant::now();
        handle.stop();
        assert!(begin.elapsed() < Duration::from_secs(1), "stop took {:?}", begin.elapsed());
    }

    #[test]
    fn osc_midi_bridges_and_lua_preserve_bytes() {
        let (sink_socket, sink_address) = osc_sink();
        let mut flow = Flow::new();
        let receive_node = flow.add(NodeKind::OscReceive { bind: "127.0.0.1:0".into(), mdns_name: None });
        let to_midi = flow.add(NodeKind::OscToMidi { address: "/midi".into() });
        let lua = flow.add(NodeKind::LuaProcessor { script: script("velocity_filter.lua") });
        let to_osc = flow.add(NodeKind::MidiToOsc { address: "/out".into() });
        let send = flow.add(NodeKind::OscSend { target: sink_address });
        flow.connect(receive_node, to_midi);
        flow.connect(to_midi, lua);
        flow.connect(lua, to_osc);
        flow.connect(to_osc, send);
        let (tx, mut rx) = events();
        let _handle = start(&flow, tx).unwrap();
        let address = listening(&mut rx, receive_node);
        wait_for(&mut rx, |e| *e == FlowEvent::Started { node: lua });
        wait_for(&mut rx, |e| *e == FlowEvent::Started { node: send });

        // Ignored: wrong address, invalid bytes, and (by the script) a soft note.
        send_osc(address, "/other", ints(&[144, 60, 100]));
        send_osc(address, "/midi", ints(&[144, 300]));
        send_osc(address, "/midi", ints(&[144, 60, 10]));
        send_osc(address, "/midi", ints(&[144, 60, 100]));
        let got = message(receive(&sink_socket));
        assert_eq!(got.addr, "/out");
        assert_eq!(got.args, ints(&[144, 60, 100]));
    }

    #[test]
    fn manual_nodes_send_when_triggered() {
        let (sink_socket, sink_address) = osc_sink();
        let mut flow = Flow::new();
        let manual = flow.add(NodeKind::ManualOsc { message: "ping 1 0.5 hi".into() });
        let manual_midi = flow.add(NodeKind::ManualMidi { bytes: vec![0x90, 64, 1] });
        let to_osc = flow.add(NodeKind::MidiToOsc { address: "/midi".into() });
        let send = flow.add(NodeKind::OscSend { target: sink_address });
        flow.connect(manual, send);
        flow.connect(manual_midi, to_osc);
        flow.connect(to_osc, send);
        let (tx, mut rx) = events();
        let handle = start(&flow, tx).unwrap();
        wait_for(&mut rx, |e| *e == FlowEvent::Started { node: send });
        assert!(!handle.trigger(send));
        assert!(handle.trigger(manual));
        let got = message(receive(&sink_socket));
        assert_eq!(got.addr, "/ping");
        assert_eq!(got.args, vec![OscType::Int(1), OscType::Float(0.5), OscType::String("hi".into())]);
        assert!(handle.trigger(manual_midi));
        assert_eq!(message(receive(&sink_socket)).args, ints(&[0x90, 64, 1]));
        assert_eq!(handle.activity(manual), 1);
    }

    #[test]
    fn failing_nodes_report_errors_and_others_keep_running() {
        let occupied = UdpSocket::bind("127.0.0.1:0").unwrap();
        let (sink_socket, sink_address) = osc_sink();
        let mut flow = Flow::new();
        let bad_bind = flow.add(NodeKind::OscReceive { bind: occupied.local_addr().unwrap().to_string(), mdns_name: None });
        let bad_monitor = flow.add(NodeKind::Monitor);
        let bad_lua = flow.add(NodeKind::LuaProcessor { script: "missing-mot-script.lua".into() });
        let bad_midi = flow.add(NodeKind::MidiOut { port: MidiPort::Index(999) });
        let manual = flow.add(NodeKind::ManualMidi { bytes: vec![1, 2, 3] });
        let to_osc = flow.add(NodeKind::MidiToOsc { address: "/ok".into() });
        let send = flow.add(NodeKind::OscSend { target: sink_address });
        flow.connect(bad_bind, bad_monitor);
        flow.connect(manual, bad_lua);
        flow.connect(manual, bad_midi);
        flow.connect(manual, to_osc);
        flow.connect(to_osc, send);
        let (tx, mut rx) = events();
        let handle = start(&flow, tx).unwrap();

        let mut errors = HashMap::new();
        while errors.len() < 3 {
            if let FlowEvent::Error { node, message } = wait_for(&mut rx, |e| matches!(e, FlowEvent::Error { .. })) {
                errors.insert(node, message);
            }
        }
        assert!(errors[&bad_bind].contains("Could not bind OSC listener"), "{errors:?}");
        assert!(errors[&bad_lua].contains("could not load Lua script"), "{errors:?}");
        assert!(errors[&bad_midi].contains("MIDI") , "{errors:?}");
        // The monitor stops because its only upstream node stopped.
        wait_for(&mut rx, |e| *e == FlowEvent::Stopped { node: bad_monitor });

        assert!(handle.trigger(manual));
        assert_eq!(message(receive(&sink_socket)).args, ints(&[1, 2, 3]));
        assert!(handle.is_running());
    }

    #[test]
    fn lua_errors_for_one_message_are_warnings() {
        let dir = std::env::temp_dir().join(format!("mot-lua-warn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.lua");
        std::fs::write(&path, "function process_midi(m) if m[1] == 1 then error('boom') end return m end").unwrap();
        let (sink_socket, sink_address) = osc_sink();
        let mut flow = Flow::new();
        let bad = flow.add(NodeKind::ManualMidi { bytes: vec![1] });
        let good = flow.add(NodeKind::ManualMidi { bytes: vec![2] });
        let lua = flow.add(NodeKind::LuaProcessor { script: path.to_string_lossy().into() });
        let to_osc = flow.add(NodeKind::MidiToOsc { address: "/m".into() });
        let send = flow.add(NodeKind::OscSend { target: sink_address });
        flow.connect(bad, lua);
        flow.connect(good, lua);
        flow.connect(lua, to_osc);
        flow.connect(to_osc, send);
        let (tx, mut rx) = events();
        let handle = start(&flow, tx).unwrap();
        wait_for(&mut rx, |e| *e == FlowEvent::Started { node: lua });
        wait_for(&mut rx, |e| *e == FlowEvent::Started { node: send });
        handle.trigger(bad);
        let FlowEvent::Warning { message, .. } = wait_for(&mut rx, |e| matches!(e, FlowEvent::Warning { .. })) else { unreachable!() };
        assert!(message.contains("boom"), "{message}");
        handle.trigger(good);
        assert_eq!(message_args(receive(&sink_socket)), ints(&[2]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn message_args(packet: OscPacket) -> Vec<OscType> {
        message(packet).args
    }

    #[test]
    fn external_flag_stops_the_flow() {
        let mut flow = Flow::new();
        flow.add(NodeKind::ManualMidi { bytes: vec![1] });
        let running = Arc::new(AtomicBool::new(true));
        let (tx, mut rx) = events();
        let handle = start_with_flag(&flow, tx, running.clone()).unwrap();
        wait_for(&mut rx, |e| matches!(e, FlowEvent::Started { .. }));
        running.store(false, Ordering::SeqCst);
        wait_for(&mut rx, |e| matches!(e, FlowEvent::Stopped { .. }));
        assert!(!handle.is_running());
    }

    #[test]
    fn endless_lua_initialization_does_not_leave_a_worker_running() {
        let dir = std::env::temp_dir().join(format!("mot-lua-init-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loop.lua");
        std::fs::write(&path, "while true do end; function process_midi(m) return m end").unwrap();
        let mut flow = Flow::new();
        let lua = flow.add(NodeKind::LuaProcessor { script: path.to_string_lossy().into() });
        let (tx, mut rx) = events();
        let handle = start(&flow, tx).unwrap();
        thread::sleep(Duration::from_millis(100));
        let begin = Instant::now();
        handle.stop();
        assert!(begin.elapsed() < Duration::from_secs(1));
        wait_for(&mut rx, |event| *event == FlowEvent::Stopped { node: lua });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn endless_lua_scripts_do_not_block_stop() {
        let dir = std::env::temp_dir().join(format!("mot-lua-loop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loop.lua");
        std::fs::write(&path, "function process_midi(m) while true do end end").unwrap();
        let mut flow = Flow::new();
        let manual = flow.add(NodeKind::ManualMidi { bytes: vec![1] });
        let lua = flow.add(NodeKind::LuaProcessor { script: path.to_string_lossy().into() });
        let monitor = flow.add(NodeKind::Monitor);
        flow.connect(manual, lua);
        flow.connect(lua, monitor);
        let (tx, mut rx) = events();
        let handle = start(&flow, tx).unwrap();
        wait_for(&mut rx, |e| *e == FlowEvent::Started { node: lua });
        handle.trigger(manual);
        thread::sleep(Duration::from_millis(100));
        let begin = Instant::now();
        handle.stop();
        assert!(begin.elapsed() < Duration::from_secs(1), "stop took {:?}", begin.elapsed());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_sends_are_warnings() {
        let mut flow = Flow::new();
        let manual = flow.add(NodeKind::ManualOsc { message: format!("/big {}", "x".repeat(70_000)) });
        let send = flow.add(NodeKind::OscSend { target: "127.0.0.1:9".into() });
        flow.connect(manual, send);
        let (tx, mut rx) = events();
        let handle = start(&flow, tx).unwrap();
        wait_for(&mut rx, |e| *e == FlowEvent::Started { node: send });
        handle.trigger(manual);
        let FlowEvent::Warning { node, message } = wait_for(&mut rx, |e| matches!(e, FlowEvent::Warning { .. })) else { unreachable!() };
        assert_eq!(node, send);
        assert!(message.contains("Could not send OSC packet"), "{message}");
        assert!(handle.is_running());
    }

    #[test]
    fn bundles_are_unpacked_for_midi() {
        let bundle = OscPacket::Bundle(rosc::OscBundle {
            timetag: rosc::OscTime { seconds: 0, fractional: 1 },
            content: vec![
                OscPacket::Message(OscMessage { addr: "/midi".into(), args: ints(&[1, 2]) }),
                OscPacket::Message(OscMessage { addr: "/x".into(), args: ints(&[3]) }),
                OscPacket::Message(OscMessage { addr: "/midi".into(), args: ints(&[4]) }),
            ],
        });
        assert_eq!(osc_packet_midi(&bundle, "/midi"), vec![vec![1, 2], vec![4]]);
    }
}
