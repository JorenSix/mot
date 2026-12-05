//! The flow model: nodes with typed ports, connected by edges. Flows are
//! saved as JSON and shared by `mot run` and `mot-gui`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Current flow file format version.
pub const FLOW_VERSION: u32 = 1;

fn default_version() -> u32 {
    FLOW_VERSION
}

/// A graph of nodes connected by edges.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Flow {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
}

/// One building block on the canvas.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Node {
    pub id: u32,
    pub kind: NodeKind,
    /// Canvas position saved by the GUI; ignored by the runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<[f32; 2]>,
}

/// A port of a node: the node id and the index of its input or output.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Endpoint {
    pub node: u32,
    pub port: usize,
}

/// A connection from an output port to an input port.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Edge {
    pub from: Endpoint,
    pub to: Endpoint,
}

impl Edge {
    pub fn new(from_node: u32, from_port: usize, to_node: u32, to_port: usize) -> Edge {
        Edge {
            from: Endpoint { node: from_node, port: from_port },
            to: Endpoint { node: to_node, port: to_port },
        }
    }
}

/// How a MIDI node selects its port.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MidiPort {
    /// Port index as listed by `mot midi_echo -l`.
    Index(usize),
    /// Exact port name, or else a case-insensitive part of it.
    Name(String),
    /// A new virtual port with this name (macOS and Linux only).
    Virtual(String),
}

impl Default for MidiPort {
    fn default() -> Self {
        MidiPort::Index(0)
    }
}

impl MidiPort {
    pub fn selector(&self) -> mot_core::midi_io::PortSelector {
        use mot_core::midi_io::PortSelector;
        match self {
            MidiPort::Index(index) => PortSelector::Index(*index),
            MidiPort::Name(name) => PortSelector::Name(name.clone()),
            MidiPort::Virtual(name) => PortSelector::Virtual(name.clone()),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            MidiPort::Index(index) => format!("port {index}"),
            MidiPort::Name(name) => format!("{name:?}"),
            MidiPort::Virtual(name) => format!("virtual {name:?}"),
        }
    }
}

/// The type of messages a port carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PortType {
    Midi,
    Osc,
    /// Accepts MIDI and OSC (inputs only).
    Any,
}

impl PortType {
    /// Whether an output of type `self` may connect to an input of type `input`.
    pub fn connects_to(self, input: PortType) -> bool {
        input == PortType::Any || self == input
    }

    pub fn label(self) -> &'static str {
        match self {
            PortType::Midi => "MIDI",
            PortType::Osc => "OSC",
            PortType::Any => "any",
        }
    }
}

/// The node types and their configuration.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type")]
pub enum NodeKind {
    /// Receives MIDI from a port.
    MidiIn { port: MidiPort },
    /// Sends MIDI to a port.
    MidiOut { port: MidiPort },
    /// Listens for OSC on a UDP `host:port`, optionally advertised via mDNS.
    OscReceive {
        bind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mdns_name: Option<String>,
    },
    /// Sends OSC to a UDP `host:port`.
    OscSend { target: String },
    /// Processes MIDI through a Lua script with a `process_midi` function.
    LuaProcessor { script: String },
    /// Wraps MIDI bytes in an OSC message with integer arguments.
    MidiToOsc { address: String },
    /// Unwraps OSC integer arguments sent to `address` into MIDI bytes.
    OscToMidi { address: String },
    /// Shows every message it receives.
    Monitor,
    /// Sends an OSC message when triggered. `message` is one `osc_send` line:
    /// the address followed by the arguments.
    ManualOsc { message: String },
    /// Sends MIDI bytes when triggered.
    ManualMidi { bytes: Vec<u8> },
}

impl NodeKind {
    /// One instance of every node type with default settings, for menus.
    pub fn catalog() -> Vec<NodeKind> {
        vec![
            NodeKind::MidiIn { port: MidiPort::default() },
            NodeKind::MidiOut { port: MidiPort::default() },
            NodeKind::OscReceive { bind: "0.0.0.0:1234".into(), mdns_name: Some("mot-flow".into()) },
            NodeKind::OscSend { target: "127.0.0.1:1234".into() },
            NodeKind::LuaProcessor { script: "scripts/passthrough.lua".into() },
            NodeKind::MidiToOsc { address: "/midi".into() },
            NodeKind::OscToMidi { address: "/midi".into() },
            NodeKind::Monitor,
            NodeKind::ManualOsc { message: "/test 1 2.5 hello".into() },
            NodeKind::ManualMidi { bytes: vec![0x90, 60, 100] },
        ]
    }

