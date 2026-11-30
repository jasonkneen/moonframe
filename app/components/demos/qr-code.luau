-- Type a text and watch the code grow a version at a time; the level
-- trades room for how much of it can be damaged and still read.
local qr_code = use "qr-code"
local segmented = use "segmented"

type State = { text: string, level: string }

return mod<<State>> {
	init = function(previous)
		return previous or { text = "https://moonframe.dev", level = "M" }
	end,

	update = function(state, msg)
		if typeof(msg) == "table" and msg.msg == "text" then
			state.text = msg.value
		elseif typeof(msg) == "table" and msg.select then
			state.level = msg.select
		end
	end,

	view = function(state)
		return ui.column {
			gap = "normal",
			width = 320,
			ui.input { id = "qr-text", value = state.text, change = "text", placeholder = "Text or link" },
			segmented {
				selected = state.level,
				small = true,
				options = {
					{ id = "L", label = "L · 7%" },
					{ id = "M", label = "M · 15%" },
					{ id = "Q", label = "Q · 25%" },
					{ id = "H", label = "H · 30%" },
				},
			},
			ui.text { `{#state.text} bytes`, size = "small", tone = "muted" },
			qr_code { text = state.text, level = state.level, size = 220 },
		}
	end,
}
