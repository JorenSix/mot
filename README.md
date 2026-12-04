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

## Install MIDI and OSC Tools mot

Prebuilt binaries are published on the [releases page](https://github.com/JorenSix/mot/releases). Each archive contains the `mot` executable, the example Lua processor scripts, README and license:

* `mot-linux-x86_64.tar.gz`, `mot-linux-aarch64.tar.gz`, `mot-linux-armv7.tar.gz` (32-bit Raspberry Pi OS). These need ALSA (`libasound2`).
* `mot-macos-aarch64.tar.gz` (Apple Silicon), `mot-macos-x86_64.tar.gz` (Intel)
* `mot-windows-x86_64.zip`, `mot-windows-aarch64.zip`

Building from source requires [Rust and Cargo](https://www.rust-lang.org/tools/install) 1.100.1 or later and a C compiler for bundled Lua 5.4. On Debian or Ubuntu, install `build-essential libasound2-dev pkg-config` first.

~~~~~~
git clone --depth 1 https://github.com/JorenSix/mot.git
cd mot
cargo build --locked --release
cargo install --locked --path .
mot -h
~~~~~~

These commands assume that `~/.cargo/bin` is present in the users `$PATH`. Alternatively you can copy mot to a directory more likely to be in the path:

~~~~~~
git clone --depth 1 https://github.com/JorenSix/mot.git
cd mot
cargo build --locked --release
sudo cp target/release/mot /usr/local/bin
~~~~~~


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



## Browser to OSC example

One of the ways to send OSC messages from a browser to a local network is by using the MIDI out capability of browsers and - using `mot` - translating MIDI to OSC an example can be seen below.

![mot browser to OSC](misc/browser_to_osc.webp "Browser to OSC")


## Credits

Joren Six @ IPEM, UGent


