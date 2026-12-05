use std::path::{Path, PathBuf};
use std::process::Command;

/// Scripts live at the workspace root, two levels above this crate.
fn workspace_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(relative)
}

#[test]
fn documented_processor_commands_parse_without_midi_devices() {
    for script in [
        "scripts/chord_generator.lua",
        "scripts/example_processor.lua",
        "scripts/passthrough.lua",
        "scripts/velocity_filter.lua",
        "scripts/channel_router.lua",
    ] {
        let script = workspace_path(script);
        assert!(script.is_file(), "missing documented script: {}", script.display());
        let script = script.to_str().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_mot"))
            .args(["midi_processor", "--script", script, "-v", "0", "1", "--help"])
            .output()
            .expect("run mot");
        assert!(
            output.status.success(),
            "documented arguments for {script} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let output = Command::new(env!("CARGO_BIN_EXE_mot"))
        .args(["midi_processor", "--midi_input_index", "0", "--help"])
        .output()
        .expect("run mot");
    assert!(!output.status.success(), "unknown flags must be rejected");
}
