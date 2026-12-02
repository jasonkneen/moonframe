-- Voice note recording strip: step the timer, cancel, or send a voice clip.
local voice_recorder = use "voice-recorder"

type State = { seconds: number, status: string? }

return mod<<State>> {
	init = function(previous)
		return previous or { seconds = 14, status = nil }
	end,

	update = function(state, msg)
		if msg == "step" then
			state.seconds += 3
			state.status = nil
		elseif msg == "cancel" then
			state.seconds = 0
			state.status = "Recording cancelled"
		elseif msg == "send" then
			state.status = `Sent {state.seconds}s voice note`
			state.seconds = 0
		end
	end,

	view = function(state)
		return ui.column {
			gap = "normal",
			width = 440,
			voice_recorder {
				seconds = state.seconds,
				cancel = "cancel",
				send = "send",
			},
			ui.row {
				align = "center",
				gap = "small",
				ui.button { "+3s", small = true, variant = "outline", msg = "step" },
				state.status and ui.text { state.status, size = "small", tone = "muted" },
			},
		}
	end,
}
