//! Conversion between the editor graph (`Snarl`) and the saved flow model.

use egui_snarl::{InPinId, NodeId, OutPinId, Snarl};
use mot_flow::model::FLOW_VERSION;
use mot_flow::{Edge, Flow, Node, NodeKind};
use std::collections::HashMap;

/// A node in the editor: the flow node id stays stable across edits so that
/// runtime events can be matched to nodes on the canvas.
#[derive(Clone, Debug, PartialEq)]
pub struct GuiNode {
    pub id: u32,
    pub kind: NodeKind,
}

/// Whether output `output` of `from` may be wired to input `input` of `to`.
pub fn can_connect(from: &NodeKind, output: usize, to: &NodeKind, input: usize) -> bool {
    match (from.outputs().get(output), to.inputs().get(input)) {
        (Some(out_type), Some(in_type)) => out_type.connects_to(*in_type),
        _ => false,
    }
}

/// The next unused flow node id.
pub fn next_id(snarl: &Snarl<GuiNode>) -> u32 {
    snarl.nodes().map(|node| node.id.saturating_add(1)).max().unwrap_or(1)
}

/// Builds the flow to save or run. Nodes and edges are sorted by id so saved
/// files stay stable.
pub fn to_flow(snarl: &Snarl<GuiNode>) -> Flow {
    let mut nodes: Vec<Node> = snarl
        .nodes_pos_ids()
        .map(|(_, pos, node)| Node { id: node.id, kind: node.kind.clone(), pos: Some([pos.x, pos.y]) })
        .collect();
    nodes.sort_by_key(|node| node.id);
    let mut edges: Vec<Edge> = snarl
        .wires()
        .map(|(out, input)| Edge::new(snarl[out.node].id, out.output, snarl[input.node].id, input.input))
        .collect();
    edges.sort();
    Flow { version: FLOW_VERSION, nodes, edges }
}

/// Builds the editor graph for a flow. Nodes without a saved position are laid
/// out on a grid. Edges to unknown nodes, missing pins or pins of another
/// type are skipped.
pub fn from_flow(flow: &Flow) -> Snarl<GuiNode> {
    let mut snarl = Snarl::new();
    let mut ids: HashMap<u32, NodeId> = HashMap::new();
    for (index, node) in flow.nodes.iter().enumerate() {
        let pos = node.pos.map_or_else(
            || egui::pos2(40.0 + (index % 3) as f32 * 380.0, 40.0 + (index / 3) as f32 * 240.0),
            |[x, y]| egui::pos2(x, y),
        );
        let id = snarl.insert_node(pos, GuiNode { id: node.id, kind: node.kind.clone() });
        ids.insert(node.id, id);
    }
    for edge in &flow.edges {
        let (Some(&from), Some(&to)) = (ids.get(&edge.from.node), ids.get(&edge.to.node)) else { continue };
        // Wires to pins that do not exist would be invisible and impossible to remove.
        if can_connect(&snarl[from].kind, edge.from.port, &snarl[to].kind, edge.to.port) {
            snarl.connect(OutPinId { node: from, output: edge.from.port }, InPinId { node: to, input: edge.to.port });
        }
    }
    snarl
}

#[cfg(test)]
mod tests {
    use super::*;
    use mot_flow::MidiPort;

    fn acceptance() -> Flow {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mot-flow/tests/fixtures/acceptance.json");
        Flow::from_json(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn flows_round_trip_through_the_editor() {
        let flow = acceptance();
        let snarl = from_flow(&flow);
        assert_eq!(to_flow(&snarl), flow);
    }

    #[test]
    fn editor_flows_are_valid_and_reload_identically() {
        let mut snarl = Snarl::new();
        let a = snarl.insert_node(egui::pos2(1.0, 2.0), GuiNode { id: 1, kind: NodeKind::ManualMidi { bytes: vec![1] } });
        let b = snarl.insert_node(egui::pos2(3.0, 4.0), GuiNode { id: 2, kind: NodeKind::MidiToOsc { address: "/m".into() } });
        let c = snarl.insert_node(egui::pos2(5.0, 6.0), GuiNode { id: 3, kind: NodeKind::Monitor });
        snarl.connect(OutPinId { node: a, output: 0 }, InPinId { node: b, input: 0 });
        snarl.connect(OutPinId { node: b, output: 0 }, InPinId { node: c, input: 0 });
        let flow = to_flow(&snarl);
        assert_eq!(mot_flow::validate(&flow), vec![]);
        assert_eq!(flow.nodes[1].pos, Some([3.0, 4.0]));
        assert_eq!(flow.edges, vec![Edge::new(1, 0, 2, 0), Edge::new(2, 0, 3, 0)]);
        // The saved JSON is what `mot run` reads.
        let reloaded = Flow::from_json(&flow.to_json()).unwrap();
        assert_eq!(to_flow(&from_flow(&reloaded)), flow);
        assert_eq!(next_id(&snarl), 4);
    }

    #[test]
    fn missing_positions_and_dangling_edges_are_handled() {
        let mut flow = Flow::new();
        let a = flow.add(NodeKind::Monitor);
        flow.add(NodeKind::Monitor);
        flow.edges.push(Edge::new(a, 0, 42, 0));
        flow.edges.push(Edge::new(a, 3, 2, 0));
        let snarl = from_flow(&flow);
        let back = to_flow(&snarl);
        assert_eq!(back.nodes.len(), 2);
        assert!(back.edges.is_empty());
        assert_ne!(back.nodes[0].pos, back.nodes[1].pos);
    }

    #[test]
    fn connections_follow_port_types() {
        let midi_in = NodeKind::MidiIn { port: MidiPort::Index(0) };
        let midi_out = NodeKind::MidiOut { port: MidiPort::Index(0) };
        let osc_send = NodeKind::OscSend { target: "127.0.0.1:1".into() };
        assert!(can_connect(&midi_in, 0, &midi_out, 0));
        assert!(can_connect(&midi_in, 0, &NodeKind::Monitor, 0));
        assert!(!can_connect(&midi_in, 0, &osc_send, 0));
        assert!(!can_connect(&midi_in, 1, &midi_out, 0));
        assert!(!can_connect(&midi_out, 0, &midi_in, 0));
    }

    #[test]
    fn empty_editor_starts_ids_at_one() {
        assert_eq!(next_id(&Snarl::new()), 1);
    }
}
