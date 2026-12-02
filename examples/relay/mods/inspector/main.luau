-- Right-hand Contact Info inspector mod wrapping `contact-inspector`.

local contact_inspector = use "contact-inspector"

type State = {}

return mod<<State>> {
	init = function(previous)
		return previous or {}
	end,

	update = function(_state, _msg) end,

	view = function(_state, app)
		local relay = app.relay
		local active = if relay then relay.active else nil
		return contact_inspector {
			chat = active,
			close = { cmd = "toggle_drawer" },
			call_audio = { cmd = "start_call", kind = "audio" },
			call_video = { cmd = "start_call", kind = "video" },
			toggle_mute = { cmd = "toggle_mute_chat" },
			toggle_pin = { cmd = "toggle_pin_chat" },
			toggle_archive = { cmd = "toggle_archive_chat" },
			open_safety = { cmd = "open_modal", modal = "safety" },
			set_disappearing = "set_disappearing",
			toggle_receipts = { cmd = "toggle_read_receipts" },
			block = { cmd = "block_contact" },
			to = "provider:relay",
		}
	end,
}
