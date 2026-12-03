-- Unknown-sender message request bar: accept, delete, or block and reset.
local message_request_bar = use "message-request-bar"

type State = { choice: string? }

return mod<<State>> {
	init = function(previous)
		return previous or { choice = nil }
	end,

	update = function(state, msg)
		if msg == "reset" then
			state.choice = nil
		elseif type(msg) == "string" then
			state.choice = msg
		end
	end,

	view = function(state)
		return ui.column {
			gap = "normal",
			width = 460,
			if state.choice
				then ui.row {
					align = "center",
					gap = "small",
					ui.text { `Action chosen: {state.choice}`, tone = "muted" },
					ui.button { "Reset", small = true, variant = "outline", msg = "reset" },
				}
				else message_request_bar {
					name = "Mateo Ruiz",
					accept = "accepted",
					block = "blocked",
					delete = "deleted",
				},
		}
	end,
}