    /// Human-readable type name.
    pub fn title(&self) -> &'static str {
        match self {
            NodeKind::MidiIn { .. } => "MIDI In",
            NodeKind::MidiOut { .. } => "MIDI Out",
            NodeKind::OscReceive { .. } => "OSC Receive",
            NodeKind::OscSend { .. } => "OSC Send",
            NodeKind::LuaProcessor { .. } => "Lua Processor",
            NodeKind::MidiToOsc { .. } => "MIDI → OSC",
            NodeKind::OscToMidi { .. } => "OSC → MIDI",
            NodeKind::Monitor => "Monitor",
            NodeKind::ManualOsc { .. } => "Manual OSC",
            NodeKind::ManualMidi { .. } => "Manual MIDI",
        }
    }

    pub fn inputs(&self) -> &'static [PortType] {
        match self {
            NodeKind::MidiIn { .. }
            | NodeKind::OscReceive { .. }
            | NodeKind::ManualOsc { .. }
            | NodeKind::ManualMidi { .. } => &[],
            NodeKind::MidiOut { .. } | NodeKind::LuaProcessor { .. } | NodeKind::MidiToOsc { .. } => {
                &[PortType::Midi]
            }
            NodeKind::OscSend { .. } | NodeKind::OscToMidi { .. } => &[PortType::Osc],
            NodeKind::Monitor => &[PortType::Any],
        }
    }

    pub fn outputs(&self) -> &'static [PortType] {
        match self {
            NodeKind::MidiIn { .. }
            | NodeKind::LuaProcessor { .. }
            | NodeKind::OscToMidi { .. }
            | NodeKind::ManualMidi { .. } => &[PortType::Midi],
            NodeKind::OscReceive { .. } | NodeKind::MidiToOsc { .. } | NodeKind::ManualOsc { .. } => {
                &[PortType::Osc]
            }
            NodeKind::MidiOut { .. } | NodeKind::OscSend { .. } | NodeKind::Monitor => &[],
        }
    }

    /// Whether the node sends a message when triggered.
    pub fn is_manual(&self) -> bool {
        matches!(self, NodeKind::ManualOsc { .. } | NodeKind::ManualMidi { .. })
    }
}

impl Flow {
    pub fn new() -> Flow {
        Flow { version: FLOW_VERSION, nodes: Vec::new(), edges: Vec::new() }
    }

    /// Adds a node with the next free id and returns that id.
    pub fn add(&mut self, kind: NodeKind) -> u32 {
        let id = self.nodes.iter().map(|node| node.id.saturating_add(1)).max().unwrap_or(1);
        self.nodes.push(Node { id, kind, pos: None });
        id
    }

    /// Connects output 0 of `from` to input 0 of `to`.
    pub fn connect(&mut self, from: u32, to: u32) {
        self.edges.push(Edge::new(from, 0, to, 0));
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn from_json(text: &str) -> Result<Flow, String> {
        let flow: Flow = serde_json::from_str(text).map_err(|error| format!("Invalid flow file: {error}"))?;
        if flow.version > FLOW_VERSION {
            return Err(format!(
                "Flow file version {} is newer than supported version {FLOW_VERSION}",
                flow.version
            ));
        }
        Ok(flow)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a flow always serializes")
    }

    /// Reads a flow file. Paths are kept as written; see [`Flow::resolved`].
    pub fn load(path: &Path) -> Result<Flow, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("Could not read flow file {}: {error}", path.display()))?;
        Flow::from_json(&text)
    }

    /// A copy ready to run, with relative Lua script paths resolved by
    /// [`resolve_script`]. Both `mot run` and `mot-gui` run flows this way.
    pub fn resolved(&self, flow_file: Option<&Path>) -> Flow {
        let mut flow = self.clone();
        for node in &mut flow.nodes {
            if let NodeKind::LuaProcessor { script } = &mut node.kind {
                *script = resolve_script(script, flow_file).to_string_lossy().into_owned();
            }
        }
        flow
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.to_json() + "\n")
            .map_err(|error| format!("Could not write flow file {}: {error}", path.display()))
    }
}

