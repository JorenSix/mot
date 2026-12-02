-- Velocity filter - only pass through notes with velocity above a threshold
-- Useful for filtering out quiet notes or creating a velocity gate

local VELOCITY_THRESHOLD = 64  -- Only pass notes with velocity > 64

local NOTE_OFF = 0x80
local NOTE_ON = 0x90

local function get_message_type(status)
    return status & 0xF0
end

function process_midi(message)
    if #message == 0 then
        return {}  -- Return empty array to filter
    end
    
    local status = message[1]
    local msg_type = get_message_type(status)
    
    -- Note-off velocity is release velocity and must not be used as an attack gate.
    if msg_type == NOTE_ON and #message >= 3 and message[3] > 0
        and message[3] <= VELOCITY_THRESHOLD then
        return {}
    end

    -- Pass through the message in array format
    return {message}
end

print("Velocity filter loaded - threshold: " .. VELOCITY_THRESHOLD)
