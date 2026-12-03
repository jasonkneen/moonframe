-- Center conversation pane: Moonframe's built-in `contact-header`, local
-- `pinned-banner`, toggleable `find-bar`, built-in `message-thread` (for plain
-- text & request chats) + local `rich-thread` (for media/voice/map/poll chats),
-- `typing-indicator`, `jump-to-present`, lean 1-to-1 `composer` + `emoji-picker`
-- + `voice-recorder`, or `message-request-bar`.

local composer = use "composer"
local contact_header = use "contact-header"
local emoji_picker = use "emoji-picker"
local find_bar = use "find-bar"
local jump_to_present = use "jump-to-present"
local message_request_bar = use "message-request-bar"
local message_thread = use "message-thread"
local pinned_banner = use "pinned-banner"
local rich_thread = use "rich-thread"
local typing_indicator = use "typing-indicator"
local voice_recorder = use "voice-recorder"

type State = {
	draft: string,
	reply_to: { author: string, text: string }?,
	editing_id: string?,
	hovered_id: string?,
	emoji_open: boolean,
	find_open: boolean,
	find_query: string,
	revealed: { [string]: { [number]: boolean } },
	at_end: boolean,
	scroll_end_seq: number,
	scroll_target: any,
	scroll_seq: number,
	sample_idx: number,
}

local SAMPLE_FILES: { { name: string, detail: string } } = {
	{ name = "train-tickets-zurich.pdf", detail = "PDF · 142 KB" },
	{ name = "cabin-packing-list.md", detail = "Markdown · 8 KB" },
}

local function send_draft(state: State): { { to: string, msg: any } }?
	local text = state.draft
	if string.match(text, "%S") == nil then
		return nil
	end
	if state.editing_id then
		local id = state.editing_id
		state.editing_id = nil
		state.draft = ""
		return { { to = "provider:relay", msg = { cmd = "edit_message", id = id, text = text } } }
	end
	local payload: { [string]: any } = { cmd = "send_message", text = text }
	if state.reply_to then
		payload.reply = state.reply_to
	end
	state.draft = ""
	state.reply_to = nil
	state.emoji_open = false
	state.scroll_end_seq += 1
	return { { to = "provider:relay", msg = payload } }
end

