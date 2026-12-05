//! Checks a flow before it runs: structure, port types, cycles and settings.

use crate::model::{Flow, MidiPort, NodeKind};
use mot_core::bridge::{is_host_with_port, parse_osc_line};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fmt;

/// A problem with a flow, attached to a node when possible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowError {
    pub node: Option<u32>,
    pub message: String,
}

impl FlowError {
    pub fn node(node: u32, message: impl Into<String>) -> FlowError {
        FlowError { node: Some(node), message: message.into() }
    }

    pub fn flow(message: impl Into<String>) -> FlowError {
        FlowError { node: None, message: message.into() }
    }
}

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.node {
            Some(node) => write!(f, "node {node}: {}", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

/// Returns every problem found; an empty list means the flow can run.
pub fn validate(flow: &Flow) -> Vec<FlowError> {
    let mut errors = Vec::new();
    let mut kinds: HashMap<u32, &NodeKind> = HashMap::new();
    for node in &flow.nodes {
        match kinds.entry(node.id) {
            Entry::Occupied(_) => errors.push(FlowError::node(node.id, "duplicate node id")),
            Entry::Vacant(entry) => {
                entry.insert(&node.kind);
            }
        }
        check_settings(node.id, &node.kind, &mut errors);
    }

    let mut seen = HashSet::new();
    for edge in &flow.edges {
        let (Some(from), Some(to)) = (kinds.get(&edge.from.node), kinds.get(&edge.to.node)) else {
            for end in [edge.from.node, edge.to.node] {
                if !kinds.contains_key(&end) {
                    errors.push(FlowError::flow(format!("connection refers to unknown node {end}")));
                }
            }
            continue;
        };
        let Some(output) = from.outputs().get(edge.from.port) else {
            errors.push(FlowError::node(edge.from.node, format!("{} has no output {}", from.title(), edge.from.port)));
            continue;
        };
        let Some(input) = to.inputs().get(edge.to.port) else {
            errors.push(FlowError::node(edge.to.node, format!("{} has no input {}", to.title(), edge.to.port)));
            continue;
        };
        if !output.connects_to(*input) {
            errors.push(FlowError::node(
                edge.to.node,
                format!("cannot connect {} output of node {} to {} input", output.label(), edge.from.node, input.label()),
            ));
        }
        if edge.from.node == edge.to.node {
            errors.push(FlowError::node(edge.to.node, "a node cannot connect to itself"));
        } else if !seen.insert(*edge) {
            errors.push(FlowError::node(edge.to.node, format!("duplicate connection from node {}", edge.from.node)));
        }
    }

    if let Some(node) = find_cycle(flow) {
        errors.push(FlowError::node(node, "connections form a loop"));
    }
    errors
}

fn check_settings(id: u32, kind: &NodeKind, errors: &mut Vec<FlowError>) {
    let mut fail = |message: String| errors.push(FlowError::node(id, message));
    match kind {
        NodeKind::MidiIn { port } | NodeKind::MidiOut { port } => match port {
            MidiPort::Virtual(_) if !cfg!(target_family = "unix") => {
                fail("virtual MIDI ports are only supported on macOS and Linux".into())
            }
            MidiPort::Virtual(name) | MidiPort::Name(name) if name.trim().is_empty() => {
                fail("MIDI port name is empty".into())
            }
            _ => {}
        },
        NodeKind::OscReceive { bind, mdns_name } => {
            if is_host_with_port(bind).is_err() {
                fail(format!("invalid listen address {bind:?}; expected IPv4 host:port"));
            }
            if matches!(mdns_name, Some(name) if name.trim().is_empty()) {
                fail("mDNS service name is empty".into());
            }
        }
        NodeKind::OscSend { target } => {
            if is_host_with_port(target).is_err() {
                fail(format!("invalid target {target:?}; expected IPv4 host:port"));
            }
        }
        NodeKind::LuaProcessor { script } => {
            if script.trim().is_empty() {
                fail("no Lua script selected".into());
            }
        }
        NodeKind::MidiToOsc { address } | NodeKind::OscToMidi { address } => {
            if !address.starts_with('/') {
                fail(format!("OSC address {address:?} must start with '/'"));
            }
        }
        NodeKind::ManualOsc { message } => {
            if parse_osc_line(message).is_none() {
                fail("OSC message is empty".into());
            }
        }
        NodeKind::ManualMidi { bytes } => {
            if bytes.is_empty() {
                fail("MIDI message is empty".into());
            }
        }
        NodeKind::Monitor => {}
    }
}

/// Returns a node on a cycle, if the graph has one.
fn find_cycle(flow: &Flow) -> Option<u32> {
    let mut downstream: HashMap<u32, Vec<u32>> = HashMap::new();
    for edge in &flow.edges {
        downstream.entry(edge.from.node).or_default().push(edge.to.node);
    }
    // 0 = unvisited, 1 = on the current path, 2 = done
    let mut state: HashMap<u32, u8> = HashMap::new();
    fn visit(node: u32, downstream: &HashMap<u32, Vec<u32>>, state: &mut HashMap<u32, u8>) -> Option<u32> {
        match state.get(&node) {
            Some(1) => return Some(node),
            Some(2) => return None,
            _ => {}
        }
        state.insert(node, 1);
        for next in downstream.get(&node).into_iter().flatten() {
            if let Some(found) = visit(*next, downstream, state) {
                return Some(found);
            }
        }
        state.insert(node, 2);
        None
    }
    let mut starts: Vec<u32> = downstream.keys().copied().collect();
    starts.sort_unstable();
    starts.into_iter().find_map(|node| visit(node, &downstream, &mut state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Edge, Node};

    fn messages(flow: &Flow) -> Vec<String> {
        validate(flow).into_iter().map(|error| error.to_string()).collect()
    }

    #[test]
    fn valid_flow_has_no_errors() {
        let mut flow = Flow::new();
        let input = flow.add(NodeKind::MidiIn { port: MidiPort::Index(0) });
        let lua = flow.add(NodeKind::LuaProcessor { script: "x.lua".into() });
        let output = flow.add(NodeKind::MidiOut { port: MidiPort::Name("out".into()) });
        let monitor = flow.add(NodeKind::Monitor);
        flow.connect(input, lua);
        flow.connect(lua, output);
        flow.connect(input, monitor);
        assert_eq!(validate(&flow), vec![]);
    }

    #[test]
    fn rejects_type_mismatch_and_bad_ports() {
        let mut flow = Flow::new();
        let midi = flow.add(NodeKind::MidiIn { port: MidiPort::Index(0) });
        let osc = flow.add(NodeKind::OscSend { target: "127.0.0.1:1".into() });
        flow.connect(midi, osc);
        flow.edges.push(Edge::new(midi, 3, osc, 0));
        flow.edges.push(Edge::new(osc, 0, midi, 0));
        flow.edges.push(Edge::new(midi, 0, 99, 0));
        let errors = messages(&flow);
        assert!(errors.iter().any(|e| e.contains("cannot connect MIDI output")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("MIDI In has no output 3")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("OSC Send has no output 0")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("unknown node 99")), "{errors:?}");
    }

    #[test]
    fn rejects_duplicates_self_loops_and_cycles() {
        let mut flow = Flow::new();
        let to_osc = flow.add(NodeKind::MidiToOsc { address: "/midi".into() });
        let to_midi = flow.add(NodeKind::OscToMidi { address: "/midi".into() });
        flow.connect(to_osc, to_midi);
        flow.connect(to_midi, to_osc);
        flow.connect(to_osc, to_midi);
        flow.nodes.push(Node { id: to_osc, kind: NodeKind::Monitor, pos: None });
        let errors = messages(&flow);
        assert!(errors.iter().any(|e| e.contains("loop")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("duplicate connection")), "{errors:?}");
        assert!(errors.iter().any(|e| e.contains("duplicate node id")), "{errors:?}");

        let mut flow = Flow::new();
        let lua = flow.add(NodeKind::LuaProcessor { script: "x.lua".into() });
        flow.connect(lua, lua);
        assert!(messages(&flow).iter().any(|e| e.contains("itself")));
    }

    #[test]
    fn rejects_invalid_settings() {
        let mut flow = Flow::new();
        flow.add(NodeKind::OscReceive { bind: "localhost:1".into(), mdns_name: Some(" ".into()) });
        flow.add(NodeKind::OscSend { target: "1.2.3.4".into() });
        flow.add(NodeKind::LuaProcessor { script: "".into() });
        flow.add(NodeKind::MidiToOsc { address: "midi".into() });
        flow.add(NodeKind::ManualOsc { message: "  ".into() });
        flow.add(NodeKind::ManualMidi { bytes: vec![] });
        flow.add(NodeKind::MidiOut { port: MidiPort::Name("".into()) });
        let errors = messages(&flow);
        for expected in [
            "invalid listen address", "mDNS service name is empty", "invalid target", "no Lua script",
            "must start with '/'", "OSC message is empty", "MIDI message is empty", "MIDI port name is empty",
        ] {
            assert!(errors.iter().any(|e| e.contains(expected)), "missing {expected:?} in {errors:?}");
        }
        assert_eq!(validate(&flow).len(), 8);
    }

    #[test]
    fn catalog_defaults_are_valid() {
        let mut flow = Flow::new();
        for kind in NodeKind::catalog() {
            flow.add(kind);
        }
        assert_eq!(validate(&flow), vec![]);
    }
}
