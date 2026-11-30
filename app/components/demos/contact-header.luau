-- Ana's header in each state: online or offline, verified or not, and with
-- a safety number that changed. Check opens nothing here; it marks the
-- number checked.
local contact_header = use "contact-header"
local switch = use "switch"

type State = { online: boolean, verified: boolean, changed: boolean }

return mod<<State>> {
	init = function(previous)
		return previous or { online = true, verified = false, changed = true }
	end,

	update = function(state, msg)
		if msg == "online" then
			state.online = not state.online
		elseif msg == "verified" then
			state.verified = not state.verified
		elseif msg == "changed" then
			state.changed = not state.changed
		elseif msg == "safety" then
			state.changed = false
			state.verified = true
		end
	end,

	view = function(state)
		return ui.column {
			gap = "normal",
			width = 460,
			ui.row {
				gap = "large",
				switch { label = "Online", on = state.online, msg = "online", small = true },
				switch { label = "Verified", on = state.verified, msg = "verified", small = true },
				switch { label = "Number changed", on = state.changed, msg = "changed", small = true },
			},
			contact_header {
				name = "Ana Souza",
				online = state.online,
				detail = if state.online then nil else "Last seen 2 hours ago",
				verified = state.verified,
				changed = state.changed,
				safety = "safety",
				actions = {
					ui.button { icon = "user-plus", variant = "ghost", small = true, tooltip = "Invite" },
					ui.button { icon = "trash-2", variant = "ghost", small = true, tooltip = "Delete conversation" },
				},
			},
		}
	end,
}
