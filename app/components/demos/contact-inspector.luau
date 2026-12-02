-- Interactive Contact Inspector drawer: toggle mute, pin, disappearing timer, and read receipts.
local contact_inspector = use "contact-inspector"

type State = { muted: boolean, pinned: boolean, verified: boolean, disappearing: string, receipts: boolean }

return mod<<State>> {
	init = function(previous)
		return previous or { muted = false, pinned = true, verified = true, disappearing = "24h", receipts = true }
	end,

	update = function(state, msg)
		if msg == "mute" then
			state.muted = not state.muted
		elseif msg == "pin" then
			state.pinned = not state.pinned
		elseif msg == "safety" then
			state.verified = not state.verified
		elseif msg == "receipts" then
			state.receipts = not state.receipts
		elseif type(msg) == "table" and msg.cmd == "set_disappearing" and msg.value then
			state.disappearing = tostring(msg.value)
		end
	end,

	view = function(state)
		return ui.column {
			width = 300,
			height = 560,
			contact_inspector {
				chat = {
					id = "ana",
					name = "Ana Souza",
					handle = "@ana.souza",
					phone = "+41 79 412 88 01",
					bio = "Product designer in Zurich.",
					color = "#3b82f6",
					verified = state.verified,
					muted = state.muted,
					pinned = state.pinned,
					disappearing = state.disappearing,
					read_receipts = state.receipts,
					groups_in_common = { "Weekend Cabin", "Zurich Cycling" },
					messages = {
						{ id = "1", media = { {}, {} } },
						{ id = "2", audio = {} },
						{ id = "3", location = {} },
					},
				},
				toggle_mute = "mute",
				toggle_pin = "pin",
				open_safety = "safety",
				set_disappearing = "set_disappearing",
				toggle_receipts = "receipts",
			},
		}
	end,
}
