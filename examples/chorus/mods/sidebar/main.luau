-- Left navigation sidebar: workspace header, collapsible channel groups
-- (Starred, Channels, Voice & Huddles, Direct Messages), persistent docked
-- Huddle Bar when connected, and bottom Self Dock with Status Editor popover.

local channel_row = use "channel-row"
local dm_row = use "dm-row"
local huddle_bar = use "huddle-bar"
local icon_button = use "icon-button"
local self_dock = use "self-dock"
local status_editor = use "status-editor"
local voice_channel_item = use "voice-channel-item"

type State = {
	collapsed: { [string]: boolean },
	status_open: boolean,
	emoji_open: boolean,
	emoji_query: string,
	draft_status: string?,
	draft_emoji: string?,
	draft_text: string?,
	draft_expires: string?,
}

local function section_header(label: string, id: string, collapsed: boolean, action: Element?): Element
	return ui.row {
		class = "ch-sidebar-section",
		align = "center",
		gap = "small",
		ui.row {
			grow = true,
			align = "center",
			gap = "small",
			msg = { toggle_section = id },
			ui.icon { name = if collapsed then "chevron-right" else "chevron-down", size = "small" },
			ui.text { label, size = "small", weight = "semibold" },
		},
		action,
	}
end

return mod<<State>> {
	init = function(previous)
		return previous
			or {
				collapsed = {},
				status_open = false,
				emoji_open = false,
				emoji_query = "",
				draft_status = nil,
				draft_emoji = nil,
				draft_text = nil,
				draft_expires = nil,
			}
	end,

	update = function(state, msg)
		-- A field's `change = "name"` arrives as { msg = "name", value = ..., caret = ... };
		-- the handlers below read it as { name = value }.
		if type(msg) == "table" and type(msg.msg) == "string" and msg.value ~= nil then
			if msg.msg == "select" then
				msg = { select = { value = msg.value, caret = msg.caret } }
			else
				msg = { [msg.msg] = msg.value, caret = msg.caret }
			end
		end
		if msg == "dismiss-status-editor" then
			state.status_open = false
			state.emoji_open = false
		elseif msg == "toggle-status-emoji" then
			state.emoji_open = not state.emoji_open
		elseif msg == "dismiss-status-emoji" then
			state.emoji_open = false
		elseif msg == "clear-status" then
			state.draft_emoji = ""
			state.draft_text = ""
			state.status_open = false
			return state, {
				{
					to = "provider:chorus",
					msg = { cmd = "update_self_status", status = state.draft_status or "online", emoji = "", text = "", expires = "never" },
				},
			}
		elseif msg == "save-status" then
			state.status_open = false
			state.emoji_open = false
			return state, {
				{
					to = "provider:chorus",
					msg = {
						cmd = "update_self_status",
						status = state.draft_status or "online",
						emoji = state.draft_emoji or "",
						text = state.draft_text or "",
						expires = state.draft_expires or "today",
					},
				},
			}
		elseif type(msg) == "table" then
			if msg.open_status and type(msg.open_status) == "table" then
				state.status_open = not state.status_open
				state.emoji_open = false
				if state.status_open then
					state.draft_status = msg.open_status.status or "online"
					state.draft_emoji = msg.open_status.emoji or ""
					state.draft_text = msg.open_status.text or ""
					state.draft_expires = msg.open_status.expires or "today"
				end
			elseif msg.toggle_section then
				local id = tostring(msg.toggle_section)
				state.collapsed[id] = not state.collapsed[id]
			elseif msg.presence then
				state.draft_status = tostring(msg.presence)
			elseif msg.status_text ~= nil then
				state.draft_text = tostring(msg.status_text)
			elseif msg.pick_emoji then
				state.draft_emoji = tostring(msg.pick_emoji)
				state.emoji_open = false
			elseif msg.emoji_query ~= nil then
				state.emoji_query = tostring(msg.emoji_query)
			elseif msg.preset and type(msg.preset) == "table" then
				state.draft_emoji = msg.preset.emoji or ""
				state.draft_text = msg.preset.text or ""
				if msg.preset.expires then
					state.draft_expires = msg.preset.expires
				end
			elseif msg.expires then
				state.draft_expires = tostring(msg.expires)
			elseif msg.voice_person and msg.participant then
				return state, { { to = "provider:chorus", msg = { cmd = "open_profile", member_id = msg.participant } } }
			elseif msg.cmd then
				return state, { { to = "provider:chorus", msg = msg } }
			end
		end
	end,

	view = function(state, app)
		local chorus = app.chorus
		if not chorus then
			return ui.column { class = "ch-sidebar", grow = true }
		end

		local ws_name = if chorus.workspace then chorus.workspace.name else "Moonframe HQ"
		local active_cid = chorus.channel_id
		local active_view = chorus.view or "feed"

		local starred: { any } = {}
		local regular: { any } = {}
		for _, ch in chorus.channels or {} do
			if ch.starred then
				table.insert(starred, ch)
			else
				table.insert(regular, ch)
			end
		end

		local list_items: { Element } = {}

		-- Starred channels
		if #starred > 0 then
			local closed = state.collapsed["starred"] == true
			table.insert(list_items, section_header("STARRED", "starred", closed, nil))
			if not closed then
				for _, ch in starred do
					table.insert(
						list_items,
						channel_row {
							name = ch.name,
							kind = ch.kind,
							selected = active_view == "feed" and active_cid == ch.id,
							unread = ch.unread,
							muted = ch.muted,
							mentions = ch.mentions,
							msg = { cmd = "open_channel", channel_id = ch.id },
							to = "provider:chorus",
						}
					)
				end
			end
		end

		-- Regular channels
		local caps = chorus.capabilities or {}
		local ch_closed = state.collapsed["channels"] == true
		table.insert(
			list_items,
			section_header(
				"CHANNELS",
				"channels",
				ch_closed,
				icon_button {
					icon = "plus",
					size = "small",
					tooltip = if chorus.backend == "irc" then "Join an IRC channel"
						elseif caps.create_channel then "Create a Campfire room"
						else "Browse or join channels",
					msg = if caps.create_channel then { cmd = "open_modal", modal = "new-room" } else { cmd = "set_view", view = "browser" },
					to = "provider:chorus",
				}
			)
		)
		if not ch_closed then
			for _, ch in regular do
				table.insert(
					list_items,
					channel_row {
						name = ch.name,
						kind = ch.kind,
						selected = active_view == "feed" and active_cid == ch.id,
						unread = ch.unread,
						muted = ch.muted,
						mentions = ch.mentions,
						msg = { cmd = "open_channel", channel_id = ch.id },
						to = "provider:chorus",
					}
				)
			end
		end

		-- Voice & Huddles
		local voice_channels = chorus.voice_channels or {}
		if #voice_channels > 0 then
			local vc_closed = state.collapsed["voice"] == true
			table.insert(list_items, section_header("VOICE & HUDDLES", "voice", vc_closed, nil))
			if not vc_closed then
				for _, vc in voice_channels do
					table.insert(
						list_items,
						voice_channel_item {
							name = vc.name,
							connected = vc.connected,
							selected = active_view == "stage" and vc.connected,
							locked = vc.locked,
							capacity = vc.capacity,
							collapsed = not vc.connected,
							participants = vc.participants,
							msg = { cmd = "join_voice", channel_id = vc.id, open_stage = true },
							invite_msg = { cmd = "open_picker", mode = "invite-call" },
							participant_msg = { cmd = "open_profile" },
							to = "provider:chorus",
						}
					)
				end
			end
		end

		-- Direct Messages
		local dms = chorus.dms or {}
		local dm_closed = state.collapsed["dms"] == true
		table.insert(
			list_items,
			section_header(
				"DIRECT MESSAGES",
				"dms",
				dm_closed,
				icon_button {
					icon = "plus",
					size = "small",
					tooltip = "New direct message",
					msg = { cmd = "open_picker", mode = "new-dm" },
					to = "provider:chorus",
				}
			)
		)
		if not dm_closed then
			for _, dm in dms do
				table.insert(
					list_items,
					dm_row {
						name = dm.name,
						color = dm.color,
						members = dm.members,
						presence = dm.presence,
						status_emoji = dm.status_emoji,
						preview = dm.preview,
						time = dm.time,
						selected = active_view == "feed" and active_cid == dm.id,
						unread = dm.unread,
						muted = dm.muted,
						mentions = dm.mentions,
						close = { cmd = "close_dm", channel_id = dm.id },
						msg = { cmd = "open_channel", channel_id = dm.id },
						to = "provider:chorus",
					}
				)
			end
		end

		-- Docked Huddle Bar when connected to voice
		local huddle = chorus.huddle
		local huddle_el: Element? = nil
		if huddle and huddle.connected then
			huddle_el = huddle_bar {
				channel = huddle.channel_name or "Design Lounge",
				status = huddle.status or "connected",
				quality = huddle.quality or "good",
				latency = huddle.latency or 24,
				duration = huddle.duration or "0:00",
				participants = huddle.participants,
				muted = huddle.muted,
				deafened = huddle.deafened,
				sharing = huddle.sharing,
				video = huddle.camera_on,
				mute_msg = { cmd = "toggle_self_mute" },
				deafen_msg = { cmd = "toggle_self_deafen" },
				share_msg = { cmd = "huddle_toggle", field = "sharing" },
				video_msg = { cmd = "huddle_toggle", field = "camera_on" },
				expand_msg = { cmd = "set_view", view = "stage" },
				channel_msg = { cmd = "set_view", view = "stage" },
				leave_msg = { cmd = "leave_voice" },
				to = "provider:chorus",
			}
		end

		-- Bottom Self Dock wrapped in Status Editor popover
		local me = chorus.self or { name = "Alex Rivera", handle = "alex-rivera", status = "online" }
		local dock_el = ui.popover {
			class = "status-editor-popover",
			open = state.status_open,
			dismiss = "dismiss-status-editor",
			side = "top",
			align = "start",
			gap = 8,
			content = status_editor {
				status = state.draft_status or me.status or "online",
				emoji = state.draft_emoji or me.emoji or "",
				text = state.draft_text or me.status_text or "",
				expires = state.draft_expires or me.expires or "today",
				presence_event = "presence",
				text_id = "chorus-status-input",
				text_change = "status_text",
				emoji_open = state.emoji_open,
				emoji_toggle = "toggle-status-emoji",
				emoji_dismiss = "dismiss-status-emoji",
				emoji_event = "pick_emoji",
				emoji_query = state.emoji_query,
				emoji_search = "emoji_query",
				preset_event = "preset",
				expires_event = "expires",
				clear = "clear-status",
				save = "save-status",
				cancel = "dismiss-status-editor",
			},
			self_dock {
				name = me.name,
				handle = me.handle,
				avatar_color = me.avatar_color,
				status = me.status,
				emoji = me.emoji,
				status_text = me.status_text,
				status_active = state.status_open,
				status_msg = {
					open_status = {
						status = me.status or "online",
						emoji = me.emoji or "",
						text = me.status_text or "",
						expires = me.expires or "today",
					},
				},
				muted = me.muted,
				mute_msg = { cmd = "toggle_self_mute" },
				deafened = me.deafened,
				deafen_msg = { cmd = "toggle_self_deafen" },
				settings_msg = {
					open_status = {
						status = me.status or "online",
						emoji = me.emoji or "",
						text = me.status_text or "",
						expires = me.expires or "today",
					},
				},
				grow = true,
			},
		}

		return ui.column {
			class = "ch-sidebar",
			grow = true,
			gap = "none",
			ui.row {
				class = "ch-sidebar-head",
				align = "center",
				shrink = false,
				ui.text { ws_name, weight = "semibold", truncate = true },
				ui.spacer(),
				icon_button {
					icon = "square-pen",
					size = "small",
					tooltip = "New Direct Message",
					msg = { cmd = "open_picker", mode = "new-dm" },
					to = "provider:chorus",
				},
			},
			ui.column {
				grow = true,
				scroll = true,
				style = { padding = { 6, 4 } },
				gap = "none",
				table.unpack(list_items),
			},
			ui.column {
				class = "ch-sidebar-foot",
				shrink = false,
				gap = "none",
				huddle_el,
				dock_el,
			},
		}
	end,
}
