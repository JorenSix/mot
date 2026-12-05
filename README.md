<p align="center">
  <img src="misc/mot-moth.svg" width="280" alt="mot moth with waveform wings and five MIDI pins">
</p>

![mot build](https://github.com/JorenSix/mot/actions/workflows/build.yml/badge.svg "Build mot")


mot - MIDI and OSC Tools
------------------------

mot consists of several MIDI and OSC command line tools. These are mainly of interest to debug and check OSC messages and MIDI devices. There are applications to:
* `midi_echo`: prints MIDI messages coming from a connected MIDI device.
* `osc_echo`: prints OSC messages arriving at a certain UDP port.
* `osc_send`: sends OSC messages from STDIN to a certain host.
* `midi_to_osc`: sends MIDI messages to an OSC target.
* `osc_to_midi`: sends OSC byte arguments to a MIDI output.
* `midi_processor`: transforms MIDI using Lua scripts.
* `midi_roundtrip_latency`: measure MIDI round-trip latency.
* `run`: runs a flow file made in `mot-gui`, without a window.

mot also comes with `mot-gui`, a node editor. In it you connect MIDI inputs and outputs, OSC receivers and senders, Lua processors, MIDI/OSC bridges, monitors and manual senders into flows. You can run several flows at once and save them as JSON. See [mot-gui node editor](#mot-gui-node-editor) below.

## Install MIDI and OSC Tools mot

Prebuilt binaries are published on the [releases page](https://github.com/JorenSix/mot/releases). There are two archives per platform. `mot-<platform>` contains the `mot` command line executable. `mot-gui-<platform>` contains the `mot-gui` node editor. Both contain the example Lua processor scripts, README and license.

| Platform | Command line `mot` | Node editor `mot-gui` |
|---|---|---|
| Linux x86_64 | `mot-linux-x86_64.tar.gz` | `mot-gui-linux-x86_64.tar.gz` |
| Linux ARM64 | `mot-linux-aarch64.tar.gz` | `mot-gui-linux-aarch64.tar.gz` |
| Linux ARMv7 (32-bit Raspberry Pi OS) | `mot-linux-armv7.tar.gz` | not available |
| macOS Apple Silicon | `mot-macos-aarch64.tar.gz` | `mot-gui-macos-aarch64.tar.gz` |
| macOS Intel | `mot-macos-x86_64.tar.gz` | `mot-gui-macos-x86_64.tar.gz` |
| Windows x86_64 | `mot-windows-x86_64.zip` | `mot-gui-windows-x86_64.zip` |
| Windows ARM64 | `mot-windows-aarch64.zip` | `mot-gui-windows-aarch64.zip` |

The Linux builds need ALSA (`libasound2`). `mot-gui` on Linux also needs a desktop with X11 or Wayland and a Vulkan or OpenGL driver.

Building from source requires [Rust and Cargo](https://www.rust-lang.org/tools/install) 1.100.1 or later and a C compiler for bundled Lua 5.4. On Debian or Ubuntu, install `build-essential libasound2-dev pkg-config` first. For `mot-gui`, also install `libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev`.

~~~~~~
git clone --depth 1 https://github.com/JorenSix/mot.git
cd mot
cargo build --locked --release --workspace
cargo install --locked --path crates/mot-cli
cargo install --locked --path crates/mot-gui
mot -h
~~~~~~

These commands assume that `~/.cargo/bin` is present in the users `$PATH`. Alternatively you can copy the executables to a directory more likely to be in the path:

~~~~~~
git clone --depth 1 https://github.com/JorenSix/mot.git
cd mot
cargo build --locked --release --workspace
sudo cp target/release/mot target/release/mot-gui /usr/local/bin
~~~~~~

To build only the command line tool, without the GUI dependencies, use `cargo build --locked --release -p mot-cli`.

The source is a Cargo workspace:

* `crates/mot-core`: MIDI and OSC I/O, Lua processing, mDNS and the MIDI/OSC conversions.
* `crates/mot-flow`: the flow model (JSON) and the runtime that runs flows without a window.
* `crates/mot-cli`: the `mot` command line tool.
* `crates/mot-gui`: the `mot-gui` node editor.


## Command line applications in mot

`mot` works with sub-applications which are called with e.g. `mot midi_echo` to call the `midi_echo`sub application. Each sub-application also comes with a help function: `mot midi_echo -h`

~~~~~~
mot - Midi and OSC Tools

Usage: mot <COMMAND>

Commands:
  midi_to_osc             Send MIDI over OSC
  osc_to_midi             Translate OSC to MIDI
  midi_echo               Print incoming MIDI messages.
  osc_echo                Print incoming OSC messages.
  osc_send                Send OSC messages from STDIN
  midi_roundtrip_latency  Test MIDI roundtrip latency
  midi_processor          Process MIDI messages through a Lua script
  run                     Run a flow file saved by mot-gui (JSON)
  help                    Print help

Options:
  -h, --help     Print help
  -V, --version  Print version
~~~~~~

### MIDI echo

MIDI device indices are positional and default to 0. Index `6666` creates a virtual port on Unix only. Press Enter in an interactive terminal or Ctrl+C to stop a MIDI listener; noninteractive EOF leaves it running.

This application prints MIDI messages which are received on a MIDI input port. There is also an option to list all input midi ports. This application is ideal to check if a) a MIDI device is correctly recognized, b) a MIDI device sends messages and c) a MIDI device sends the expected messages.

~~~~~~
mot midi_echo -l
#Listing MIDI input devices:
# Available MIDI input ports:
# 0: Teensy MIDI Port 1
mot midi_echo 0
~~~~~~

### OSC echo

OSC addresses require IPv4 literals and UDP ports. `osc_echo` and `osc_to_midi` bind the specified local address; `osc_send` and `midi_to_osc` use a destination. Use `0.0.0.0` to listen on all IPv4 interfaces. The bridge path defaults to `/midi`. Receivers bind before mDNS advertisement. A wildcard IPv4 bind is advertised on IPv4 interfaces; a specific bind is advertised for that address. Port 0 selects an available port, which is then advertised. Discovery errors are reported and the listener continues. Stop listeners with Ctrl+C.

This application prints OSC messages which are received on a certain UDP port. This application is ideal to check if a) a OSC messages are being received and b) the OSC messages received are in the expected place or type.

