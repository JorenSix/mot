//! The mot-gui window: toolbar, canvas and event log.

use crate::convert::{from_flow, to_flow, GuiNode};
use crate::discovery::Discovery;
use crate::viewer::{Action, EditorState, FlowViewer};
use egui::{Color32, RichText};
use egui_snarl::ui::{NodeLayout, PinPlacement, SnarlStyle, SnarlWidget};
use egui_snarl::Snarl;
use mot_core::lua_processor::LuaProcessor;
use mot_core::midi_io;
use mot_flow::model::resolve_script;
use mot_flow::{event_channel, Flow, FlowEvent, FlowEventReceiver, FlowHandle, NodeKind};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const LOG_LINES: usize = 200;
/// Leave time for drawing and input even when producers keep the queue busy.
const EVENTS_PER_FRAME: usize = 256;
/// Wait after the last edit before restarting, so typing a name restarts once.
const LIVE_EDIT_DELAY: Duration = Duration::from_millis(700);

/// The running flow and its event stream.
struct Running {
    handle: FlowHandle,
    events: FlowEventReceiver,
}

type PendingReload = (u32, String, Receiver<Result<(), String>>);

pub struct MotApp {
    snarl: Snarl<GuiNode>,
    state: EditorState,
    path: Option<PathBuf>,
    running: Option<Running>,
    log: VecDeque<(Color32, String)>,
    discovery: Discovery,
    last_discovery: Instant,
    title: String,
    reloads: Vec<PendingReload>,
}

fn style() -> SnarlStyle {
    SnarlStyle {
        node_layout: Some(NodeLayout::coil()),
        pin_placement: Some(PinPlacement::Edge),
        pin_size: Some(9.0),
        collapsible: Some(true),
        ..SnarlStyle::new()
    }
}

impl MotApp {
    pub fn new(path: Option<PathBuf>, run: bool) -> MotApp {
        let mut app = MotApp {
            snarl: Snarl::new(),
            state: EditorState::default(),
            path: None,
            running: None,
            log: VecDeque::new(),
            discovery: Discovery::start(),
            last_discovery: Instant::now(),
            title: String::new(),
            reloads: Vec::new(),
        };
        app.refresh_midi();
        match path {
            Some(path) => {
                app.open(path);
                if run && app.path.is_some() {
                    app.start();
                }
            }
            None => app.info("Right-click the canvas to add nodes. Drag from a pin to connect."),
        }
        app
    }

    fn push_log(&mut self, color: Color32, line: String) {
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back((color, line));
    }

    fn info(&mut self, line: impl Into<String>) {
        self.push_log(Color32::GRAY, line.into());
    }

    fn error(&mut self, line: impl Into<String>) {
        self.push_log(Color32::from_rgb(0xe0, 0x60, 0x60), line.into());
    }

    fn refresh_midi(&mut self) {
        self.state.midi_inputs = midi_io::input_port_names().unwrap_or_default();
        self.state.midi_outputs = midi_io::output_port_names().unwrap_or_default();
    }

    fn node_name(&self, id: u32) -> String {
        self.snarl
            .nodes()
            .find(|node| node.id == id)
            .map_or_else(|| format!("node {id}"), |node| format!("{} #{id}", node.kind.title()))
    }

    fn load_flow(&mut self, flow: &Flow) {
        self.reloads.clear();
        self.stop();
        self.snarl = from_flow(flow);
        self.state.statuses.clear();
        self.state.changed = false;
    }

    fn open(&mut self, path: PathBuf) {
        match Flow::load(&path) {
            Ok(flow) => {
                self.load_flow(&flow);
                self.info(format!("Opened {}", path.display()));
                self.path = Some(path);
            }
            Err(error) => self.error(error),
        }
    }

    fn save_to(&mut self, path: PathBuf) {
        match to_flow(&self.snarl).save(&path) {
            Ok(()) => {
                self.info(format!("Saved {}", path.display()));
                self.path = Some(path);
                self.state.changed = false;
            }
            Err(error) => self.error(error),
        }
    }

    fn save(&mut self, choose: bool) {
        let path = match (&self.path, choose) {
            (Some(path), false) => Some(path.clone()),
            _ => rfd::FileDialog::new()
                .add_filter("mot flow", &["json"])
                .set_file_name("flow.json")
                .save_file(),
        };
        if let Some(path) = path {
            self.save_to(path);
        }
    }

    fn start(&mut self) {
        self.state.restart_requested = None;
        self.stop();
        self.state.statuses.clear();
        let flow = to_flow(&self.snarl).resolved(self.path.as_deref());
        let (sender, events) = event_channel();
        match mot_flow::start(&flow, sender) {
            Ok(handle) => {
                self.state.running = true;
                self.running = Some(Running { handle, events });
                self.info(format!("Running {} nodes", flow.nodes.len()));
            }
            Err(errors) => {
                for error in errors {
                    match error.node {
                        Some(node) => {
                            self.state.status(node).error = Some(error.message.clone());
                            let name = self.node_name(node);
                            self.error(format!("{name}: {}", error.message));
                        }
                        None => self.error(error.message),
                    }
                }
            }
        }
    }

