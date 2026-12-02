use std::path::Path;
use std::process::Command;

#[test]
fn documented_processor_commands_parse_without_midi_devices() {
    for script in [
        "scripts/chord_generator.lua",
        "scripts/example_processor.lua",
        "scripts/passthrough.lua",
        "scripts/velocity_filter.lua",
        "scripts/channel_router.lua",
    ] {
        assert!(Path::new(script).is_file(), "missing documented script: {script}");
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