/// Finds a Lua script given by a relative path: relative to the working
/// directory, then to the flow file's folder, then to the folder of the
/// running executable (where release archives keep `scripts/`). Returns the
/// path unchanged when it is absolute or found nowhere.
pub fn resolve_script(script: &str, flow_file: Option<&Path>) -> PathBuf {
    let path = PathBuf::from(script);
    if path.is_absolute() || path.exists() {
        return path;
    }
    let flow_dir = flow_file.and_then(Path::parent).map(Path::to_path_buf);
    let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    [flow_dir, exe_dir]
        .into_iter()
        .flatten()
        .map(|dir| dir.join(&path))
        .find(|candidate| candidate.exists())
        .unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_node_kind_round_trips_through_json() {
        let mut flow = Flow::new();
        for kind in NodeKind::catalog() {
            flow.add(kind);
        }
        flow.nodes[0].pos = Some([10.0, -20.5]);
        flow.nodes[1].kind = NodeKind::MidiOut { port: MidiPort::Name("IAC".into()) };
        flow.nodes[2].kind = NodeKind::OscReceive { bind: "127.0.0.1:0".into(), mdns_name: None };
        flow.nodes[3].kind = NodeKind::OscSend { target: "10.0.0.1:9000".into() };
        flow.edges.push(Edge::new(1, 0, 2, 0));
        let text = flow.to_json();
        assert_eq!(Flow::from_json(&text).unwrap(), flow);
    }

    #[test]
    fn json_layout_is_stable() {
        let text = r#"{
          "version": 1,
          "nodes": [
            {"id": 1, "kind": {"type": "MidiIn", "port": {"virtual": "mot in"}}, "pos": [0, 0]},
            {"id": 2, "kind": {"type": "Monitor"}},
            {"id": 3, "kind": {"type": "ManualMidi", "bytes": [144, 60, 100]}}
          ],
          "edges": [{"from": {"node": 1, "port": 0}, "to": {"node": 2, "port": 0}}]
        }"#;
        let flow = Flow::from_json(text).unwrap();
        assert_eq!(flow.nodes[0].kind, NodeKind::MidiIn { port: MidiPort::Virtual("mot in".into()) });
        assert_eq!(flow.nodes[1].kind, NodeKind::Monitor);
        assert_eq!(flow.nodes[2].kind, NodeKind::ManualMidi { bytes: vec![144, 60, 100] });
        assert_eq!(flow.edges, vec![Edge::new(1, 0, 2, 0)]);
    }

    #[test]
    fn rejects_bad_json_and_newer_versions() {
        assert!(Flow::from_json("{").unwrap_err().contains("Invalid flow file"));
        assert!(Flow::from_json(r#"{"nodes":[{"id":1,"kind":{"type":"Nope"}}]}"#).is_err());
        assert!(Flow::from_json(r#"{"version": 99}"#).unwrap_err().contains("newer"));
        assert_eq!(Flow::from_json("{}").unwrap(), Flow::new());
    }

    #[test]
    fn port_types_connect_by_type() {
        assert!(PortType::Midi.connects_to(PortType::Midi));
        assert!(PortType::Osc.connects_to(PortType::Any));
        assert!(!PortType::Midi.connects_to(PortType::Osc));
        assert!(!PortType::Osc.connects_to(PortType::Midi));
    }

    #[test]
    fn node_kinds_declare_ports() {
        for kind in NodeKind::catalog() {
            assert!(kind.inputs().len() <= 1 && kind.outputs().len() <= 1, "{kind:?}");
            assert!(!kind.inputs().is_empty() || !kind.outputs().is_empty(), "{kind:?}");
            assert_eq!(kind.is_manual(), kind.title().starts_with("Manual"));
        }
    }

    #[test]
    fn add_assigns_increasing_ids() {
        let mut flow = Flow::new();
        assert_eq!(flow.add(NodeKind::Monitor), 1);
        assert_eq!(flow.add(NodeKind::Monitor), 2);
        flow.nodes.remove(0);
        assert_eq!(flow.add(NodeKind::Monitor), 3);
    }

    #[test]
    fn scripts_resolve_relative_to_the_flow_file_but_load_keeps_them() {
        let dir = std::env::temp_dir().join(format!("mot-flow-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lua")).unwrap();
        std::fs::write(dir.join("lua/x.lua"), "function process_midi(m) return m end").unwrap();
        let mut flow = Flow::new();
        flow.add(NodeKind::LuaProcessor { script: "lua/x.lua".into() });
        let path = dir.join("flow.json");
        flow.save(&path).unwrap();
        let loaded = Flow::load(&path).unwrap();
        assert_eq!(loaded, flow, "paths are kept as written");
        let runnable = loaded.resolved(Some(&path));
        let NodeKind::LuaProcessor { script } = &runnable.nodes[0].kind else { unreachable!() };
        assert_eq!(PathBuf::from(script), dir.join("lua/x.lua"));
        assert_eq!(resolve_script("not/there.lua", Some(&path)), PathBuf::from("not/there.lua"));
        assert_eq!(loaded.resolved(None), loaded);
        assert!(Flow::load(&dir.join("missing.json")).unwrap_err().contains("Could not read"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
