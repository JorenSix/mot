-- A simple event-driven arpeggiator. Each incoming note-on advances the pattern.
-- A clock-driven arpeggiator needs a separate timing source.
local NOTE_ON = 0x90
local NOTE_OFF = 0x80
local channels = {}

function process_midi(message)
    if #message < 3 then return {message} end

    local status, note, velocity = message[1], message[2], message[3]
    local kind = status & 0xF0
    if kind ~= NOTE_ON and kind ~= NOTE_OFF then return {message} end

    local channel = status & 0x0F
    local state = channels[channel]
    if not state then
        state = {held = {}, played = {}, sounding = {}, index = 0}
        channels[channel] = state
    end

    if kind == NOTE_ON and velocity > 0 then
        state.held[note] = (state.held[note] or 0) + 1
        local notes = {}
        for held_note in pairs(state.held) do table.insert(notes, held_note) end
        table.sort(notes)
        state.index = (state.index % #notes) + 1
        local played = notes[state.index]
        state.played[note] = state.played[note] or {}
        table.insert(state.played[note], played)
        local already_sounding = state.sounding[played] ~= nil
        state.sounding[played] = (state.sounding[played] or 0) + 1
        if already_sounding then return {} end
        return {{status, played, velocity}}
    end

    local queue = state.played[note]
    if not queue or #queue == 0 then return {} end
    local played = table.remove(queue, 1)
    if #queue == 0 then state.played[note] = nil end
    state.held[note] = state.held[note] - 1
    if state.held[note] == 0 then state.held[note] = nil end
    if next(state.held) == nil then state.index = 0 end
    state.sounding[played] = state.sounding[played] - 1
    if state.sounding[played] == 0 then
        state.sounding[played] = nil
        return {{NOTE_OFF | channel, played, velocity}}
    end
    return {}
end

print("Arpeggiator loaded - advances when a note is pressed")
