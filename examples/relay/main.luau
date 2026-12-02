-- Relay's shell: a private 1-to-1 messaging desktop app (Signal / Telegram /
-- iMessage style) built on Moonframe's `messaging` and `chat-ui` packs.

local call_pip = use "call-pip"
local invite_card = use "invite-card"
local safety_number = use "safety-number"

local MENUS: { { title: string, items: { any } } } = {
	{
		title = "File",
		items = {
			{ label = "Invite a Contact (QR)…", msg = { cmd = "open_modal", modal = "invite" }, to = "provider:relay", shortcut = "secondary-n" },
			{ label = "Verify Safety Number…", msg = { cmd = "open_modal", modal = "safety" }, to = "provider:relay" },
		},
	},
	{
		title = "Demo",
		items = {
			{ label = "Simulate Incoming Reply", msg = { cmd = "sim_reply" }, to = "provider:relay" },
			{ label = "Trigger Safety Number Change", msg = { cmd = "sim_key_change" }, to = "provider:relay" },
			{ label = "Simulate Video Call", msg = { cmd = "sim_call" }, to = "provider:relay" },
			{ label = "Reset Demo Data", msg = { cmd = "reset_demo" }, to = "provider:relay" },
		},
	},
	{
		title = "View",
		items = {
			{ label = "Toggle Contact Info", msg = { cmd = "toggle_drawer" }, to = "provider:relay", shortcut = "secondary-i" },
			{ label = "Signal Layout (2-Pane)", msg = { cmd = "set_layout", layout = "signal" }, to = "provider:relay" },
			{ label = "Telegram Layout (Folder Rail)", msg = { cmd = "set_layout", layout = "telegram" }, to = "provider:relay" },
		},
	},
	{
		title = "Window",
		items = {
			{ label = "Minimize", command = "minimize", shortcut = "secondary-m" },
			{ label = "Zoom", command = "maximize" },
		},
	},
}

type State = {
	demo_menu: boolean,
}

local function rail_item(icon: string, label: string, active: boolean, filter_id: string, badge: number?): Element
	return ui.column {
		class = "rl-rail-item",
		width = 52,
		align = "center",
		selected = active,
		msg = { cmd = "set_filter", filter = filter_id },
		to = "provider:relay",
		ui.icon { name = icon :: any, size = "normal" },
		ui.text { label, size = "small", truncate = true },
		badge and badge > 0 and ui.badge { tostring(badge), tone = "accent" },
	}
end

