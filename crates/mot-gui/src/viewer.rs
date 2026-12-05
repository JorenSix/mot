//! How nodes look and behave on the canvas.

use crate::convert::{can_connect, next_id, GuiNode};
use egui::{Color32, RichText, Ui};
use egui_snarl::ui::{PinInfo, SnarlPin, SnarlViewer};
use egui_snarl::{InPin, NodeId, OutPin, Snarl};
use mot_flow::{MidiPort, NodeKind, PortType};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const MONITOR_LINES: usize = 100;
const FLASH: Duration = Duration::from_millis(200);

pub const MIDI_COLOR: Color32 = Color32::from_rgb(0xe0, 0x9a, 0x3c);
pub const OSC_COLOR: Color32 = Color32::from_rgb(0x4c, 0xa3, 0xdd);
const ANY_COLOR: Color32 = Color32::from_gray(170);
const ERROR_COLOR: Color32 = Color32::from_rgb(0xd9, 0x4a, 0x4a);
const WARNING_COLOR: Color32 = Color32::from_rgb(0xe0, 0xb0, 0x30);
const ACTIVE_COLOR: Color32 = Color32::from_rgb(0x3c, 0x8c, 0x50);

pub fn port_color(port: PortType) -> Color32 {
    match port {
        PortType::Midi => MIDI_COLOR,
        PortType::Osc => OSC_COLOR,
        PortType::Any => ANY_COLOR,
    }
}

/// What the runtime last reported about a node.
#[derive(Default, Debug)]
pub struct NodeStatus {
    pub activity: u64,
    pub last_activity: Option<Instant>,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub listening: Option<String>,
    pub monitor: VecDeque<String>,
}

impl NodeStatus {
    pub fn set_activity(&mut self, count: u64, now: Instant) {
        if count != self.activity {
            self.activity = count;
            self.last_activity = Some(now);
        }
    }

    pub fn is_flashing(&self, now: Instant) -> bool {
        self.last_activity.is_some_and(|at| now.duration_since(at) < FLASH)
    }

    pub fn push_monitor(&mut self, line: String) {
        if self.monitor.len() == MONITOR_LINES {
            self.monitor.pop_front();
        }
        self.monitor.push_back(line);
    }
}

/// Requests from the canvas that the app handles after drawing.
#[derive(Debug, PartialEq)]
pub enum Action {
    Trigger(u32),
    ReloadLua(u32),
    RefreshMidi,
}

/// State shared between the app and the viewer.
#[derive(Default)]
pub struct EditorState {
    pub running: bool,
    pub statuses: HashMap<u32, NodeStatus>,
    pub midi_inputs: Vec<String>,
    pub midi_outputs: Vec<String>,
    pub osc_services: Vec<(String, String)>,
    pub actions: Vec<Action>,
    /// Unsaved changes.
    pub changed: bool,
    /// When the flow was last edited while running; the app restarts the
    /// flow shortly after so edits take effect.
    pub restart_requested: Option<Instant>,
}

impl EditorState {
    /// Records an edit. A node's old error no longer applies once it is edited.
    pub fn mark_changed(&mut self, node: Option<u32>) {
        self.changed = true;
        if let Some(status) = node.and_then(|id| self.statuses.get_mut(&id)) {
            status.error = None;
            status.warning = None;
        }
        if self.running {
            self.restart_requested = Some(Instant::now());
        }
    }

    pub fn status(&mut self, node: u32) -> &mut NodeStatus {
        self.statuses.entry(node).or_default()
    }
}

pub struct FlowViewer<'a> {
    pub state: &'a mut EditorState,
}

fn pin(port: PortType) -> PinInfo {
    PinInfo::circle().with_fill(port_color(port))
}

