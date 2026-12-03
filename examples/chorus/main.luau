-- Chorus shell: unified title bar with Demo Mode Live Simulator popover and
-- global search pill, far-left workspace rail, channel/voice/DM sidebar,
-- main workspace pane (feed / call stage / activity / browser / search),
-- right slide-in drawer (thread / members / details), plus Profile Card and
-- People Picker modal overlays.

local dialog = use "dialog"
local backend_menu = use "backend-menu"
local people_picker = use "people-picker"
local profile_card = use "profile-card"
local switch = use "switch"

local MENUS: { { title: string, items: { any } } } = {
	{
		title = "File",
		items = {
			{ label = "Connect to ONCE Campfire…", msg = { cmd = "open_modal", modal = "campfire" }, to = "provider:chorus" },
			{ label = "Connect to IRC…", msg = { cmd = "open_modal", modal = "irc" }, to = "provider:chorus" },
			{ label = "Connect a Chat Server…", msg = { choose = true }, to = "backends" },
			{ label = "New Direct Message…", msg = { cmd = "open_picker", mode = "new-dm" }, to = "provider:chorus", shortcut = "secondary-n" },
			{ label = "Browse Channels", msg = { cmd = "set_view", view = "browser" }, to = "provider:chorus", shortcut = "secondary-b" },
			{ label = "Search Messages", msg = { cmd = "set_view", view = "search" }, to = "provider:chorus", shortcut = "secondary-k" },
		},
	},
	{
		title = "Demo",
		items = {
			{ label = "Simulate Incoming Message", msg = { cmd = "sim_message" }, to = "provider:chorus" },
			{ label = "Trigger @mention Notification", msg = { cmd = "sim_mention" }, to = "provider:chorus" },
			{ label = "Join Design Lounge Huddle", msg = { cmd = "sim_huddle" }, to = "provider:chorus" },
			{ label = "Reset Demo Data", msg = { cmd = "reset_demo" }, to = "provider:chorus" },
		},
	},
	{
		title = "View",
		items = {
			{ label = "Show or Hide Sidebar", msg = "toggle-sidebar", shortcut = "secondary-\\" },
			{ label = "Toggle Theme", command = "toggle-theme", shortcut = "secondary-shift-t" },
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
	sidebar: boolean,
	demo_open: boolean,
	profile_draft: string,
	picker_query: string,
	picker_selected: { string },
	picker_open: boolean,
	picker_hi: number,
	cf_url: string,
	cf_email: string,
	cf_password: string,
	cf_cookie: string,
	cf_use_cookie: boolean,
	room_name: string,
	room_private: boolean,
}

local function send_provider(payload: any): { { to: string, msg: any } }
	return { { to = "provider:chorus", msg = payload } }
end

local function can_connect_campfire(state: State): boolean
	return string.match(state.cf_url, "%S") ~= nil
		and (
			(state.cf_use_cookie and string.match(state.cf_cookie, "%S") ~= nil)
			or (not state.cf_use_cookie and string.match(state.cf_email, "%S") ~= nil and state.cf_password ~= "")
		)
end

local function submit_campfire(state: State): (State, { { to: string, msg: any } }?)
	if not can_connect_campfire(state) then
		return state, nil
	end
	local payload: { [string]: any } = {
		cmd = "connect_campfire",
		url = state.cf_url,
		email = state.cf_email,
	}
	if state.cf_use_cookie then
		payload.cookie = state.cf_cookie
	else
		payload.password = state.cf_password
	end
	state.cf_password = ""
	state.cf_cookie = ""
	return state, send_provider(payload)
end

local function submit_new_room(state: State): (State, { { to: string, msg: any } }?)
	local name = state.room_name
	local priv = state.room_private
	if string.match(name, "%S") == nil then
		return state, nil
	end
	state.room_name = ""
	state.room_private = false
	return state, send_provider({ cmd = "create_channel", name = name, private = priv })
end

local function demo_action(icon: string, label: string, sub: string, cmd: string): Element
	return ui.row {
		class = "ch-demo-action",
		align = "center",
		msg = { demo_cmd = cmd },
		ui.icon { name = icon :: any, size = "small", tone = "accent" },
		ui.column {
			grow = true,
			gap = "none",
			ui.text { label, size = "small", weight = "medium" },
			ui.text { sub, size = "small", tone = "muted" },
		},
	}
end

local function showcase_chip(label: string, preset: string, active: boolean): Element
	return ui.row {
		class = if active then "ch-demo-chip-active" else "ch-demo-chip",
		align = "center",
		msg = { showcase = preset },
		ui.text { label, size = "small", weight = if active then "semibold" else "normal" },
	}
end

local function connect_backend_view(cf: any): Element
	return ui.column {
		class = "ch-main",
		grow = true,
		align = "center",
		justify = "center",
		padding = "large",
		ui.column {
			class = "ch-connect-card",
			width = 480,
			ui.row {
				align = "center",
				gap = "normal",
				ui.icon { name = "messages-square", size = "title", tone = "accent" },
				ui.column {
					gap = "none",
					ui.text { "Connect a Chat Backend", size = "large", weight = "semibold" },
					ui.text { "Demo Mode is paused — sign in to a chat server, ONCE Campfire or IRC, or resume Demo Mode", size = "small", tone = "muted" },
				},
			},
			ui.text {
				"Chorus talks directly to any self-hosted basecamp/once-campfire server over its session cookie + ActionCable WebSocket protocol, to any IRC network, or runs locally in Demo Mode.",
				size = "small",
				tone = "muted",
			},
			ui.row {
				wrap = true,
				gap = "small",
				ui.button { "Connect a Chat Server…", icon = "messages-square", variant = "primary", msg = { choose = true }, to = "backends" },
				ui.button {
					"Connect to ONCE Campfire…",
					icon = "plug",
					msg = { open_campfire = true, url = cf and cf.url or "", email = cf and cf.email or "" },
				},
				ui.button { "Connect to IRC…", icon = "hash", msg = { cmd = "open_modal", modal = "irc" }, to = "provider:chorus" },
				ui.button {
					"Turn Demo Mode On",
					icon = "sparkles",
					msg = { cmd = "set_demo_mode", enabled = true },
					to = "provider:chorus",
				},
				ui.button {
					"Reset Seed Workspace",
					icon = "refresh-cw",
					msg = { cmd = "reset_demo" },
					to = "provider:chorus",
				},
			},
		},
	}
end

return mod<<State>> {
	window = {
		titlebar = "hidden",
		traffic_lights = { x = 16, y = 13 },
		size = { width = 1380, height = 880 },
	},

	about = {
		version = "0.1",
		description = "A Discord, Slack, and Teams hybrid team chat demo built on Moonframe's chat-ui components with an interactive Demo Mode.",
		website = "https://github.com/moonframehq/moonframe",
		copyright = "MIT licensed",
	},

	menus = MENUS,

	init = function(previous)
		return previous
			or {
				sidebar = true,
				demo_open = false,
				profile_draft = "",
				picker_query = "",
				picker_selected = {},
				picker_open = false,
				picker_hi = 1,
				cf_url = "",
				cf_email = "",
				cf_password = "",
				cf_cookie = "",
				cf_use_cookie = false,
				room_name = "",
				room_private = false,
			}
	end,

	update = function(state, msg)
		if msg == "toggle-sidebar" then
			state.sidebar = not state.sidebar
		elseif msg == "toggle-demo-menu" then
			state.demo_open = not state.demo_open
		elseif msg == "dismiss-demo-menu" then
			state.demo_open = false
		elseif msg == "reset-demo" then
			state.demo_open = false
			return state, send_provider({ cmd = "reset_demo" })
		elseif msg == "close-modal" then
			state.cf_password = ""
			state.cf_cookie = ""
			state.room_name = ""
			state.room_private = false
			return state, send_provider({ cmd = "close_modal" })
		elseif msg == "toggle-cf-cookie" then
			state.cf_use_cookie = not state.cf_use_cookie
		elseif msg == "toggle-room-private" then
			state.room_private = not state.room_private
		elseif msg == "submit-campfire" then
			return submit_campfire(state)
		elseif msg == "submit-new-room" then
			return submit_new_room(state)
		elseif msg == "close-profile" then
			state.profile_draft = ""
			return state, send_provider({ cmd = "close_profile" })
		elseif msg == "close-picker" then
			state.picker_query = ""
			state.picker_selected = {}
			state.picker_open = false
			return state, send_provider({ cmd = "close_picker" })
		elseif msg == "confirm-picker" then
			local chosen = state.picker_selected
			state.picker_query = ""
			state.picker_selected = {}
			state.picker_open = false
			return state, send_provider({ cmd = "confirm_picker", member_ids = chosen })
		elseif msg == "dismiss-picker-menu" then
			state.picker_open = false
		elseif type(msg) == "table" then
			if msg.open_campfire then
				state.demo_open = false
				if state.cf_url == "" and type(msg.url) == "string" and msg.url ~= "" then
					state.cf_url = msg.url
				end
				if state.cf_email == "" and type(msg.email) == "string" and msg.email ~= "" then
					state.cf_email = msg.email
				end
				return state, send_provider({ cmd = "open_modal", modal = "campfire" })
			elseif msg.open_new_room then
				state.demo_open = false
				state.room_name = ""
				state.room_private = false
				return state, send_provider({ cmd = "open_modal", modal = "new-room" })
			elseif msg.msg == "cf_url" then
				state.cf_url = tostring(msg.value or "")
			elseif msg.msg == "cf_email" then
				state.cf_email = tostring(msg.value or "")
			elseif msg.msg == "cf_password" then
				state.cf_password = tostring(msg.value or "")
			elseif msg.msg == "cf_cookie" then
				state.cf_cookie = tostring(msg.value or "")
			elseif msg.msg == "room_name" then
				state.room_name = tostring(msg.value or "")
			elseif msg.msg == "submit-cf-url" then
				if type(msg.value) == "string" then
					state.cf_url = msg.value
				end
				return submit_campfire(state)
			elseif msg.msg == "submit-cf-email" then
				if type(msg.value) == "string" then
					state.cf_email = msg.value
				end
				return submit_campfire(state)
			elseif msg.msg == "submit-cf-password" then
				if type(msg.value) == "string" then
					state.cf_password = msg.value
				end
				return submit_campfire(state)
			elseif msg.msg == "submit-cf-cookie" then
				if type(msg.value) == "string" then
					state.cf_cookie = msg.value
				end
				return submit_campfire(state)
			elseif msg.msg == "submit-campfire" then
				return submit_campfire(state)
			elseif msg.msg == "submit-new-room" then
				if type(msg.value) == "string" then
					state.room_name = msg.value
				end
				return submit_new_room(state)
			elseif msg.set_demo_mode ~= nil then
				return state, send_provider({ cmd = "set_demo_mode", enabled = msg.set_demo_mode == true })
			elseif msg.demo_cmd then
				state.demo_open = false
				return state, send_provider({ cmd = msg.demo_cmd })
			elseif msg.switch_backend then
				state.demo_open = false
				return state, send_provider({ cmd = "switch_backend", backend = msg.switch_backend })
			elseif msg.disconnect_campfire ~= nil then
				state.demo_open = false
				return state, send_provider({ cmd = "disconnect_campfire", forget = msg.disconnect_campfire == true })
			elseif msg.showcase then
				state.demo_open = false
				return state, send_provider({ cmd = "showcase", preset = msg.showcase })
			elseif msg.profile_draft ~= nil then
				state.profile_draft = tostring(msg.profile_draft)
			elseif msg.profile_send then
				local text = state.profile_draft
				state.profile_draft = ""
				return state, send_provider({ cmd = "quick_dm", member_id = tostring(msg.profile_send), text = text })
			elseif msg.picker_query ~= nil then
				state.picker_query = tostring(msg.picker_query)
				state.picker_open = true
				state.picker_hi = 1
				-- A large server lists only some members: search them all, and
				-- keep listing those picked, whose chips draw from the list.
				return state, send_provider({ cmd = "member_query", query = state.picker_query, keep = state.picker_selected })
			elseif msg.pick_person then
				local id = tostring(msg.pick_person)
				local exists = false
				for _, item in state.picker_selected do
					if item == id then
						exists = true
						break
					end
				end
				if not exists then
					table.insert(state.picker_selected, id)
				end
				state.picker_query = ""
				state.picker_open = false
				return state, send_provider({ cmd = "member_query", query = "", keep = state.picker_selected })
			elseif msg.remove_person then
				local target = tostring(msg.remove_person)
				local kept: { string } = {}
				for _, item in state.picker_selected do
					if item ~= target then
						table.insert(kept, item)
					end
				end
				state.picker_selected = kept
				return state, send_provider({ cmd = "member_query", query = state.picker_query, keep = kept })
			end
		end
	end,

	view = function(state, app)
		local chorus = app.chorus
		local window = app.window
		local mac = window.platform == "macos" and window.titlebar == "hidden" and not window.fullscreen
		local is_campfire = chorus ~= nil and chorus.backend == "campfire"
		local is_irc = chorus ~= nil and chorus.backend == "irc"
		local irc = if chorus then chorus.irc else nil
		-- A backend plugged in as a `chorus-<id>` provider (BACKENDS.md).
		local plugin: any = nil
		for _, b in (chorus and chorus.backends) or {} do
			if b.id == chorus.backend then
				plugin = b
			end
		end
		local is_plugin = plugin ~= nil
		local cf = if chorus then chorus.campfire else nil
		local caps = if chorus and chorus.capabilities then chorus.capabilities else {}
		local self_id = if chorus and chorus.self and chorus.self.id then chorus.self.id else "alex"
		local demo_on = not is_campfire and not is_irc and not is_plugin and (not chorus or chorus.demo_mode ~= false)
		local live = chorus ~= nil and chorus.rail ~= nil and chorus.rail.inbox ~= nil
		local workspace_active = demo_on or is_campfire or is_irc or is_plugin or live
		local ws_name = if chorus and chorus.workspace then chorus.workspace.name else "Moonframe HQ"
		local active_view = if chorus and chorus.view then chorus.view else "feed"
		local active_drawer = if chorus then chorus.drawer else nil

		local demo_popover_content: Element
		if is_irc then
			demo_popover_content = ui.mount { "irc", id = "menu", props = { part = "menu" } }
		elseif is_plugin then
			demo_popover_content = backend_menu { mode = "status", chorus = chorus }
		elseif is_campfire then
			local ws_live = cf ~= nil and cf.live_ws == true
			demo_popover_content = ui.column {
				width = 308,
				gap = "small",
				ui.row {
					align = "center",
					gap = "small",
					ui.icon { name = "server", size = "small", tone = "accent" },
					ui.column {
						grow = true,
						gap = "none",
						ui.text { if cf and cf.server_name then cf.server_name else "ONCE Campfire", weight = "semibold", truncate = true },
						ui.text {
							if ws_live then "ActionCable WebSocket live" else "HTTP synced · connecting WebSocket…",
							size = "small",
							tone = "muted",
						},
					},
				},
				ui.divider(),
				ui.text { "ONCE CAMPFIRE", class = "ch-demo-section" },
				demo_action("refresh-cw", "Sync sidebar & current room", "Fetches latest rooms and messages", "refresh_campfire"),
				ui.row {
					class = "ch-demo-action",
					align = "center",
					msg = { open_new_room = true },
					ui.icon { name = "plus", size = "small", tone = "accent" },
					ui.column {
						grow = true,
						gap = "none",
						ui.text { "Create Campfire room", size = "small", weight = "medium" },
						ui.text { "Add a new open or private room", size = "small", tone = "muted" },
					},
				},
				ui.row {
					class = "ch-demo-action",
					align = "center",
					msg = { open_campfire = true, url = cf and cf.url or "", email = cf and cf.email or "" },
					ui.icon { name = "plug", size = "small", tone = "accent" },
					ui.column {
						grow = true,
						gap = "none",
						ui.text { "Switch Campfire server…", size = "small", weight = "medium" },
						ui.text { if cf and cf.url then cf.url else "Change server or credentials", size = "small", tone = "muted", truncate = true },
					},
				},
				ui.divider(),
				ui.row {
					align = "center",
					justify = "between",
					ui.button { "Switch to Demo", icon = "sparkles", msg = { switch_backend = "demo" } },
					ui.button { "Sign Out", icon = "log-out", msg = { disconnect_campfire = true } },
				},
			}
		else
			demo_popover_content = ui.column {
				width = 308,
				gap = "small",
				ui.row {
					align = "center",
					ui.column {
						grow = true,
						gap = "none",
						ui.text { "Demo Mode", weight = "semibold" },
						ui.text { "Instant scripted workspace · Swappable provider", size = "small", tone = "muted" },
					},
					switch {
						on = demo_on,
						msg = { set_demo_mode = not demo_on },
					},
				},
				ui.divider(),
				ui.text { "CONNECT REAL SERVER", class = "ch-demo-section" },
				backend_menu { mode = "connect", chorus = chorus },
				ui.row {
					class = "ch-demo-action",
					align = "center",
					msg = { open_campfire = true, url = cf and cf.url or "", email = cf and cf.email or "" },
					ui.icon { name = "plug", size = "small", tone = "accent" },
					ui.column {
						grow = true,
						gap = "none",
						ui.text { "Connect to ONCE Campfire…", size = "small", weight = "medium" },
						ui.text { "Sign in to any self-hosted Campfire server", size = "small", tone = "muted" },
					},
				},
				ui.row {
					class = "ch-demo-action",
					align = "center",
					msg = { cmd = "open_modal", modal = "irc" },
					to = "provider:chorus",
					ui.icon { name = "hash", size = "small", tone = "accent" },
					ui.column {
						grow = true,
						gap = "none",
						ui.text { "Connect to IRC…", size = "small", weight = "medium" },
						ui.text { "IRCnet, Libera.Chat, OFTC, EFnet, or any network", size = "small", tone = "muted" },
					},
				},
				if cf and (cf.connected or cf.has_saved_session) and cf.url ~= ""
					then ui.row {
						class = "ch-demo-action",
						align = "center",
						msg = { switch_backend = "campfire" },
						ui.icon { name = "wifi", size = "small", tone = "accent" },
						ui.column {
							grow = true,
							gap = "none",
							ui.text { `Reconnect to {cf.server_name or cf.url}`, size = "small", weight = "medium", truncate = true },
							ui.text { "Resume saved Campfire session", size = "small", tone = "muted" },
						},
					}
					else nil,
				ui.divider(),
				ui.text { "SIMULATE LIVE EVENTS", class = "ch-demo-section" },
				demo_action("message-square", "Simulate incoming message & typing", "Triggers typing indicator, then posts reply", "sim_message"),
				demo_action("at-sign", "Trigger @mention notification", "Adds unread @alex-rivera ping to Activity", "sim_mention"),
				demo_action("headphones", "Start team huddle", "Opens Design Lounge stage with 5 people", "sim_huddle"),
				ui.divider(),
				ui.text { "JUMP TO SHOWCASE VIEW", class = "ch-demo-section" },
				ui.row {
					wrap = true,
					gap = "small",
					showcase_chip("Rich Feed", "rich-feed", active_view == "feed" and chorus and chorus.channel_id == "product-launch"),
					showcase_chip("Media & People", "media-people", active_view == "feed" and chorus and chorus.channel_id == "design-systems"),
					showcase_chip("Call Stage", "call-stage", active_view == "stage"),
					showcase_chip("Activity Inbox", "activity", active_view == "activity"),
					showcase_chip("Channel Browser", "browser", active_view == "browser"),
					showcase_chip("Search", "search", active_view == "search"),
				},
				ui.divider(),
				ui.row {
					align = "center",
					justify = "between",
					ui.button { "Toggle Light / Dark", icon = "sun", command = "toggle-theme" },
					ui.button { "Reset demo", icon = "refresh-cw", msg = "reset-demo" },
				},
			}
		end

		local irc_online = irc ~= nil and irc.status == "online"
		local pill_class = if is_irc then "ch-irc-pill"
			elseif is_plugin then "ch-plugin-pill"
			elseif is_campfire then "ch-cf-pill"
			elseif demo_on then "ch-demo-pill"
			else "ch-demo-pill-off"
		local dot_class = if is_irc then (if irc_online then "ch-irc-dot" else "ch-irc-dot-wait")
			elseif is_plugin then "ch-plugin-dot"
			elseif is_campfire then "ch-cf-dot"
			elseif demo_on then "ch-demo-dot"
			else "ch-demo-dot-off"
		local pill_label = if is_irc then `IRC · {if irc_online then irc.network else "Connecting…"}`
			elseif is_plugin then `{string.upper(plugin.title)} · {if plugin.live then "Live" else "Connecting"}`
			elseif is_campfire
			then (if cf and cf.live_ws then "CAMPFIRE · Live" else "CAMPFIRE · Connected")
			elseif demo_on then "DEMO MODE · Live Sim"
			else "DEMO PAUSED"

		local demo_pill = ui.popover {
			open = state.demo_open,
			dismiss = "dismiss-demo-menu",
			side = "bottom",
			align = "end",
			gap = 8,
			content = demo_popover_content,
			ui.row {
				class = pill_class,
				align = "center",
				msg = "toggle-demo-menu",
				tooltip = if is_irc then "IRC network controls"
					elseif is_plugin then `{plugin.title} account controls`
					elseif is_campfire then "ONCE Campfire server controls"
					else "Demo Mode & chat server switcher",
				ui.row { class = dot_class },
				ui.text { pill_label, size = "small", weight = "semibold" },
				ui.icon { name = "chevron-down", size = "small" },
			},
		}

		local titlebar = ui.row {
			class = "ch-titlebar",
			drag = true,
			height = 40,
			shrink = false,
			align = "center",
			gap = "small",
			ui.row { width = if mac then 78 else 10, shrink = false },
			ui.row {
				class = "ch-bar-btn",
				align = "center",
				tooltip = "Toggle sidebar (⌘\\)",
				msg = "toggle-sidebar",
				ui.icon { name = "panel-left", size = "small" },
			},
			ui.row {
				align = "center",
				gap = "small",
				ui.text { "Chorus", class = "ch-brand" },
				ui.text { "·", class = "ch-brand-sep" },
				ui.text { ws_name, class = "ch-brand-ws", truncate = true },
			},
			ui.spacer(),
			ui.row {
				class = "ch-search-pill",
				width = 320,
				align = "center",
				msg = { cmd = "set_view", view = "search" },
				to = "provider:chorus",
				tooltip = "Search messages, channels, files (⌘K)",
				ui.icon { name = "search", size = "small" },
				ui.text { "Search messages, files, channels…", size = "small", truncate = true },
				ui.spacer(),
				ui.row { class = "ch-kbd", ui.text { "⌘K", size = "small" } },
			},
			ui.spacer(),
			demo_pill,
			ui.row {
				class = "ch-bar-btn",
				align = "center",
				tooltip = "Switch Light / Dark theme",
				command = "toggle-theme",
				ui.icon { name = if app.dark then "sun" else "moon", size = "small" },
			},
		}

		-- Main center pane switches cleanly by active_view
		local center_content: Element
		if not workspace_active then
			center_content = connect_backend_view(cf)
		elseif active_view == "stage" and caps.voice ~= false then
			center_content = ui.mount "stage"
		elseif active_view == "activity" or active_view == "browser" or active_view == "search" then
			center_content = ui.mount "explore"
		else
			center_content = ui.mount "feed"
		end

		local show_drawer = workspace_active and active_drawer ~= nil and active_view == "feed"

		local workspace_body = ui.row {
			grow = true,
			gap = "none",
			ui.mount "rail",
			ui.column {
				grow = true,
				gap = "none",
				ui.hsplit {
					id = "chorus-layout",
					ui.pane {
						size = 248,
						min = 200,
						max = 340,
						fixed = true,
						visible = state.sidebar and workspace_active,
						ui.mount(if chorus and chorus.sidebar_mode == "inbox" then "inbox" else "sidebar"),
					},
					ui.pane {
						min = 420,
						center_content,
					},
					ui.pane {
						size = 320,
						min = 260,
						max = 440,
						fixed = true,
						visible = show_drawer,
						ui.mount "drawer",
					},
				},
			},
		}

		-- Floating Profile Card dialog when a member/author is clicked
		local profile_overlay: Element? = nil
		if chorus and chorus.profile then
			local p = chorus.profile
			profile_overlay = ui.overlay {
				open = true,
				backdrop = true,
				dismiss = "close-profile",
				place = "center",
				content = profile_card {
					name = p.name,
					handle = p.handle,
					pronouns = p.pronouns,
					title = p.title,
					department = p.department,
					bio = p.bio,
					avatar_color = p.avatar_color,
					color = p.color,
					badge = p.badge,
					badge_tone = p.badge_tone,
					status = p.status,
					status_emoji = p.emoji,
					status_text = p.status_text,
					local_time = p.local_time,
					location = p.location,
					email = p.email,
					banner = true,
					banner_color = p.banner_color,
					roles = p.roles,
					quick_message = p.id ~= self_id,
					input_id = "chorus-profile-dm",
					input_value = state.profile_draft,
					input_placeholder = `Message @{p.handle or p.name}…`,
					input_change = "profile_draft",
					input_submit = { profile_send = p.id },
					message_msg = if p.id ~= self_id then { profile_send = p.id } else nil,
					call_msg = if p.id ~= self_id and caps.voice ~= false then { demo_cmd = "sim_huddle" } else nil,
					bordered = false,
				},
			}
		end

		-- People Picker modal for New DM / Invite
		local picker_overlay: Element? = nil
		if chorus and chorus.picker_mode then
			local mode = chorus.picker_mode
			local title = if mode == "new-dm" then "New Direct Message"
				elseif mode == "invite-call" then "Invite to Huddle"
				else "Invite People to Channel"
			local all_members = chorus.members or {}
			local selected_people: { any } = {}
			local selected_set: { [string]: boolean } = {}
			for _, id in state.picker_selected do
				selected_set[id] = true
			end
			local suggestions: { any } = {}
			local q = string.lower(state.picker_query)
			for _, m in all_members do
				if m.id ~= self_id then
					local person = {
						id = m.id,
						name = m.name,
						handle = m.handle,
						role = m.title,
						avatar_color = m.avatar_color,
						status = m.status,
					}
					if selected_set[m.id] then
						table.insert(selected_people, person)
					end
					if q == "" or string.find(string.lower(m.name), q, 1, true) or string.find(string.lower(m.handle or ""), q, 1, true) then
						table.insert(suggestions, person)
					end
				end
			end
			picker_overlay = dialog {
				open = true,
				dismiss = "close-picker",
				title = title,
				subtitle = "Pick one person for a 1-on-1 DM or multiple for a group",
				icon = "user-plus",
				size = "medium",
				buttons = {
					{ label = "Cancel", msg = "close-picker" },
					{
						label = if mode == "new-dm" then "Start Conversation" else "Send Invites",
						msg = "confirm-picker",
						variant = "primary",
						disabled = #state.picker_selected == 0,
					},
				},
				people_picker {
					id = "chorus-people-picker",
					label = "To",
					selected = selected_people,
					value = state.picker_query,
					placeholder = "Search teammates by name or @handle…",
					change = "picker_query",
					open = state.picker_open or #suggestions > 0,
					suggestions = suggestions,
					highlighted = state.picker_hi,
					pick = "pick_person",
					remove = "remove_person",
					dismiss = "dismiss-picker-menu",
					max = 6,
					focus = true,
					grow = true,
				},
			}
		end

		-- Connect to ONCE Campfire modal dialog
		local campfire_overlay: Element? = nil
		if chorus and chorus.modal == "campfire" then
			local can_connect = can_connect_campfire(state)
			campfire_overlay = dialog {
				open = true,
				dismiss = "close-modal",
				title = "Connect to ONCE Campfire",
				subtitle = "Sign in to any unmodified basecamp/once-campfire server",
				icon = "plug",
				size = "medium",
				buttons = {
					{ label = "Cancel", msg = "close-modal" },
					{
						label = "Connect",
						msg = "submit-campfire",
						variant = "primary",
						disabled = not can_connect,
					},
				},
				ui.column {
					gap = "normal",
					if cf and cf.error and cf.error ~= ""
						then ui.row {
							class = "ch-cf-error",
							align = "center",
							gap = "small",
							ui.text { cf.error, size = "small" },
						}
						else nil,
					ui.column {
						gap = "small",
						ui.text { "Server URL", class = "ch-field-label" },
						ui.input {
							id = "chorus-cf-url",
							value = state.cf_url,
							placeholder = "https://chat.example.com",
							change = "cf_url",
							submit = "submit-cf-url",
							focus = true,
						},
					},
					ui.row {
						align = "center",
						justify = "between",
						ui.text { "Authenticate with session_token cookie instead", size = "small", tone = "muted" },
						switch {
							on = state.cf_use_cookie,
							msg = "toggle-cf-cookie",
						},
					},
					if state.cf_use_cookie
						then ui.column {
							gap = "small",
							ui.text { "session_token Cookie", class = "ch-field-label" },
							ui.input {
								id = "chorus-cf-cookie",
								value = state.cf_cookie,
								placeholder = "Paste signed session_token cookie value…",
								change = "cf_cookie",
								submit = "submit-cf-cookie",
								secret = true,
							},
						}
						else ui.column {
							gap = "normal",
							ui.column {
								gap = "small",
								ui.text { "Email Address", class = "ch-field-label" },
								ui.input {
									id = "chorus-cf-email",
									value = state.cf_email,
									placeholder = "you@example.com",
									change = "cf_email",
									submit = "submit-cf-email",
								},
							},
							ui.column {
								gap = "small",
								ui.text { "Password", class = "ch-field-label" },
								ui.input {
									id = "chorus-cf-password",
									value = state.cf_password,
									placeholder = "Your Campfire password",
									change = "cf_password",
									submit = "submit-cf-password",
									secret = true,
								},
							},
						},
					ui.text {
						"Passwords are never written to disk; only the server URL, email, and signed session cookie are saved locally (mode 0600).",
						size = "small",
						tone = "muted",
					},
				},
			}
		end

		-- Create Campfire Room modal dialog
		local room_overlay: Element? = nil
		if chorus and chorus.modal == "new-room" then
			room_overlay = dialog {
				open = true,
				dismiss = "close-modal",
				title = if is_irc then "Join IRC Channel"
					elseif is_plugin then `Create {plugin.title} Room`
					else "Create Campfire Room",
				subtitle = if is_irc then "Joins the channel, creating it when nobody is there yet"
					elseif is_plugin then `A new public or private room on {plugin.server_name}`
					else "Adds a new open or private room on your connected ONCE Campfire server",
				icon = "plus",
				size = "small",
				buttons = {
					{ label = "Cancel", msg = "close-modal" },
					{
						label = if is_irc then "Join" else "Create Room",
						msg = "submit-new-room",
						variant = "primary",
						disabled = string.match(state.room_name, "%S") == nil,
					},
				},
				ui.column {
					gap = "normal",
					ui.column {
						gap = "small",
						ui.text { "Room Name", class = "ch-field-label" },
						ui.input {
							id = "chorus-new-room-name",
							value = state.room_name,
							placeholder = if is_irc then "e.g. #moonframe" else "e.g. launch-week",
							change = "room_name",
							submit = "submit-new-room",
							focus = true,
						},
					},
					if is_irc then nil else ui.row {
						align = "center",
						justify = "between",
						ui.column {
							gap = "none",
							ui.text { "Private room", size = "small", weight = "medium" },
							ui.text { "Closed room visible only to invited members", size = "small", tone = "muted" },
						},
						switch {
							on = state.room_private,
							msg = "toggle-room-private",
						},
					},
				},
			}
		end

		-- Subtle floating toast for simulated live events
		local toast_el: Element? = nil
		if chorus and chorus.toast then
			toast_el = ui.row {
				class = "ch-toast",
				float = { at = "top-right", inset = 52 },
				align = "center",
				ui.icon { name = "sparkles", size = "small", tone = "accent" },
				ui.text { chorus.toast.text, size = "small", weight = "medium" },
				ui.row {
					class = "ch-bar-btn",
					msg = { cmd = "dismiss_toast" },
					to = "provider:chorus",
					ui.icon { name = "close", size = "small" },
				},
			}
		end

		return ui.column {
			grow = true,
			gap = "none",
			titlebar,
			workspace_body,
			profile_overlay,
			picker_overlay,
			campfire_overlay,
			room_overlay,
			ui.mount "irc",
			ui.mount "backends",
			toast_el,
			ui.row {
				class = "feedback-corner",
				float = { at = "bottom-right", inset = 16 },
				ui.mount "feedback",
			},
		}
	end,
}