    fn stop(&mut self) {
        if let Some(running) = self.running.take() {
            running.handle.stop();
            // Workers have stopped producing; preserve their final errors too.
            for event in running.events.try_iter() {
                self.handle_event(event);
            }
            self.info("Flow stopped");
        }
        self.state.running = false;
    }

    /// Returns true if the batch filled; more events may still be queued.
    fn drain_events(&mut self, events: impl Iterator<Item = FlowEvent>) -> bool {
        let mut count = 0;
        for event in events.take(EVENTS_PER_FRAME) {
            self.handle_event(event);
            count += 1;
        }
        count == EVENTS_PER_FRAME
    }

    fn handle_event(&mut self, event: FlowEvent) {
        match event {
            FlowEvent::Started { .. } | FlowEvent::Stopped { .. } => {}
            FlowEvent::Listening { node, address } => {
                self.state.status(node).listening = Some(address.to_string());
                let name = self.node_name(node);
                self.info(format!("{name} listening on {address}"));
            }
            FlowEvent::Monitor { node, line } => self.state.status(node).push_monitor(line),
            FlowEvent::Warning { node, message } => {
                self.state.status(node).warning = Some(message.clone());
                let name = self.node_name(node);
                self.push_log(Color32::from_rgb(0xe0, 0xb0, 0x30), format!("{name}: {message}"));
            }
            FlowEvent::Error { node, message } => {
                self.state.status(node).error = Some(message.clone());
                let name = self.node_name(node);
                self.error(format!("{name} failed: {message}"));
            }
        }
    }

    /// Reads runtime events and activity counters; notices when every node stopped.
    fn poll_runtime(&mut self) {
        let Some(running) = self.running.take() else { return };
        // Snapshot before draining so a worker finishing just after an empty
        // drain cannot cause its final error to be discarded.
        let workers_running = running.handle.is_running();
        let batch_full = self.drain_events(running.events.try_iter());
        let now = Instant::now();
        let ids: Vec<u32> = self.snarl.nodes().map(|node| node.id).collect();
        for id in ids {
            let count = running.handle.activity(id);
            self.state.status(id).set_activity(count, now);
        }
        // Keep finished workers until their final events have been displayed.
        if workers_running || batch_full {
            self.running = Some(running);
        } else {
            running.handle.stop();
            self.state.running = false;
            self.info("All nodes stopped");
        }
    }

    fn handle_actions(&mut self) {
        for action in std::mem::take(&mut self.state.actions) {
            match action {
                Action::Trigger(node) => {
                    if let Some(running) = &self.running {
                        running.handle.trigger(node);
                    }
                }
                Action::RefreshMidi => {
                    self.refresh_midi();
                    let (inputs, outputs) = (self.state.midi_inputs.len(), self.state.midi_outputs.len());
                    self.info(format!("Found {inputs} MIDI inputs and {outputs} MIDI outputs"));
                }
                Action::ReloadLua(node) => self.reload_lua(node),
            }
        }
    }

    /// Restarts a running flow shortly after the last edit, so changed
    /// settings and connections take effect without pressing Stop and Run.
    fn apply_live_edits(&mut self) {
        let Some(edited) = self.state.restart_requested else { return };
        if self.running.is_none() {
            self.state.restart_requested = None;
        } else if edited.elapsed() >= LIVE_EDIT_DELAY {
            self.state.restart_requested = None;
            self.info("Flow changed, restarting");
            self.start();
        }
    }