return mod<<State>> {
	window = {
		titlebar = "hidden",
		traffic_lights = { x = 16, y = 13 },
		size = { width = 1220, height = 800 },
	},

	about = {
		version = "0.1",
		description = "A private 1-to-1 messaging demo app for Moonframe built on the messaging and chat-ui component packs.",
		website = "https://github.com/moonframehq/moonframe",
		copyright = "MIT licensed",
	},

	menus = MENUS,

	init = function(previous)
		return previous or { demo_menu = false }
	end,

	update = function(state, msg)
		if msg == "toggle-demo" then
			state.demo_menu = not state.demo_menu
		elseif msg == "dismiss-demo" then
			state.demo_menu = false
		elseif type(msg) == "table" and msg.sim then
			state.demo_menu = false
			return state, { { to = "provider:relay", msg = { cmd = msg.sim } } }
		end
	end,

	view = function(state, app)
		local relay = app.relay
		local win = app.window
		local mac = win.platform == "macos" and win.titlebar == "hidden" and not win.fullscreen
		local active = if relay then relay.active else nil
		local layout = if relay and relay.layout then relay.layout else "signal"
		local drawer_open = if relay then relay.drawer_open == true else true
		local modal = if relay then relay.modal else nil
		local call = if relay then relay.call else nil
		local invite = if relay then relay.invite else nil
		local active_filter = if relay and relay.filter then relay.filter else "all"
		local unread_total = if relay and relay.unread_total then relay.unread_total else 0
		local req_count = if relay and relay.request_count then relay.request_count else 0

		local demo_popover = ui.popover {
			open = state.demo_menu,
			dismiss = "dismiss-demo",
			side = "bottom",
			align = "end",
			gap = 6,
			width = 270,
			content = ui.column {
				gap = "small",
				ui.text { "DEMO SIMULATOR", class = "rl-demo-section" },
				ui.row {
					class = "rl-demo-action",
					align = "center",
					msg = { sim = "sim_reply" },
					ui.icon { name = "message-square", size = "small", tone = "accent" },
					ui.text { "Simulate typing + reply", size = "small" },
				},
				ui.row {
					class = "rl-demo-action",
					align = "center",
					msg = { sim = "sim_key_change" },
					ui.icon { name = "triangle-alert", size = "small", tone = "warning" },
					ui.text { "Trigger safety number change", size = "small" },
				},
				ui.row {
					class = "rl-demo-action",
					align = "center",
					msg = { sim = "sim_call" },
					ui.icon { name = "video", size = "small", tone = "success" },
					ui.text { "Start 1-to-1 video call PiP", size = "small" },
				},
				ui.divider(),
				ui.row {
					class = "rl-demo-action",
					align = "center",
					msg = { sim = "reset_demo" },
					ui.icon { name = "rotate-ccw", size = "small", tone = "muted" },
					ui.text { "Reset demo conversations", size = "small", tone = "muted" },
				},
			},
			ui.row {
				class = "rl-demo-pill",
				align = "center",
				msg = "toggle-demo",
				ui.row { class = "rl-demo-dot" },
				ui.text { "Demo Sim", size = "small", weight = "medium" },
			},
		}

		local titlebar = ui.row {
			class = "rl-titlebar",
			drag = true,
			height = 42,
			shrink = false,
			align = "center",
			gap = "small",
			ui.row { width = if mac then 80 else 12, shrink = false },
			ui.icon { name = "lock", size = "small", tone = "accent" },
			ui.text { "Relay", class = "rl-brand" },
			ui.text { "· Private 1-to-1", class = "rl-brand-sub" },
			ui.spacer(),
			ui.row {
				gap = "small",
				align = "center",
				ui.row {
					class = "rl-bar-btn",
					align = "center",
					selected = layout == "signal",
					tooltip = "Signal-style 2-pane layout",
					msg = { cmd = "set_layout", layout = "signal" },
					to = "provider:relay",
					ui.text { "Signal", size = "small" },
				},
				ui.row {
					class = "rl-bar-btn",
					align = "center",
					selected = layout == "telegram",
					tooltip = "Telegram-style folder rail layout",
					msg = { cmd = "set_layout", layout = "telegram" },
					to = "provider:relay",
					ui.text { "Telegram", size = "small" },
				},
				ui.row {
					class = "rl-bar-btn",
					align = "center",
					tooltip = "Invite a contact via QR code",
					msg = { cmd = "open_modal", modal = "invite" },
					to = "provider:relay",
					ui.icon { name = "user-plus", size = "small" },
					ui.text { "Invite", size = "small" },
				},
				demo_popover,
				ui.row {
					class = "rl-bar-btn",
					align = "center",
					selected = drawer_open,
					tooltip = "Toggle Contact Info drawer",
					msg = { cmd = "toggle_drawer" },
					to = "provider:relay",
					ui.icon { name = "panel-right", size = "small" },
				},
			},
		}

		local folder_rail = if layout == "telegram"
			then ui.column {
				class = "rl-rail",
				width = 64,
				shrink = false,
				align = "center",
				rail_item("message-square", "All", active_filter == "all", "all", unread_total),
				rail_item("bell", "Unread", active_filter == "unread", "unread", nil),
				rail_item("pin", "Pinned", active_filter == "pinned", "pinned", nil),
				rail_item("shield", "Reqs", active_filter == "requests", "requests", req_count),
			}
			else nil

		local workspace = ui.row {
			grow = true,
			gap = "none",
			folder_rail,
			ui.hsplit {
				id = "relay-split",
				ui.pane { size = 300, min = 240, max = 380, fixed = true, ui.mount "sidebar" },
				ui.pane { min = 420, ui.mount "thread" },
				ui.pane { size = 290, min = 250, max = 360, fixed = true, visible = drawer_open, ui.mount "inspector" },
			},
		}

		local safety_modal = if modal == "safety" and active
			then ui.overlay {
				open = true,
				dismiss = { cmd = "close_modal" },
				to = "provider:relay",
				backdrop = true,
				width = 460,
				content = ui.column {
					gap = "small",
					style = { padding = 14 },
					safety_number {
						name = active.name,
						number = active.safety_number or "",
						verified = active.verified == true,
						changed = active.key_changed == true,
						verify = { cmd = "verify_safety" },
						unverify = { cmd = "unverify_safety" },
						to = "provider:relay",
					},
					ui.row {
						justify = "end",
						ui.button { "Done", small = true, variant = "primary", msg = { cmd = "close_modal" }, to = "provider:relay" },
					},
				},
			}
			else nil

		local invite_modal = if modal == "invite" and invite
			then ui.overlay {
				open = true,
				dismiss = { cmd = "close_modal" },
				to = "provider:relay",
				backdrop = true,
				width = 360,
				content = ui.column {
					gap = "small",
					align = "center",
					style = { padding = 14 },
					invite_card {
						link = invite.link,
						seconds = invite.seconds,
						total = invite.total,
						copied = invite.copied == true,
						copy = { cmd = "copy_invite" },
						renew = { cmd = "renew_invite" },
						to = "provider:relay",
					},
					ui.row {
						justify = "end",
						style = { width = 320 },
						ui.button { "Close", small = true, variant = "outline", msg = { cmd = "close_modal" }, to = "provider:relay" },
					},
				},
			}
			else nil

		local floating_call = if call
			then ui.row {
				float = { top = 56, right = if drawer_open then 308 else 18 },
				call_pip {
					name = call.name,
					color = call.color,
					kind = call.kind,
					seconds = call.seconds,
					muted = call.muted,
					camera = call.camera,
					toggle_mute = { cmd = "toggle_call_mute" },
					toggle_camera = { cmd = "toggle_call_cam" },
					hangup = { cmd = "end_call" },
					to = "provider:relay",
				},
			}
			else nil

		return ui.column {
			grow = true,
			gap = "none",
			titlebar,
			workspace,
			safety_modal,
			invite_modal,
			floating_call,
			ui.row {
				class = "feedback-corner",
				float = { at = "bottom-right", inset = 20 },
				ui.mount "feedback",
			},
		}
	end,
}