impl SnarlViewer<GuiNode> for FlowViewer<'_> {
    fn title(&mut self, node: &GuiNode) -> String {
        format!("{} #{}", node.kind.title(), node.id)
    }

    fn header_frame(
        &mut self,
        frame: egui::Frame,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        snarl: &Snarl<GuiNode>,
    ) -> egui::Frame {
        let id = snarl[node].id;
        match self.state.statuses.get(&id) {
            Some(status) if status.error.is_some() => frame.fill(ERROR_COLOR.gamma_multiply(0.6)),
            Some(status) if status.is_flashing(Instant::now()) => frame.fill(ACTIVE_COLOR),
            _ => frame,
        }
    }

    fn inputs(&mut self, node: &GuiNode) -> usize {
        node.kind.inputs().len()
    }

    fn outputs(&mut self, node: &GuiNode) -> usize {
        node.kind.outputs().len()
    }

    fn show_input(&mut self, pin_ref: &InPin, ui: &mut Ui, snarl: &mut Snarl<GuiNode>) -> impl SnarlPin + 'static {
        let port = snarl[pin_ref.id.node].kind.inputs()[pin_ref.id.input];
        ui.label(RichText::new(port.label()).small());
        pin(port)
    }

    fn show_output(&mut self, pin_ref: &OutPin, ui: &mut Ui, snarl: &mut Snarl<GuiNode>) -> impl SnarlPin + 'static {
        let port = snarl[pin_ref.id.node].kind.outputs()[pin_ref.id.output];
        ui.label(RichText::new(port.label()).small());
        pin(port)
    }

    fn has_body(&mut self, _node: &GuiNode) -> bool {
        true
    }

    fn show_body(
        &mut self,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<GuiNode>,
    ) {
        let gui_node = &mut snarl[node];
        let id = gui_node.id;
        ui.vertical(|ui| {
            ui.set_max_width(260.0);
            if node_settings(ui, id, &mut gui_node.kind, self.state) {
                self.state.mark_changed(Some(id));
            }
            node_controls(ui, id, &gui_node.kind, self.state);
            node_status(ui, id, &gui_node.kind, self.state);
        });
    }

    fn has_graph_menu(&mut self, _pos: egui::Pos2, _snarl: &mut Snarl<GuiNode>) -> bool {
        true
    }

    fn show_graph_menu(&mut self, pos: egui::Pos2, ui: &mut Ui, snarl: &mut Snarl<GuiNode>) {
        ui.label(RichText::new("Add node").strong());
        for kind in NodeKind::catalog() {
            if ui.button(kind.title()).clicked() {
                let id = next_id(snarl);
                snarl.insert_node(pos, GuiNode { id, kind });
                self.state.mark_changed(None);
                ui.close();
            }
        }
    }

    fn has_node_menu(&mut self, _node: &GuiNode) -> bool {
        true
    }

    fn show_node_menu(
        &mut self,
        node: NodeId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<GuiNode>,
    ) {
        if ui.button("Duplicate").clicked() {
            let kind = snarl[node].kind.clone();
            let pos = snarl.get_node_info(node).map_or(egui::Pos2::ZERO, |info| info.pos) + egui::vec2(30.0, 30.0);
            let id = next_id(snarl);
            snarl.insert_node(pos, GuiNode { id, kind });
            self.state.mark_changed(None);
            ui.close();
        }
        if ui.button("Remove").clicked() {
            let removed = snarl.remove_node(node);
            self.state.statuses.remove(&removed.id);
            self.state.mark_changed(None);
            ui.close();
        }
    }

    fn connect(&mut self, from: &OutPin, to: &InPin, snarl: &mut Snarl<GuiNode>) {
        let ok = can_connect(&snarl[from.id.node].kind, from.id.output, &snarl[to.id.node].kind, to.id.input);
        if ok && from.id.node != to.id.node && snarl.connect(from.id, to.id) {
            self.state.mark_changed(None);
        }
    }

    fn disconnect(&mut self, from: &OutPin, to: &InPin, snarl: &mut Snarl<GuiNode>) {
        if snarl.disconnect(from.id, to.id) {
            self.state.mark_changed(None);
        }
    }

    fn drop_outputs(&mut self, pin: &OutPin, snarl: &mut Snarl<GuiNode>) {
        if snarl.drop_outputs(pin.id) > 0 {
            self.state.mark_changed(None);
        }
    }

    fn drop_inputs(&mut self, pin: &InPin, snarl: &mut Snarl<GuiNode>) {
        if snarl.drop_inputs(pin.id) > 0 {
            self.state.mark_changed(None);
        }
    }
}

