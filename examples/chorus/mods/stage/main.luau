-- Full voice huddle / call stage view with Grid & Spotlight layouts,
-- custom shared-screen preview card, floating call controls dock, and
-- toggleable live Call Chat / Participants side panel.

local avatar = use "avatar"
local call_stage = use "call-stage"
local member_row = use "member-row"

type State = {
	side: ("chat" | "participants")?,
	draft: string,
}

local function screen_share_card(): Element
	return ui.column {
		class = "ch-share-canvas",
		grow = true,
		justify = "center",
		align = "center",
		ui.row {
			align = "center",
			gap = "small",
			ui.row { class = "ch-share-badge", ui.text { "LIVE · 1080p 60fps", size = "small", weight = "semibold" } },
			ui.text { "Chorus Architecture — Swappable Provider Boundary", size = "small", weight = "medium" },
		},
		ui.row {
			gap = "normal",
			align = "center",
			ui.column {
				class = "ch-share-node",
				align = "center",
				ui.icon { name = "layout-grid", size = "normal", tone = "accent" },
				ui.text { "Luau UI Shell", size = "small", weight = "semibold" },
				ui.text { "33 chat-ui components", size = "small", tone = "muted" },
			},
			ui.icon { name = "arrow-right", size = "small", tone = "muted" },
			ui.column {
				class = "ch-share-node",
				align = "center",
				ui.icon { name = "sparkles", size = "normal", tone = "accent" },
				ui.text { "providers/chorus", size = "small", weight = "semibold" },
				ui.text { "Demo Mode JSON engine", size = "small", tone = "muted" },
			},
			ui.icon { name = "arrow-right", size = "small", tone = "muted" },
			ui.column {
				class = "ch-share-node",
				align = "center",
				ui.icon { name = "globe", size = "normal", tone = "success" },
				ui.text { "Real Chat Next", size = "small", weight = "semibold" },
				ui.text { "WS / Matrix / Slack", size = "small", tone = "muted" },
			},
		},
	}
end

