use std::io::{BufRead, BufReader};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

fn temp_flow(name: &str, json: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mot-run-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, json).unwrap();
    path
}

fn mot(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_mot")).args(args).output().unwrap()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn missing_and_malformed_flow_files_fail() {
    let output = mot(&["run", "no-such-mot-flow.json"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("Could not read flow file"), "{}", stderr(&output));

    let path = temp_flow("malformed.json", "{ not json");
    let output = mot(&["run", path.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("Invalid flow file"), "{}", stderr(&output));
}

#[test]
fn invalid_flows_list_their_problems() {
    let path = temp_flow("invalid.json", r#"{"nodes":[
        {"id":1,"kind":{"type":"ManualMidi","bytes":[1]}},
        {"id":2,"kind":{"type":"OscSend","target":"127.0.0.1:1"}}],
        "edges":[{"from":{"node":1,"port":0},"to":{"node":2,"port":0}}]}"#);
    let output = mot(&["run", path.to_str().unwrap()]);
    assert!(!output.status.success());
    let text = stderr(&output);
    assert!(text.contains("Invalid flow") && text.contains("cannot connect MIDI output"), "{text}");
}

#[test]
fn node_failures_exit_with_an_error() {
    let occupied = UdpSocket::bind("127.0.0.1:0").unwrap();
    let json = format!(
        r#"{{"nodes":[{{"id":1,"kind":{{"type":"OscReceive","bind":"{}"}}}},{{"id":2,"kind":{{"type":"Monitor"}}}}],
            "edges":[{{"from":{{"node":1,"port":0}},"to":{{"node":2,"port":0}}}}]}}"#,
        occupied.local_addr().unwrap()
    );
    let path = temp_flow("occupied.json", &json);
    let output = mot(&["run", path.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("node 1 (OSC Receive) failed: Could not bind OSC listener"), "{}", stderr(&output));
}

#[test]
fn runs_an_osc_forwarding_flow() {
    let sink = UdpSocket::bind("127.0.0.1:0").unwrap();
    sink.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let json = format!(
        r#"{{"nodes":[
            {{"id":1,"kind":{{"type":"OscReceive","bind":"127.0.0.1:{port}"}}}},
            {{"id":2,"kind":{{"type":"OscSend","target":"{}"}}}},
            {{"id":3,"kind":{{"type":"Monitor"}}}}],
          "edges":[
            {{"from":{{"node":1,"port":0}},"to":{{"node":2,"port":0}}}},
            {{"from":{{"node":1,"port":0}},"to":{{"node":3,"port":0}}}}]}}"#,
        sink.local_addr().unwrap()
    );
    let path = temp_flow("forward.json", &json);
    let mut child = Command::new(env!("CARGO_BIN_EXE_mot"))
        .args(["run", "-v", path.to_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // Wait until the sender node is running too.
    for line in lines.by_ref() {
        if line.unwrap().contains("node 2 (OSC Send) started") {
            break;
        }
    }

    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let packet = rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage {
        addr: "/run".into(),
        args: vec![rosc::OscType::Int(5)],
    }))
    .unwrap();
    sender.send_to(&packet, ("127.0.0.1", port)).unwrap();

    let mut buf = [0u8; 1024];
    let (size, _) = sink.recv_from(&mut buf).expect("forwarded packet");
    let (_, received) = rosc::decoder::decode_udp(&buf[..size]).unwrap();
    assert!(format!("{received:?}").contains("/run"));
    let monitored = lines.map(Result::unwrap).find(|line| line.starts_with("[3]")).unwrap();
    assert!(monitored.contains("/run"), "{monitored}");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn relative_scripts_resolve_next_to_the_flow_file() {
    let dir = std::env::temp_dir().join(format!("mot-run-rel-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("lua")).unwrap();
    std::fs::write(dir.join("lua/pass.lua"), "function process_midi(m) return m end").unwrap();
    let flow = dir.join("flow.json");
    std::fs::write(&flow, r#"{"nodes":[
        {"id":1,"kind":{"type":"ManualMidi","bytes":[144,60,100]}},
        {"id":2,"kind":{"type":"LuaProcessor","script":"lua/pass.lua"}},
        {"id":3,"kind":{"type":"Monitor"}}],
      "edges":[{"from":{"node":1,"port":0},"to":{"node":2,"port":0}},
               {"from":{"node":2,"port":0},"to":{"node":3,"port":0}}]}"#).unwrap();
    // Run from another directory so only the flow file's folder has the script.
    let mut child = Command::new(env!("CARGO_BIN_EXE_mot"))
        .args(["run", "-v", flow.to_str().unwrap()])
        .current_dir(std::env::temp_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let started = lines.by_ref().map(Result::unwrap).any(|line| line.contains("node 2 (Lua Processor) started"));
    child.kill().unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(started, "stderr: {}", String::from_utf8_lossy(&output.stderr));
    // The file on disk still holds the relative path.
    assert!(std::fs::read_to_string(&flow).unwrap().contains("\"lua/pass.lua\""));
}