/// Settings widgets. Returns true when a setting changed.
fn node_settings(ui: &mut Ui, id: u32, kind: &mut NodeKind, state: &mut EditorState) -> bool {
    let mut changed = false;
    match kind {
        NodeKind::MidiIn { port } => {
            changed |= midi_port_picker(ui, id, port, &state.midi_inputs, &mut state.actions, PortDirection::Input)
        }
        NodeKind::MidiOut { port } => {
            changed |= midi_port_picker(ui, id, port, &state.midi_outputs, &mut state.actions, PortDirection::Output)
        }
        NodeKind::OscReceive { bind, mdns_name } => {
            changed |= host_port_editor(ui, "Listen on", bind, 0);
            let mut advertise = mdns_name.is_some();
            if ui.checkbox(&mut advertise, "Advertise via mDNS").changed() {
                *mdns_name = advertise.then(|| "mot-flow".to_string());
                changed = true;
            }
            if let Some(name) = mdns_name {
                changed |= labeled_text(ui, "Service", name);
            }
        }
        NodeKind::OscSend { target } => {
            changed |= host_port_editor(ui, "Target", target, 1);
            let services = &state.osc_services;
            egui::ComboBox::from_id_salt(("mdns", id))
                .selected_text("mDNS services")
                .show_ui(ui, |ui| {
                    if services.is_empty() {
                        ui.label("No OSC services found yet");
                    }
                    for (name, address) in services {
                        if ui.selectable_label(target == address, format!("{name} ({address})")).clicked() {
                            *target = address.clone();
                            changed = true;
                        }
                    }
                });
        }
        NodeKind::LuaProcessor { script } => {
            ui.horizontal(|ui| {
                ui.label("Script");
                changed |= ui.add(egui::TextEdit::singleline(script).desired_width(150.0)).changed();
                if ui.button("…").on_hover_text("Choose a Lua script").clicked() {
                    let mut dialog = rfd::FileDialog::new().add_filter("Lua script", &["lua"]);
                    if let Some(dir) = PathBuf::from(&*script).parent().filter(|d| d.is_dir()) {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(path) = dialog.pick_file() {
                        *script = path.to_string_lossy().into_owned();
                        changed = true;
                    }
                }
            });
        }
        NodeKind::MidiToOsc { address } | NodeKind::OscToMidi { address } => {
            changed |= labeled_text(ui, "OSC address", address);
        }
        NodeKind::Monitor => {}
        NodeKind::ManualOsc { message } => {
            changed |= labeled_text(ui, "Message", message);
        }
        NodeKind::ManualMidi { bytes } => {
            let mut text = format_bytes(bytes);
            ui.horizontal(|ui| {
                ui.label("Bytes");
                if ui.add(egui::TextEdit::singleline(&mut text).desired_width(150.0)).changed() {
                    if let Some(parsed) = parse_bytes(&text) {
                        *bytes = parsed;
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                for (label, preset) in [("Note on", [0x90, 60, 100]), ("Note off", [0x80, 60, 0]), ("CC", [0xb0, 1, 64])] {
                    if ui.small_button(label).clicked() {
                        *bytes = preset.to_vec();
                        changed = true;
                    }
                }
            });
        }
    }
    changed
}

/// Splits `host:port`; a missing or invalid port reads as `None`.
pub fn split_host_port(value: &str) -> (String, Option<u16>) {
    match value.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.parse().ok()),
        None => (value.to_string(), None),
    }
}

pub fn join_host_port(host: &str, port: u16) -> String {
    format!("{}:{port}", host.trim())
}

/// A host text field and a UDP port number field. `min_port` is 0 for
/// listeners (0 lets the system choose a free port) and 1 for targets.
fn host_port_editor(ui: &mut Ui, label: &str, value: &mut String, min_port: u16) -> bool {
    let (mut host, port) = split_host_port(value);
    let mut port = port.unwrap_or(1234);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        changed |= ui.add(egui::TextEdit::singleline(&mut host).desired_width(110.0).hint_text("IPv4 host")).changed();
        ui.label("UDP port");
        changed |= ui
            .add(egui::DragValue::new(&mut port).range(min_port..=u16::MAX).speed(1.0))
            .on_hover_text(if min_port == 0 { "0 lets the system choose a free port" } else { "Destination UDP port" })
            .changed();
    });
    if changed {
        *value = join_host_port(&host, port);
    }
    changed
}

