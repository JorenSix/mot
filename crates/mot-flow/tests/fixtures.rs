use mot_flow::{validate, Flow, NodeKind};
use std::path::Path;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

#[test]
fn acceptance_fixture_loads_and_describes_two_flows() {
    let flow = Flow::load(&fixture("acceptance.json")).unwrap();
    assert_eq!(flow.nodes.len(), 7);
    assert_eq!(flow.edges.len(), 5);
    assert!(flow.nodes.iter().any(|n| matches!(&n.kind, NodeKind::LuaProcessor { script } if script.ends_with("arpeggiator.lua"))));
    let errors = validate(&flow);
    if cfg!(target_family = "unix") {
        assert_eq!(errors, vec![]);
    } else {
        // Virtual MIDI ports are not available on Windows.
        assert!(errors.iter().all(|e| e.message.contains("virtual")), "{errors:?}");
    }
    // Saving and loading again keeps the flow.
    assert_eq!(Flow::from_json(&flow.to_json()).unwrap(), flow);
}
