// Release builds on Windows start without a console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! mot-gui: a node editor to build and run MIDI/OSC/Lua flows.

mod app;
mod convert;
mod discovery;
mod viewer;

use std::path::PathBuf;

const USAGE: &str = "mot-gui - node editor for mot, MIDI and OSC Tools

Usage: mot-gui [flow.json]

Build flows from MIDI, OSC and Lua nodes, run them and save them as JSON.
Run a saved flow without the GUI with: mot run flow.json

Options:
  -h, --help     Print help
  -V, --version  Print version";

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    Open(Option<PathBuf>),
    Invalid(String),
}

fn parse_args(args: &[String]) -> Command {
    match args {
        [] => Command::Open(None),
        [flag] if flag == "-h" || flag == "--help" => Command::Help,
        [flag] if flag == "-V" || flag == "--version" => Command::Version,
        [flag] if flag.starts_with('-') => Command::Invalid(format!("unknown option {flag}")),
        [path] => Command::Open(Some(PathBuf::from(path))),
        _ => Command::Invalid("expected at most one flow file".into()),
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = match parse_args(&args) {
        Command::Help => {
            println!("{USAGE}");
            return Ok(());
        }
        Command::Version => {
            println!("mot-gui {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Command::Invalid(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            std::process::exit(2);
        }
        Command::Open(path) => path,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("mot-gui")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("mot-gui", options, Box::new(move |_cc| Ok(Box::new(app::MotApp::new(path)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_command_line() {
        assert_eq!(parse_args(&args(&[])), Command::Open(None));
        assert_eq!(parse_args(&args(&["--help"])), Command::Help);
        assert_eq!(parse_args(&args(&["-V"])), Command::Version);
        assert_eq!(parse_args(&args(&["f.json"])), Command::Open(Some("f.json".into())));
        assert!(matches!(parse_args(&args(&["-x"])), Command::Invalid(_)));
        assert!(matches!(parse_args(&args(&["a", "b"])), Command::Invalid(_)));
    }
}