~~~~~~bash
mot osc_echo 127.0.0.1:6666
~~~~~~

### MIDI to OSC bridge

This application sends incoming MIDI messages over OSC to an OSC receiver. This is ideal if you want to send MIDI messages over the network.

On Unix, it also allows creating a virtual MIDI port. This can be useful e.g. to send messages from a browser window, over MIDI, to a network. If mot is running, a browser can send messages to a virtual port which is then translated to UDP messages on a network.

~~~~~~bash
mot midi_to_osc 127.0.0.1:5566 /midi_transport 6666
~~~~~~

### OSC to MIDI bridge

This application receives OSC messages and sends them to a MIDI device. This is ideal if you want to receive messages coming from the @midi_to_osc@ command. The decoding is simple: it expects OSC messages with each byte of a midi message encoded in an integer. Each integer is packed in a byte and send to MIDI transparently. Each OSC argument must be an integer between 0 and 255 inclusive. Empty messages and messages with an invalid argument are ignored in full. OSC bundles are printed but not forwarded to MIDI.

On Unix, it also allows creating a virtual MIDI port. The following example receives OSC on UDP port 5566 and sends it to a virtual midi port.

~~~~~~bash
mot osc_to_midi 127.0.0.1:5566 /m 6666
~~~~~~

### OSC send

This application sends OSC messages read from STDIN and sends the message to the specified host and port. This can be used to check if manually constructed OSC messages arrive on a listening server or to check message handlers. See the example below.

There is limited support for typed OSC message arguments and there are a few limitations. Each line that comes in via STDIN is split on whitespace. The first token is interpreted as the OSC method, the other tokens are seen as OSC message arguments. If an argument is an integer or a float the corresponding OSC type is used, otherwise the OSC argument is a string. String arguments with spaces are not supported. The sender uses an OS-assigned source port and exits at EOF or on Ctrl+C.