fn labeled_text(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(150.0)).changed()
    })
    .inner
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PortDirection {
    Input,
    Output,
}

/// A one-line explanation of what the port setting will do when the flow starts.
pub fn port_hint(port: &MidiPort, names: &[String], direction: PortDirection) -> (bool, String) {
    let kind = if direction == PortDirection::Input { "input" } else { "output" };
    match port {
        MidiPort::Name(name) if name.trim().is_empty() => (false, "Type (part of) a port name".into()),
        MidiPort::Name(name) => match mot_core::midi_io::find_port_by_name(names, name) {
            Some(index) => (true, format!("Connects to {:?}", names[index])),
            None => (
                false,
                format!("No MIDI {kind} named {name:?}. Choose \"Virtual port\" to create a port with this name."),
            ),
        },
        MidiPort::Index(index) => match names.get(*index) {
            Some(name) => (true, format!("Connects to {name:?}")),
            None => (false, format!("No MIDI {kind} with index {index}")),
        },
        MidiPort::Virtual(_) if direction == PortDirection::Input => {
            (true, "Creates a new port; other apps send to it".into())
        }
        MidiPort::Virtual(_) => (true, "Creates a new port; other apps receive from it".into()),
    }
}

fn midi_port_picker(
    ui: &mut Ui,
    id: u32,
    port: &mut MidiPort,
    names: &[String],
    actions: &mut Vec<Action>,
    direction: PortDirection,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt(("midi", id))
            .selected_text(port.describe())
            .width(180.0)
            .show_ui(ui, |ui| {
                for (index, name) in names.iter().enumerate() {
                    let selected = matches!(port, MidiPort::Name(current) if current == name);
                    if ui.selectable_label(selected, format!("{index}: {name}")).clicked() {
                        *port = MidiPort::Name(name.clone());
                        changed = true;
                    }
                }
                if names.is_empty() {
                    ui.label("No MIDI ports found");
                }
                ui.separator();
                if cfg!(target_family = "unix") && ui.selectable_label(matches!(port, MidiPort::Virtual(_)), "Virtual port").clicked() {
                    *port = MidiPort::Virtual(format!("mot virtual {id}"));
                    changed = true;
                }
                if ui.selectable_label(false, "Custom name…").on_hover_text("Type (part of) a port name; matched when the flow starts").clicked() {
                    *port = MidiPort::Name(String::new());
                    changed = true;
                }
                if ui.selectable_label(matches!(port, MidiPort::Index(_)), "By index").clicked() {
                    *port = MidiPort::Index(0);
                    changed = true;
                }
            });
        if ui.button("⟳").on_hover_text("Refresh MIDI ports").clicked() {
            actions.push(Action::RefreshMidi);
        }
    });
    match port {
        MidiPort::Index(index) => {
            changed |= ui.horizontal(|ui| {
                ui.label("Index");
                ui.add(egui::DragValue::new(index).range(0..=255)).changed()
            }).inner;
        }
        MidiPort::Name(name) => changed |= labeled_text(ui, "Port name", name),
        MidiPort::Virtual(name) => changed |= labeled_text(ui, "Virtual name", name),
    }
    let (ok, hint) = port_hint(port, names, direction);
    let text = RichText::new(hint).small();
    ui.label(if ok { text.weak() } else { text.color(WARNING_COLOR) });
    changed
}

