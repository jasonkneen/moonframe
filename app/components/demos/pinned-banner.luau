-- Interactive pinned-message banner: click to jump, or unpin and restore it.
local pinned_banner = use "pinned-banner"

type State = { pinned: boolean, jumped: number }

return mod<<State>> {
	init = function(previous)
		return previous or { pinned = true, jumped = 0 }
	end,

	update = function(state, msg)
		if msg == "jump" then
			state.jumped += 1
		elseif msg == "unpin" then
			state.pinned = false
		elseif msg == "restore" then
			state.pinned = true
		end
	end,

	view = function(state)
		return ui.column {
			gap = "normal",
			width = 460,
			if state.pinned
				then pinned_banner {
					sender = "Ana Souza",
					text = "Train tickets & gate code: 4819# — platform 4 at 9:10 AM.",
					jump = "jump",
					unpin = "unpin",
				}
				else ui.button { "Restore pinned banner", icon = "pin", small = true, msg = "restore" },
			state.jumped > 0 and ui.text { `Jumped to pinned message ({state.jumped}×)`, size = "small", tone = "muted" },
		}
	end,
}
