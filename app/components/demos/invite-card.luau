-- An invite that lasts ten minutes. A view has no clock, so drag the time
-- left; at zero it expires, and New link starts another.
local invite_card = use "invite-card"
local slider = use "slider"

type State = { seconds: number, copied: boolean, serial: number }

local CODES = { "7Q2K-M4XD-91PF", "B8RZ-2WQN-T6HC", "J3VE-K9LA-5MUY" }

return mod<<State>> {
	init = function(previous)
		return previous or { seconds = 245, copied = false, serial = 1 }
	end,

	update = function(state, msg)
		if msg == "copy" then
			state.copied = true
		elseif msg == "renew" then
			state.seconds = 600
			state.copied = false
			state.serial = state.serial % #CODES + 1
		elseif typeof(msg) == "table" and msg.msg == "time" then
			state.seconds = msg.value
		end
	end,

	view = function(state)
		return ui.column {
			gap = "normal",
			slider { label = "Seconds left", value = state.seconds, min = 0, max = 600, step = 5, change = "time", unit = " s" },
			invite_card {
				link = `https://moonmail.app/invite/{CODES[state.serial]}`,
				seconds = state.seconds,
				total = 600,
				copied = state.copied,
				copy = "copy",
				renew = "renew",
			},
		}
	end,
}