~~~~~~bash
#Listen to incoming osc messages in the background
mot osc_echo 127.0.0.1:6666 &
#Send an OSC message
printf '/test 12 15.2 str_arg\n' | mot osc_send 127.0.0.1:6666
#Response generated by osc_echo:
msg: OscMessage { addr: "/test", args: [Int(12), Float(15.2), String("str_arg")] }
~~~~~~


### MIDI processor

This application processes incoming MIDI messages using Lua scripts and applies transformations before sending them to a MIDI output port. This is useful for filtering, modifying, transposing, generating chords, or routing MIDI messages between devices.

~~~~~~bash
# List available MIDI input and output ports
mot midi_processor -l
# Use indices from the device listing; generate chords from single notes
mot midi_processor --script scripts/chord_generator.lua -v 0 1
# Transpose notes up by one octave
mot midi_processor --script scripts/example_processor.lua  0 1
~~~~~~

Indices are positional and default to 0. The script option is required unless listing devices. See [the Lua guide](scripts/README.md) for more Lua processor examples and documentation.

### MIDI round-trip latency

This application sends out a MIDI message as quickly as possible when a MIDI message is received. It can be used to measure MIDI round-trip latency if it is used together with the Teensy patch in the `misc` directory.  The sketch reports elapsed time in microseconds. The author observed sub-millisecond round-trip latency in the setup below; results depend on the devices and system. An example on macOS can be seen below:


![MIDI round trip latency](misc/round_trip.webp "Round_trip latency measurement")


The roundtrip time for a midi message send over BTLE is much worse: with an ESP32 I measured  an average of 43 +-	6 milliseconds with the worst rountrip time around 60 ms.



## mot-gui node editor

`mot-gui` is a desktop app in which the parts of mot are nodes on a canvas. Start it with `mot-gui`, with `mot-gui flow.json` to open a flow, or with `mot-gui --run flow.json` to open a flow and start it right away.

* Right-click the canvas to add a node. Drag from an output pin to an input pin to connect two nodes. Orange pins carry MIDI, blue pins carry OSC. Connections between different types are refused. A Monitor accepts both.
* Each node holds its own settings. MIDI nodes select a port from the list, by name, by index, or as a new virtual port (macOS and Linux). A port name may be part of the full name, for example `IAC`. A port name only connects to a port that already exists; the node shows which port it matches. To create a new port that other apps can use, choose *Virtual port*. OSC Receive has a host and a UDP port to listen on, and can advertise itself via mDNS. OSC Send has a target host and UDP port, and lists OSC services found via mDNS. A Lua Processor has a script picker and a *Reload script* button.
* Press *Run* to start every flow on the canvas, and *Stop* to stop them. While a flow runs, a node header flashes green when a message passes, Monitor nodes show incoming messages, and Manual MIDI and Manual OSC nodes get a *Send* button. When a node fails, for example because a MIDI port is missing, a Lua script is invalid or a UDP port is in use, it turns red and shows the error. The other nodes keep running.
* You can change settings and connections while a flow runs. The flow restarts shortly after the last change, so the change takes effect without pressing Stop and Run.
* *File → Save* writes the flow as JSON. *Presets* has each `mot` subcommand as a flow.

| Node | Input | Output | Does |
|---|---|---|---|
| MIDI In | | MIDI | Receives from a MIDI port |
| MIDI Out | MIDI | | Sends to a MIDI port |
| OSC Receive | | OSC | Listens on a UDP port |
| OSC Send | OSC | | Sends to a UDP host and port |
| Lua Processor | MIDI | MIDI | Runs `process_midi` from a [Lua script](scripts/README.md) |
| MIDI → OSC | MIDI | OSC | Wraps MIDI bytes as integer OSC arguments |
| OSC → MIDI | OSC | MIDI | Unwraps integer OSC arguments on one address into MIDI bytes |
| Monitor | any | | Shows messages |
| Manual OSC | | OSC | Sends an `osc_send`-style line on a button press |
| Manual MIDI | | MIDI | Sends MIDI bytes on a button press |

### Flow overload behavior

