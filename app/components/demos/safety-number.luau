-- The safety number with Ana. Mark it verified and clear it again; the
-- switch shows what a changed number looks like.
local safety_number = use "safety-number"
local switch = use "switch"

type State = { verified: boolean, changed: boolean }

local NUMBER = "37291 04412 88310 57261 19034 66120 48821 90357 21146 73302 55019 84467"

return mod<<State>> {
	init = function(previous)
		return previous or { verified = false, changed = false }
	end,

	update = function(state, msg)
		if msg == "verify" then
			state.verified, state.changed = true, false
		elseif msg == "unverify" then
			state.verified = false
		elseif msg == "changed" then
			state.changed = not state.changed
			if state.changed then
				state.verified = false
			end
		end
	end,

	view = function(state)
		return ui.column {
			gap = "normal",
			width = 520,
			switch { label = "Number changed", on = state.changed, msg = "changed", small = true },
			safety_number {
				name = "Ana",
				number = NUMBER,
				verified = state.verified,
				changed = state.changed,
				verify = "verify",
				unverify = "unverify",
				scan = "scan",
			},
		}
	end,
}