return mod<<State>> {
	init = function(previous)
		return previous or { side = "chat", draft = "" }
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
		if msg == "toggle-chat" then
			state.side = if state.side == "chat" then nil else "chat"
		elseif msg == "toggle-participants" then
			state.side = if state.side == "participants" then nil else "participants"
		elseif msg == "send-call-chat" then
			local text = state.draft
			state.draft = ""
			if string.match(text, "%S") then
				return state, { { to = "provider:chorus", msg = { cmd = "huddle_chat", text = text } } }
			end
		elseif msg == "back-to-feed" then
			return state, { { to = "provider:chorus", msg = { cmd = "set_view", view = "feed" } } }
		elseif type(msg) == "table" then
			if msg.draft ~= nil then
				state.draft = tostring(msg.draft)
			elseif msg.msg == "layout" and msg.layout then
				return state, { { to = "provider:chorus", msg = { cmd = "huddle_layout", layout = msg.layout } } }
			elseif msg.msg == "pin" and msg.participant then
				return state, { { to = "provider:chorus", msg = { cmd = "huddle_pin", participant = msg.participant, pinned = msg.pinned } } }
			elseif msg.cmd then
				return state, { { to = "provider:chorus", msg = msg } }
			end
		end
	end,

	view = function(state, app)
		local chorus = app.chorus
		local huddle = chorus and chorus.huddle
		if not huddle or not huddle.connected then
			return ui.column {
				class = "ch-main",
				grow = true,
				align = "center",
				justify = "center",
				gap = "normal",
				ui.icon { name = "headphones", size = "title", tone = "muted" },
				ui.text { "You left Design Lounge", size = "large", weight = "semibold" },
				ui.row {
					gap = "small",
					ui.button {
						"Rejoin Huddle",
						icon = "headphones",
						variant = "primary",
						msg = { cmd = "join_voice", channel_id = "design-lounge", open_stage = true },
						to = "provider:chorus",
					},
					ui.button {
						"Back to Channels",
						msg = "back-to-feed",
					},
				},
			}
		end

		local participants: { any } = {}
		for _, p in huddle.participants or {} do
			local entry: { [string]: any } = {
				id = p.id,
				name = p.name,
				color = p.color,
				subtitle = p.subtitle,
				speaking = p.speaking,
				muted = p.muted,
				hand_raised = p.hand_raised,
				presenting = p.presenting,
				is_self = p.is_self,
			}
			if p.presenting then
				entry.content = screen_share_card()
			end
			table.insert(participants, entry)
		end

		local side_panel: Element? = nil
		if state.side == "chat" then
			local chat_rows: { Element } = {}
			for _, item in huddle.chat or {} do
				table.insert(
					chat_rows,
					ui.row {
						gap = "small",
						align = "start",
						avatar { name = item.author, color = item.color, size = "small" },
						ui.column {
							grow = true,
							gap = "none",
							ui.row {
								gap = "small",
								align = "center",
								ui.text { item.author, size = "small", weight = "semibold" },
								ui.text { item.time or "", size = "small", tone = "muted" },
							},
							ui.text { item.body or "", size = "small" },
						},
					}
				)
			end
			side_panel = ui.column {
				class = "ch-drawer",
				width = 248,
				shrink = false,
				grow = true,
				gap = "none",
				ui.row {
					padding = "small",
					align = "center",
					ui.text { "Call Chat", weight = "semibold" },
					ui.spacer(),
					ui.button { "×", msg = "toggle-chat" },
				},
				ui.divider(),
				ui.column {
					grow = true,
					scroll = true,
					padding = "small",
					gap = "normal",
					table.unpack(chat_rows),
				},
				ui.divider(),
				ui.row {
					padding = "small",
					gap = "small",
					align = "center",
					ui.input {
						id = "chorus-call-chat",
						value = state.draft,
						placeholder = "Message call chat…",
						change = "draft",
						submit = "send-call-chat",
						grow = true,
					},
					ui.button { "Send", variant = "primary", msg = "send-call-chat" },
				},
			}
		elseif state.side == "participants" then
			local rows: { Element } = {}
			for _, p in huddle.participants or {} do
				table.insert(
					rows,
					member_row {
						name = p.name,
						avatar_color = p.color,
						status = if p.speaking then "in-call" else "online",
						activity = if p.presenting then "Sharing screen" elseif p.muted then "Muted" else p.subtitle,
						msg = { cmd = "open_profile", member_id = p.id },
						to = "provider:chorus",
					}
				)
			end
			side_panel = ui.column {
				class = "ch-drawer",
				width = 270,
				shrink = false,
				grow = true,
				gap = "none",
				ui.row {
					padding = "normal",
					align = "center",
					ui.text { `In Call ({#participants})`, weight = "semibold" },
					ui.spacer(),
					ui.button { "×", msg = "toggle-participants" },
				},
				ui.divider(),
				ui.column {
					grow = true,
					scroll = true,
					padding = "small",
					gap = "none",
					table.unpack(rows),
				},
			}
		end

		return ui.column {
			class = "ch-main",
			grow = true,
			gap = "none",
			call_stage {
				title = huddle.channel_name or "Design Lounge",
				subtitle = "Team Huddle · Demo Mode",
				duration = huddle.duration or "0:00",
				participants = participants,
				layout = huddle.layout or "spotlight",
				pinned = huddle.pinned,
				muted = huddle.muted,
				camera_on = huddle.camera_on,
				sharing = huddle.sharing,
				hand_raised = huddle.hand_raised,
				chat_open = state.side == "chat",
				chat_badge = if huddle.chat_unread and huddle.chat_unread > 0 then huddle.chat_unread else nil,
				participants_open = state.side == "participants",
				layout_msg = "layout",
				pin_msg = "pin",
				invite_msg = { cmd = "open_picker", mode = "invite-call" },
				mute_msg = { cmd = "toggle_self_mute" },
				camera_msg = { cmd = "huddle_toggle", field = "camera_on" },
				share_msg = { cmd = "huddle_toggle", field = "sharing" },
				hand_msg = { cmd = "huddle_toggle", field = "hand_raised" },
				reaction_msg = { cmd = "huddle_chat", text = "👏" },
				chat_msg = "toggle-chat",
				participants_msg = "toggle-participants",
				leave_msg = { cmd = "leave_voice" },
				side_panel = side_panel,
				header_actions = {
					ui.button { "Back to Feed", icon = "arrow-left", msg = "back-to-feed" },
				},
			},
		}
	end,
}