/// Buttons that work while the flow runs.
fn node_controls(ui: &mut Ui, id: u32, kind: &NodeKind, state: &mut EditorState) {
    match kind {
        NodeKind::ManualOsc { .. } | NodeKind::ManualMidi { .. } => {
            let button = ui.add_enabled(state.running, egui::Button::new("Send"));
            if button.on_disabled_hover_text("Run the flow to send").clicked() {
                state.actions.push(Action::Trigger(id));
            }
        }
        NodeKind::LuaProcessor { .. }
            if ui.button("Reload script").on_hover_text("Check the script, and restart the flow if it runs").clicked() =>
        {
            state.actions.push(Action::ReloadLua(id));
        }
        _ => {}
    }
}

fn node_status(ui: &mut Ui, id: u32, kind: &NodeKind, state: &mut EditorState) {
    let status = state.status(id);
    if let Some(address) = &status.listening {
        ui.label(RichText::new(format!("Listening on {address}")).small());
    }
    if state_running_or_counted(status) {
        ui.label(RichText::new(format!("{} messages", status.activity)).small().weak());
    }
    if let Some(error) = &status.error {
        ui.label(RichText::new(format!("⚠ {error}")).color(ERROR_COLOR));
    }
    if let Some(warning) = &status.warning {
        ui.label(RichText::new(warning).color(WARNING_COLOR).small());
    }
    if matches!(kind, NodeKind::Monitor) {
        egui::ScrollArea::vertical()
            .id_salt(("monitor", id))
            .max_height(140.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.set_min_width(240.0);
                if status.monitor.is_empty() {
                    ui.label(RichText::new("No messages yet").weak());
                }
                for line in &status.monitor {
                    ui.label(RichText::new(line).monospace().small());
                }
            });
    }
}

fn state_running_or_counted(status: &NodeStatus) -> bool {
    status.activity > 0 || status.last_activity.is_some()
}

pub fn format_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(" ")
}

