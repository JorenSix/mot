-- Velocity filter - only pass through notes with velocity above a threshold
-- Useful for filtering out quiet notes or creating a velocity gate

local VELOCITY_THRESHOLD = 64  -- Only pass notes with velocity > 64

local NOTE_OFF = 0x80
local NOTE_ON = 0x90

-- Track attacks per channel and note, in arrival order.
local notes = {}

local function get_message_type(status)
    return status & 0xF0
end

function process_midi(message)
    if #message == 0 then
        return {}  -- Return empty array to filter
    end
    
    local status = message[1]
    local msg_type = get_message_type(status)
    
    if #message >= 3 and (msg_type == NOTE_ON or msg_type == NOTE_OFF) then
        local channel = status & 0x0F
        local note = message[2]
        notes[channel] = notes[channel] or {}
        local state = notes[channel][note]
        if msg_type == NOTE_ON and message[3] > 0 then
            if not state then
                state = {attacks = {}, sounding = 0}
                notes[channel][note] = state
            end
            local accepted = message[3] > VELOCITY_THRESHOLD
            table.insert(state.attacks, accepted)
            if not accepted then return {} end
            state.sounding = state.sounding + 1
            if state.sounding > 1 then return {} end
            return {message}
        end
        if not state or #state.attacks == 0 then return {message} end
        local accepted = table.remove(state.attacks, 1)
        if accepted then state.sounding = state.sounding - 1 end
        if #state.attacks == 0 then notes[channel][note] = nil end
        if accepted and state.sounding == 0 then return {message} end
        return {}
    end

    -- Pass through the message in array format
    return {message}
end

print("Velocity filter loaded - threshold: " .. VELOCITY_THRESHOLD)
