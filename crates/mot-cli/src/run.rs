//! `mot run flow.json`: runs a saved flow without the GUI.

use mot_flow::{event_channel, FlowEvent, Flow};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::Duration;

/// Runs the flow until Ctrl+C or until every node has stopped. Returns the
/// process exit code: 1 when the flow could not start or a node failed.
pub fn run_flow(path: &Path, verbose: bool, running: Arc<AtomicBool>) -> i32 {
    let flow = match Flow::load(path) {
        Ok(flow) => flow,
        Err(error) => {
            eprintln!("{error}");
            return 1;
        }
    };
    let titles: HashMap<u32, &str> = flow.nodes.iter().map(|node| (node.id, node.kind.title())).collect();
    let name = |node: u32| format!("node {node} ({})", titles.get(&node).copied().unwrap_or("?"));

    let (sender, events) = event_channel();
    let handle = match mot_flow::start_with_flag(&flow.resolved(Some(path)), sender, running) {
        Ok(handle) => handle,
        Err(errors) => {
            eprintln!("Invalid flow {}:", path.display());
            for error in errors {
                eprintln!("  {error}");
            }
            return 1;
        }
    };
    if verbose {
        println!("Running {} with {} nodes. Press Ctrl+C to stop.", path.display(), flow.nodes.len());
    }

    let mut failed = false;
    let mut report = |event: FlowEvent| match event {
        FlowEvent::Listening { node, address } => println!("{} listening on {address}", name(node)),
        FlowEvent::Monitor { node, line } => println!("[{node}] {line}"),
        FlowEvent::Warning { node, message } => eprintln!("{}: {message}", name(node)),
        FlowEvent::Error { node, message } => {
            failed = true;
            eprintln!("{} failed: {message}", name(node));
        }
        FlowEvent::Started { node } if verbose => println!("{} started", name(node)),
        FlowEvent::Stopped { node } if verbose => println!("{} stopped", name(node)),
        FlowEvent::Started { .. } | FlowEvent::Stopped { .. } => {}
    };
    while handle.is_running() {
        match events.recv_timeout(Duration::from_millis(100)) {
            Ok(event) => report(event),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    handle.stop();
    for event in events.try_iter() {
        report(event);
    }
    i32::from(failed)
}