/// Parses decimal or 0x-prefixed hexadecimal bytes separated by spaces or commas.
pub fn parse_bytes(text: &str) -> Option<Vec<u8>> {
    let bytes: Option<Vec<u8>> = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|token| !token.is_empty())
        .map(|token| match token.strip_prefix("0x").or_else(|| token.strip_prefix("0X")) {
            Some(hex) => u8::from_str_radix(hex, 16).ok(),
            None => token.parse().ok(),
        })
        .collect();
    bytes.filter(|bytes| !bytes.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_bytes() {
        assert_eq!(parse_bytes("144 60 100"), Some(vec![144, 60, 100]));
        assert_eq!(parse_bytes("0x90, 0x3C,0x64"), Some(vec![0x90, 0x3c, 0x64]));
        assert_eq!(parse_bytes("256"), None);
        assert_eq!(parse_bytes("note"), None);
        assert_eq!(parse_bytes(""), None);
        assert_eq!(format_bytes(&[144, 60, 100]), "144 60 100");
    }

    #[test]
    fn status_tracks_activity_and_monitor_lines() {
        let mut status = NodeStatus::default();
        let now = Instant::now();
        assert!(!status.is_flashing(now));
        status.set_activity(3, now);
        assert!(status.is_flashing(now));
        assert!(!status.is_flashing(now + Duration::from_secs(1)));
        status.set_activity(3, now + Duration::from_secs(1));
        assert_eq!(status.last_activity, Some(now));
        for i in 0..(MONITOR_LINES + 5) {
            status.push_monitor(i.to_string());
        }
        assert_eq!(status.monitor.len(), MONITOR_LINES);
        assert_eq!(status.monitor.front().map(String::as_str), Some("5"));
    }

    /// Renders every node type headlessly, idle and running, with statuses.
    #[test]
    fn renders_all_node_types_without_panicking() {
        use crate::convert::from_flow;
        use egui_snarl::ui::SnarlWidget;
        let mut flow = mot_flow::Flow::new();
        for kind in NodeKind::catalog() {
            flow.add(kind);
        }
        let mut snarl = from_flow(&flow);
        let mut state = EditorState {
            midi_inputs: vec!["Keys".into()],
            midi_outputs: vec!["Synth".into()],
            osc_services: vec![("studio".into(), "10.0.0.2:9000".into())],
            ..EditorState::default()
        };
        state.status(1).error = Some("MIDI input port 0 is not available".into());
        state.status(3).listening = Some("0.0.0.0:1234".into());
        state.status(8).push_monitor("MIDI [144, 60, 100]".into());
        state.status(5).warning = Some("Lua processing error".into());
        state.status(2).set_activity(4, Instant::now());
        let ctx = egui::Context::default();
        for running in [false, true, false] {
            state.running = running;
            for _ in 0..2 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    SnarlWidget::new().id_salt("test").show(&mut snarl, &mut FlowViewer { state: &mut state }, ui);
                });
                output.textures_delta.clear();
            }
        }
        assert!(state.actions.is_empty());
        assert_eq!(snarl.nodes().count(), NodeKind::catalog().len());
    }

    #[test]
    fn splits_and_joins_host_and_port() {
        assert_eq!(split_host_port("0.0.0.0:1234"), ("0.0.0.0".into(), Some(1234)));
        assert_eq!(split_host_port("10.0.0.2:x"), ("10.0.0.2".into(), None));
        assert_eq!(split_host_port("10.0.0.2"), ("10.0.0.2".into(), None));
        assert_eq!(split_host_port("1.2.3.4:70000"), ("1.2.3.4".into(), None));
        assert_eq!(join_host_port(" 127.0.0.1 ", 9000), "127.0.0.1:9000");
        // A joined value is what the flow validation accepts.
        assert!(mot_core::bridge::is_host_with_port(&join_host_port("127.0.0.1", 0)).is_ok());
    }

    #[test]
    fn port_hints_explain_names_and_virtual_ports() {
        let names = vec!["FastTrack Pro MIDI".to_string(), "IAC Bus 1".to_string()];
        let hint = |port: MidiPort, direction| port_hint(&port, &names, direction);
        assert_eq!(hint(MidiPort::Name("iac".into()), PortDirection::Input), (true, "Connects to \"IAC Bus 1\"".into()));
        let (ok, text) = hint(MidiPort::Name("newin".into()), PortDirection::Input);
        assert!(!ok && text.contains("No MIDI input named \"newin\"") && text.contains("Virtual port"), "{text}");
        assert!(!hint(MidiPort::Name(" ".into()), PortDirection::Output).0);
        assert!(hint(MidiPort::Index(1), PortDirection::Output).0);
        assert!(!hint(MidiPort::Index(5), PortDirection::Output).0);
        assert!(hint(MidiPort::Virtual("newin".into()), PortDirection::Input).1.contains("send to it"));
    }

    #[test]
    fn edits_clear_errors_and_request_a_restart_while_running() {
        let mut state = EditorState::default();
        state.status(1).error = Some("MIDI input port \"newin\" is not available".into());
        state.mark_changed(Some(1));
        assert!(state.changed && state.statuses[&1].error.is_none());
        assert!(state.restart_requested.is_none(), "no restart when stopped");
        state.running = true;
        state.mark_changed(None);
        assert!(state.restart_requested.is_some());
    }

    #[test]
    fn port_colors_differ_by_type() {
        assert_ne!(port_color(PortType::Midi), port_color(PortType::Osc));
    }
}