return mod<<State>> {
	init = function(previous)
		return previous or {
			draft = "",
			reply_to = nil,
			editing_id = nil,
			hovered_id = nil,
			emoji_open = false,
			find_open = false,
			find_query = "",
			revealed = {},
			at_end = true,
			scroll_end_seq = 0,
			scroll_target = nil,
			scroll_seq = 0,
			sample_idx = 0,
		}
	end,

	update = function(state, msg, app)
		if msg == "send" then
			local fx = send_draft(state)
			if fx then
				return state, fx
			end
		elseif msg == "toggle-emoji" then
			state.emoji_open = not state.emoji_open
		elseif msg == "dismiss-emoji" then
			state.emoji_open = false
		elseif msg == "toggle-find" then
			state.find_open = not state.find_open
			if not state.find_open then
				state.find_query = ""
			end
		elseif msg == "cancel-reply" then
			state.reply_to = nil
			state.editing_id = nil
			state.draft = ""
		elseif msg == "jump-bottom" then
			state.scroll_end_seq += 1
			state.at_end = true
		elseif msg == "attach-sample" then
			state.sample_idx = (state.sample_idx % #SAMPLE_FILES) + 1
			local file = SAMPLE_FILES[state.sample_idx]
			state.scroll_end_seq += 1
			return state, {
				{
					to = "provider:relay",
					msg = { cmd = "send_message", text = `Shared {file.name}`, attachment = file },
				},
			}
		elseif type(msg) == "table" then
			if msg.draft ~= nil then
				state.draft = tostring(msg.value or "")
			elseif msg.submit ~= nil then
				if msg.value ~= nil then
					state.draft = tostring(msg.value)
				end
				local fx = send_draft(state)
				if fx then
					return state, fx
				end
			elseif msg.emoji then
				state.draft = state.draft .. tostring(msg.emoji)
				state.emoji_open = false
			elseif msg.find_change ~= nil then
				state.find_query = tostring(msg.value or "")
			elseif msg.find == "close" then
				state.find_open = false
				state.find_query = ""
			elseif msg.at_end ~= nil then
				state.at_end = msg.at_end == true
			elseif msg.hover_msg then
				if msg.phase == "leave" then
					if state.hovered_id == msg.hover_msg then
						state.hovered_id = nil
					end
				else
					state.hovered_id = msg.hover_msg
				end
			elseif msg.quick_react and state.hovered_id then
				return state, {
					{ to = "provider:relay", msg = { cmd = "toggle_reaction", id = state.hovered_id, emoji = msg.quick_react } },
				}
			elseif msg.reply then
				if type(msg.reply) == "table" then
					state.reply_to = { author = msg.reply.author or "Contact", text = msg.reply.text or "" }
					state.editing_id = nil
				else
					-- Right-click reply from built-in `message-thread` passes the message id.
					local active = if app.relay then app.relay.active else nil
					if active then
						for _, m in active.messages or {} do
							if m.id == msg.reply then
								state.reply_to = { author = if m.mine then "You" else active.name, text = m.text or "" }
								state.editing_id = nil
								break
							end
						end
					end
				end
			elseif msg.edit and type(msg.edit) == "table" then
				state.editing_id = msg.edit.id
				state.draft = msg.edit.text or ""
				state.reply_to = nil
			elseif msg.reveal and msg.index then
				local map = state.revealed[msg.reveal] or {}
				map[msg.index] = not map[msg.index]
				state.revealed[msg.reveal] = map
			elseif msg.jump_pinned then
				state.scroll_seq += 1
				state.scroll_target = { key = `rm-{msg.jump_pinned}`, seq = state.scroll_seq }
			elseif msg.retry then
				return state, { { to = "provider:relay", msg = { cmd = "retry_message", id = msg.retry } } }
			elseif msg.cmd then
				return state, { { to = "provider:relay", msg = msg } }
			end
		end
	end,

	view = function(state, app)
		local relay = app.relay
		local active = if relay then relay.active else nil
		if not active then
			return ui.column {
				class = "rl-main",
				grow = true,
				align = "center",
				justify = "center",
				ui.icon { name = "lock", size = "large", tone = "muted" },
				ui.text { "Select a conversation to start messaging", tone = "muted" },
			}
		end

		local pinned = if relay then relay.pinned_message else nil
		local typing_people = if relay and relay.typing_people then relay.typing_people else {}
		local recording = if relay and relay.recording and relay.recording.chat_id == active.id then relay.recording else nil
		local messages = active.messages or {}

		-- Optional in-chat search filter when find-bar is open
		local shown = messages
		if state.find_open and state.find_query ~= "" then
			local q = string.lower(state.find_query)
			shown = {}
			for _, m in messages do
				if string.find(string.lower(m.text or ""), q, 1, true) then
					table.insert(shown, m)
				end
			end
		end

		local header_actions: { Element } = {
			ui.button {
				icon = "phone",
				variant = "ghost",
				small = true,
				tooltip = "Start encrypted voice call",
				msg = { cmd = "start_call", kind = "audio" },
				to = "provider:relay",
			},
			ui.button {
				icon = "video",
				variant = "ghost",
				small = true,
				tooltip = "Start encrypted video call",
				msg = { cmd = "start_call", kind = "video" },
				to = "provider:relay",
			},
			ui.button {
				icon = "search",
				variant = "ghost",
				small = true,
				tooltip = "Find in conversation",
				msg = "toggle-find",
			},
		}

		local detail = active.detail or (if active.online then "Online" else "Offline")
		if active.disappearing and active.disappearing ~= "off" then
			detail = `{detail} · Disappearing {active.disappearing}`
		end

		-- Use Moonframe's built-in `message-thread` for pure-text / request chats,
		-- and `rich-thread` where messages carry media grids, audio clips, maps, or polls.
		local thread_body: Element
		if active.use_core_thread == true then
			thread_body = message_thread {
				messages = shown,
				contact = active.name,
				retry = "retry",
				reply = "reply",
			}
		else
			thread_body = rich_thread {
				messages = shown,
				is_group = active.is_group == true,
				disappearing = active.disappearing,
				map_enabled = app.capabilities ~= nil and app.capabilities.map == true,
				hovered_id = state.hovered_id,
				revealed = state.revealed,
				on_reply = "reply",
				on_edit = "edit",
				on_delete = "delete_message",
				on_pin = "pin_message",
				on_react = "toggle_reaction",
				on_retry = "retry_message",
				on_vote = "vote_poll",
				provider = "provider:relay",
			}
		end

		local emoji_btn = ui.popover {
			open = state.emoji_open,
			dismiss = "dismiss-emoji",
			side = "top",
			align = "end",
			gap = 6,
			content = emoji_picker { event = "emoji" },
			ui.button {
				icon = "smile",
				variant = "ghost",
				small = true,
				tooltip = "Insert emoji",
				msg = "toggle-emoji",
			},
		}

		local mic_btn = ui.button {
			icon = "mic",
			variant = "ghost",
			small = true,
			tooltip = "Record voice note",
			msg = { cmd = "start_recording" },
			to = "provider:relay",
		}

		local bottom_bar: Element
		if active.is_request then
			bottom_bar = message_request_bar {
				name = active.name,
				accept = { cmd = "accept_request" },
				block = { cmd = "block_contact" },
				delete = { cmd = "block_contact" },
				to = "provider:relay",
			}
		elseif recording then
			bottom_bar = ui.column {
				class = "rl-composer-dock",
				shrink = false,
				voice_recorder {
					seconds = recording.seconds,
					cancel = { cmd = "cancel_recording" },
					send = { cmd = "send_recording" },
					to = "provider:relay",
				},
			}
		else
			local banner_title = if state.editing_id
				then "Editing message"
				elseif state.reply_to then `Replying to {state.reply_to.author}`
				else nil
			local banner_text = if state.editing_id
				then state.draft
				elseif state.reply_to then state.reply_to.text
				else nil

			bottom_bar = ui.column {
				class = "rl-composer-dock",
				shrink = false,
				banner_title and ui.row {
					class = "rl-reply-bar",
					align = "center",
					ui.column {
						grow = true,
						gap = "none",
						ui.text { banner_title, size = "small", weight = "semibold", tone = "accent" },
						ui.text { banner_text or "", size = "small", tone = "muted", truncate = true },
					},
					ui.button { icon = "close", variant = "ghost", small = true, msg = "cancel-reply" },
				},
				composer {
					id = `relay-input-{active.id}`,
					value = state.draft,
					placeholder = `Message {active.name}…`,
					change = { draft = true },
					submit = { submit = true },
					send = "send",
					attach = "attach-sample",
					actions = { emoji_btn, mic_btn },
					reason = if not active.online and not active.is_group then `{active.name} is offline — messages queue until delivered` else nil,
				},
			}
		end

		return ui.column {
			class = "rl-main",
			grow = true,
			gap = "none",
			contact_header {
				name = active.name,
				detail = detail,
				online = active.online == true,
				verified = if active.is_group then nil else active.verified,
				color = active.color,
				changed = active.key_changed == true,
				safety = if active.is_group then nil else { cmd = "open_modal", modal = "safety" },
				actions = header_actions,
				to = "provider:relay",
			},
			pinned and pinned_banner {
				sender = pinned.sender,
				text = pinned.text,
				jump = { jump_pinned = pinned.id },
				unpin = { cmd = "unpin_message" },
			},
			state.find_open and ui.row {
				style = { padding = { 6, 14 }, background = "background", border = "bottom", border_color = "border" },
				justify = "end",
				find_bar {
					id = "relay-find",
					value = state.find_query,
					placeholder = "Find in conversation…",
					count = if state.find_query ~= "" then #shown else nil,
					change = { find_change = true },
					event = "find",
					closable = true,
					focus = true,
				},
			},
			ui.column {
				grow = true,
				gap = "none",
				ui.column {
					scroll = true,
					follow = true,
					grow = true,
					at_end = { at_end = true },
					scroll_end = state.scroll_end_seq,
					scroll_to = state.scroll_target,
					thread_body,
				},
				not state.at_end and ui.row {
					float = { at = "bottom-right", inset = 16 },
					jump_to_present {
						mode = "bottom",
						jump = "jump-bottom",
					},
				},
			},
			#typing_people > 0 and ui.row {
				style = { padding = { 2, 18, 6, 18 } },
				typing_indicator { people = typing_people },
			},
			bottom_bar,
		}
	end,
}