    fn reload_lua(&mut self, node: u32) {
        if self.reloads.iter().any(|(pending_node, _, _)| *pending_node == node) {
            return;
        }
        let script = self.snarl.nodes().find(|n| n.id == node).and_then(|n| match &n.kind {
            NodeKind::LuaProcessor { script } => Some(script.clone()),
            _ => None,
        });
        let Some(script) = script else { return };
        let resolved = resolve_script(&script, self.path.as_deref());
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            let result = LuaProcessor::new(&resolved.to_string_lossy())
                .map(|_| ())
                .map_err(|error| error.to_string());
            let _ = sender.send(result);
        });
        self.reloads.push((node, script, receiver));
    }

    fn poll_reloads(&mut self) {
        let mut pending = Vec::new();
        for (node, script, receiver) in std::mem::take(&mut self.reloads) {
            let result = match receiver.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    pending.push((node, script, receiver));
                    continue;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("script validation worker stopped".into()),
            };
            if !self.snarl.nodes().any(|n| n.id == node && matches!(&n.kind, NodeKind::LuaProcessor { script: current } if current == &script)) {
                continue;
            }
            let name = self.node_name(node);
            match result {
                Ok(()) => {
                    self.state.status(node).error = None;
                    self.state.status(node).warning = None;
                    self.info(format!("{name}: {script} loads correctly"));
                    if self.running.is_some() {
                        self.start();
                    }
                }
                Err(error) => {
                    let message = format!("could not load Lua script {script}: {error}");
                    self.state.status(node).error = Some(message.clone());
                    self.error(format!("{name}: {message}"));
                }
            }
        }
        self.reloads = pending;
    }

    fn window_title(&self) -> String {
        let file = self
            .path
            .as_ref()
            .and_then(|path| path.file_name())
            .map_or_else(|| "untitled".to_string(), |name| name.to_string_lossy().into_owned());
        let changed = if self.state.changed { " •" } else { "" };
        format!("mot-gui — {file}{changed}")
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let running = self.state.running;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!running, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New").clicked() {
                        self.load_flow(&Flow::new());
                        self.path = None;
                        ui.close();
                    }
                    if ui.button("Open…").clicked() {
                        ui.close();
                        if let Some(path) = rfd::FileDialog::new().add_filter("mot flow", &["json"]).pick_file() {
                            self.open(path);
                        }
                    }
                    if ui.button("Save").clicked() {
                        ui.close();
                        self.save(false);
                    }
                    if ui.button("Save as…").clicked() {
                        ui.close();
                        self.save(true);
                    }
                });
                ui.menu_button("Presets", |ui| {
                    ui.label(RichText::new("The mot subcommands as flows").weak());
                    for (name, flow) in mot_flow::presets::all() {
                        if ui.button(name).clicked() {
                            self.load_flow(&flow);
                            self.path = None;
                            self.state.changed = true;
                            ui.close();
                        }
                    }
                });
            });
            ui.separator();
            if running {
                if ui.button(RichText::new("■ Stop").strong()).clicked() {
                    self.stop();
                }
                ui.label(RichText::new("Running").color(Color32::from_rgb(0x50, 0xc0, 0x70)));
            } else if ui.button(RichText::new("▶ Run").strong()).clicked() {
                self.start();
            }
            ui.separator();
            ui.label(RichText::new(format!("{} nodes", self.snarl.nodes().count())).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).weak());
                ui.label(RichText::new("MIDI").color(crate::viewer::MIDI_COLOR));
                ui.label(RichText::new("OSC").color(crate::viewer::OSC_COLOR));
            });
        });
    }
}

impl eframe::App for MotApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_runtime();
        self.poll_reloads();
        if self.last_discovery.elapsed() > Duration::from_secs(1) {
            self.state.osc_services = self.discovery.services();
            self.last_discovery = Instant::now();
        }

        let title = self.window_title();
        if title != self.title {
            ui.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("log").resizable(true).default_size(110.0).show(ui, |ui| {
            egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                for (color, line) in &self.log {
                    ui.label(RichText::new(line).color(*color).monospace().small());
                }
            });
        });
        egui::CentralPanel::default().show(ui, |ui| {
            SnarlWidget::new()
                .id_salt("mot-flow")
                .style(style())
                .show(&mut self.snarl, &mut FlowViewer { state: &mut self.state }, ui);
        });

        self.handle_actions();
        self.apply_live_edits();
        if self.running.is_some() {
            ui.request_repaint_after(Duration::from_millis(50));
        } else {
            ui.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn on_exit(&mut self) {
        self.stop();
        self.discovery.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> MotApp {
        MotApp {
            snarl: Snarl::new(),
            state: EditorState::default(),
            path: None,
            running: None,
            log: VecDeque::new(),
            discovery: Discovery::default(),
            last_discovery: Instant::now(),
            title: String::new(),
            reloads: Vec::new(),
        }
    }

    #[test]
    fn event_backlog_is_processed_in_batches_without_losing_final_errors() {
        let mut app = app();
        let (sender, events) = channel();
        for _ in 0..EVENTS_PER_FRAME * 2 {
            sender.send(FlowEvent::Started { node: 1 }).unwrap();
        }
        sender.send(FlowEvent::Error { node: 1, message: "final failure".into() }).unwrap();
        drop(sender);
        assert!(app.drain_events(events.try_iter()));
        assert!(app.state.status(1).error.is_none());
        assert!(app.drain_events(events.try_iter()));
        assert!(!app.drain_events(events.try_iter()));
        assert_eq!(app.state.status(1).error.as_deref(), Some("final failure"));
    }

    #[test]
    fn finished_runtime_preserves_its_final_error() {
        let mut app = app();
        let mut flow = Flow::new();
        let node = flow.add(NodeKind::LuaProcessor { script: "/missing-mot-test-script.lua".into() });
        let (sender, events) = event_channel();
        let handle = mot_flow::start(&flow, sender).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while handle.is_running() {
            assert!(Instant::now() < deadline, "worker did not finish");
            std::thread::sleep(Duration::from_millis(1));
        }
        app.running = Some(Running { handle, events });
        app.state.running = true;
        app.poll_runtime();
        assert!(app.state.status(node).error.as_deref().unwrap().contains("could not load"));
        assert!(app.running.is_none());
        assert!(!app.state.running);
    }
}
