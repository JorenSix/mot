# Lua MIDI processor

The `midi_processor` command passes incoming MIDI messages through a Lua 5.4 script and sends the results to a MIDI output. Run these examples from the repository root:

```sh
cargo build --locked --release
./target/release/mot midi_processor -l
./target/release/mot midi_processor --script scripts/passthrough.lua -v 0 1
```

Choose the indices shown by `-l`. Both indices are positional and default to 0. Index `6666` creates a virtual port on Unix only. The script option is required except when listing devices.

```text
mot midi_processor [OPTIONS] [midi_input_index] [midi_output_index]

Options:
  -s, --script <script>  Path to the Lua script
  -v                     Print each input and output message
  -l                     List MIDI input and output ports
```

Press Enter in an interactive terminal or Ctrl+C to stop the processor.

## Script contract

A script must define `process_midi(message)`. It receives a one-based table containing the complete MIDI message as bytes. Messages have varying lengths, so check the length before accessing data bytes. For channel voice messages, the high nibble of the first byte identifies the message type and the low nibble identifies the channel. System messages have different status semantics.

Return one of the following:

- `nil` or `{}` to filter the message.
- A dense byte table such as `{0x90, 60, 100}` or the original `message` to send one message.
- A dense array of byte tables such as `{{0x90, 60, 100}, {0x90, 64, 100}}` to send multiple messages in order.

Tables use consecutive integer keys starting at 1. Output bytes must be integers in the range 0–255. Invalid results and script errors are reported and that input produces no output.

```lua
function process_midi(message)
    return message
end
```

## Examples

```sh
./target/release/mot midi_processor --script scripts/passthrough.lua 0 1
./target/release/mot midi_processor --script scripts/example_processor.lua -v 0 1
./target/release/mot midi_processor --script scripts/velocity_filter.lua 0 1
./target/release/mot midi_processor --script scripts/channel_router.lua 0 1
./target/release/mot midi_processor --script scripts/chord_generator.lua 0 1
```

On Unix, use `6666` as either positional index to create a virtual input or output. The included arpeggiator advances on incoming note-on events. It does not use a clock.

For custom scripts, use Lua 5.4 syntax. Ensure generated note-on messages receive matching note-offs, including note-on messages with zero velocity, and preserve system messages when filtering channels.

## Troubleshooting

- Run `mot midi_processor -l` and select the intended input and output indices.
- Check the script path relative to the current working directory and ensure it defines `process_midi`.
- Use `-v` to inspect input and output. Script errors are printed to standard error.
- Keep the callback fast to avoid delaying incoming MIDI.
