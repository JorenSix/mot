use std::io::Write;
use std::net::UdpSocket;
use std::process::{Command, Stdio};

fn assert_failed_with(output: std::process::Output, message: &str) {
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(message), "stderr was: {stderr}");
}

#[test]
fn occupied_osc_port_is_reported() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap().to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_mot"))
        .args(["osc_echo", &address])
        .output()
        .unwrap();
    assert_failed_with(output, "Could not bind OSC listener");
}

#[test]
fn missing_script_is_reported_without_midi_devices() {
    let output = Command::new(env!("CARGO_BIN_EXE_mot"))
        .args(["midi_processor", "--script", "missing-mot-test-script.lua"])
        .output()
        .unwrap();
    assert_failed_with(output, "Error loading Lua script");
}

#[test]
fn osc_send_reports_invalid_input_and_network_errors() {
    let mut process = Command::new(env!("CARGO_BIN_EXE_mot"))
        .args(["osc_send", "127.0.0.1:1234"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process.stdin.take().unwrap().write_all(&[0xff, b'\n']).unwrap();
    assert_failed_with(process.wait_with_output().unwrap(), "Could not read from stdin");

    let mut process = Command::new(env!("CARGO_BIN_EXE_mot"))
        .args(["osc_send", "127.0.0.1:1234"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The resulting encoded OSC datagram exceeds the IPv4 UDP payload limit.
    let input = format!("/test {}\n", "x".repeat(70_000));
    process.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    assert_failed_with(process.wait_with_output().unwrap(), "Could not send OSC message");
}