Each node input holds at most 256 pending messages. If a consumer cannot keep up, new messages for that input are dropped; other downstream nodes continue independently. Enqueueing never waits for a consumer, including inside MIDI callbacks. Manual nodes accept at most one pending button trigger and reject further triggers until it is consumed. Overload can drop MIDI note-off messages, so reduce the input rate or simplify processing if a flow cannot keep up.

Monitor output and transient warnings share a separate queue of at most 256 events. New monitor lines and warnings are discarded when that queue is full, including when CLI output is blocked or the GUI is busy. Node start, listening, failure and stop events are retained reliably; their storage is bounded by the number of nodes. The monitor display's 100-line history is an additional display limit.

### Running a flow without the GUI

A flow saved in `mot-gui` can run on the command line, for example on a Raspberry Pi without a display:

~~~~~~bash
mot run flow.json
mot run -v flow.json   # also print when each node starts and stops
~~~~~~

Manual MIDI and Manual OSC nodes require the GUI *Send* button. `mot run` does not provide manual triggers, so these nodes remain idle; their downstream nodes receive nothing from them. This also applies to the *osc_send* GUI preset. To send OSC from standard input without the GUI, use `mot osc_send host:port` instead.

`mot run` checks the flow first and lists any problems. Monitor output goes to standard output, prefixed with the node id. Node errors go to standard error. It stops on Ctrl+C or when every node has stopped, and exits with status 1 when a node failed. Relative Lua script paths are kept as written in the file. When a flow runs, in `mot run` or in `mot-gui`, they are looked up relative to the working directory, then to the folder of the flow file, then to the folder of the executable, where the release archives keep `scripts/`. Lua initialization has a two-second execution budget. A Lua script executing Lua instructions in an endless loop is interrupted when the flow stops, including during initialization. The execution hook cannot interrupt a blocking native function call. Reload validation runs in the background so it does not block the GUI.

The example below runs two flows at once: *MIDI In → Lua arpeggiator → MIDI Out* and *MIDI In → MIDI→OSC → OSC Send*, with a Monitor on the second MIDI input. It uses virtual MIDI ports, so it runs on macOS and Linux:

~~~~~~json
{
  "version": 1,
  "nodes": [
    { "id": 1, "kind": { "type": "MidiIn", "port": { "virtual": "mot arp in" } } },
    { "id": 2, "kind": { "type": "LuaProcessor", "script": "scripts/arpeggiator.lua" } },
    { "id": 3, "kind": { "type": "MidiOut", "port": { "virtual": "mot arp out" } } },
    { "id": 4, "kind": { "type": "MidiIn", "port": { "virtual": "mot osc in" } } },
    { "id": 5, "kind": { "type": "MidiToOsc", "address": "/midi" } },
    { "id": 6, "kind": { "type": "OscSend", "target": "127.0.0.1:1234" } },
    { "id": 7, "kind": { "type": "Monitor" } }
  ],
  "edges": [
    { "from": { "node": 1, "port": 0 }, "to": { "node": 2, "port": 0 } },
    { "from": { "node": 2, "port": 0 }, "to": { "node": 3, "port": 0 } },
    { "from": { "node": 4, "port": 0 }, "to": { "node": 5, "port": 0 } },
    { "from": { "node": 4, "port": 0 }, "to": { "node": 7, "port": 0 } },
    { "from": { "node": 5, "port": 0 }, "to": { "node": 6, "port": 0 } }
  ]
}
~~~~~~

MIDI ports are written as `{ "index": 0 }`, `{ "name": "IAC Driver Bus 1" }` or `{ "virtual": "name" }`. The GUI also saves a `pos` for each node; `mot run` ignores it. The same flow is in [`crates/mot-flow/tests/fixtures/acceptance.json`](crates/mot-flow/tests/fixtures/acceptance.json).

## Browser to OSC example

One of the ways to send OSC messages from a browser to a local network is by using the MIDI out capability of browsers and - using `mot` - translating MIDI to OSC an example can be seen below.

![mot browser to OSC](misc/browser_to_osc.webp "Browser to OSC")


## Credits

Joren Six @ IPEM, UGent


