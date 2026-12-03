-- Center channel/DM message feed: channel-header, date-divider, system-message,
-- message-row (with inline editing, reaction-bar, thread-summary, message-actions
-- + emoji-picker), rich embed-card, interactive poll-card, audio-clip player,
-- media-grid + lightbox, mention-chip, jump-to-present, typing-indicator, and
-- full chat-composer (formatting toolbar, @/#/: / autocomplete, attachments).

local audio_clip = use "audio-clip"
local channel_header = use "channel-header"
local chat_composer = use "chat-composer"
local date_divider = use "date-divider"
local embed_card = use "embed-card"
local emoji_picker = use "emoji-picker"
local file_card = use "file-card"
local jump_to_present = use "jump-to-present"
local lightbox = use "lightbox"
local media_grid = use "media-grid"
local mention_chip = use "mention-chip"
local message_actions = use "message-actions"
local message_row = use "message-row"
local poll_card = use "poll-card"
local system_message = use "system-message"
local typing_indicator = use "typing-indicator"

local SHORTCODES = {
	{ code = "rocket", emoji = "🚀", label = "launch ship" },
	{ code = "fire", emoji = "🔥", label = "hot lit" },
	{ code = "tada", emoji = "🎉", label = "party celebrate" },
	{ code = "thumbsup", emoji = "👍", label = "approve yes" },
	{ code = "eyes", emoji = "👀", label = "review looking" },
	{ code = "sparkles", emoji = "✨", label = "polish magic" },
	{ code = "check", emoji = "✅", label = "done shipped" },
	{ code = "headphones", emoji = "🎧", label = "huddle voice" },
}

local COMMANDS = {
	{ id = "poll", name = "poll", detail = "Create an inline poll in this channel", icon = "chart-column" },
	{ id = "shrug", name = "shrug", detail = "Append ¯\\_(ツ)_/¯ to your message", icon = "sparkles", insert = "/shrug " },
	{ id = "huddle", name = "huddle", detail = "Join Design Lounge voice huddle", icon = "headphones" },
}

local IRC_COMMANDS = {
	{ id = "join", name = "join", detail = "Join a channel: /join #name", icon = "hash", insert = "/join #" },
	{ id = "me", name = "me", detail = "Send an action: /me waves", icon = "sparkles", insert = "/me " },
	{ id = "msg", name = "msg", detail = "Private message: /msg nick text", icon = "message-square", insert = "/msg " },
	{ id = "nick", name = "nick", detail = "Change your nickname", icon = "user", insert = "/nick " },
	{ id = "part", name = "part", detail = "Leave this channel", icon = "log-out", insert = "/part" },
	{ id = "topic", name = "topic", detail = "Set this channel's topic", icon = "pencil", insert = "/topic " },
	{ id = "whois", name = "whois", detail = "Look someone up", icon = "info", insert = "/whois " },
	{ id = "quote", name = "quote", detail = "Send a raw IRC line", icon = "terminal", insert = "/quote " },
}

local SAMPLE_ATTACHMENTS = {
	{ id = "att-1", name = "tokens-v2.json", detail = "JSON · 34 KB" },
	{ id = "att-2", name = "launch-checklist.md", detail = "Markdown · 12 KB" },
	{ id = "att-3", name = "architecture.png", detail = "PNG · 280 KB" },
}

type Attachment = { id: string, name: string, detail: string? }

type State = {
	draft: string,
	-- The @mention being typed, which Chorus searches all members for.
	mention_q: string?,
	caret: number,
	formatting: boolean,
	emoji_open: boolean,
	emoji_query: string,
	ac_dismissed: boolean,
	highlighted: number,
	reply_to: { author: string, text: string }?,
	editing_id: string?,
	edit_draft: string,
	hovered_id: string?,
	picker_msg_id: string?,
	attachments: { Attachment },
	next_att: number,
	at_end: boolean,
	jump_bottom_seq: number,
	lightbox_msg: string?,
	lightbox_index: number?,
	lightbox_pic: number?,
}

-- Element ids allow 1..64 of letters, digits, `-` and `_`; `chat-composer`
-- appends `-emoji-search` (13 chars), so cap the prefix at 51.
local function composer_id(cid: string): string
	local safe = string.gsub(cid, "[^%w%-]", function(c: string): string
		return string.format("_%02x", string.byte(c))
	end)
	local full = `chorus-composer-{safe}`
	if #full <= 51 then
		return full
	end
	local hash = 5381
	for i = 1, #cid do
		hash = (hash * 33 + string.byte(cid, i)) % 4294967296
	end
	local tag = string.format("-%08x", hash)
	return string.sub(full, 1, 51 - #tag) .. tag
end

local function send_provider(payload: any): { { to: string, msg: any } }
	return { { to = "provider:chorus", msg = payload } }
end

local function submit_composer(state: State): { { to: string, msg: any } }?
	local text = state.draft
	if string.match(text, "%S") == nil and #state.attachments == 0 then
		return nil
	end
	if string.sub(text, 1, 7) == "/huddle" then
		state.draft = ""
		state.caret = 0
		return send_provider({ cmd = "sim_huddle" })
	end
	local payload: { [string]: any } = {
		cmd = "send_message",
		text = text,
		attachments = state.attachments,
	}
	if state.reply_to then
		payload.reply_to = state.reply_to
	end
	state.draft = ""
	state.caret = 0
	state.reply_to = nil
	state.attachments = {}
	state.emoji_open = false
	return send_provider(payload)
end

return mod<<State>> {
	init = function(previous)
		return previous
			or {
				draft = "",
				caret = 0,
				formatting = true,
				emoji_open = false,
				emoji_query = "",
				ac_dismissed = false,
				highlighted = 1,
				reply_to = nil,
				editing_id = nil,
				edit_draft = "",
				hovered_id = nil,
				picker_msg_id = nil,
				attachments = {},
				next_att = 1,
				at_end = true,
				jump_bottom_seq = 0,
				lightbox_msg = nil,
				lightbox_index = nil,
				lightbox_pic = nil,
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
		if msg == "toggle-formatting" then
			state.formatting = not state.formatting
		elseif msg == "toggle-emoji" then
			state.emoji_open = not state.emoji_open
		elseif msg == "dismiss-emoji" then
			state.emoji_open = false
		elseif msg == "dismiss-ac" then
			state.ac_dismissed = true
		elseif msg == "cancel-reply" then
			state.reply_to = nil
		elseif msg == "cancel-edit" then
			state.editing_id = nil
			state.edit_draft = ""
		elseif msg == "save-edit" then
			local id = state.editing_id
			local text = state.edit_draft
			state.editing_id = nil
			state.edit_draft = ""
			if id and string.match(text, "%S") then
				return state, send_provider({ cmd = "edit_message", message_id = id, text = text })
			end
		elseif msg == "send-message" then
			local effects = submit_composer(state)
			if effects then
				return state, effects
			end
		elseif msg == "attach-sample" then
			local sample = SAMPLE_ATTACHMENTS[((state.next_att - 1) % #SAMPLE_ATTACHMENTS) + 1]
			state.next_att += 1
			table.insert(state.attachments, {
				id = `{sample.id}-{state.next_att}`,
				name = sample.name,
				detail = sample.detail,
			})
		elseif msg == "insert-at" then
			state.draft = state.draft .. "@"
			state.caret = #state.draft
			state.ac_dismissed = false
		elseif msg == "dismiss-msg-picker" then
			state.picker_msg_id = nil
		elseif msg == "jump-bottom" then
			state.at_end = true
			state.jump_bottom_seq += 1
			return state, send_provider({ cmd = "clear_focus" })
		elseif msg == "close-lightbox" then
			state.lightbox_msg = nil
			state.lightbox_index = nil
			state.lightbox_pic = nil
		elseif type(msg) == "table" then
			if msg.draft ~= nil then
				state.draft = tostring(msg.draft)
				state.caret = if type(msg.caret) == "number" then msg.caret else #state.draft
				state.ac_dismissed = false
				-- A large server lists only some members: ask for the ones
				-- matching the @mention being typed.
				local q = string.match(state.draft, "@([%w%._%-]*)$") or ""
				if q ~= (state.mention_q or "") then
					state.mention_q = q
					return state, send_provider({ cmd = "member_query", query = q })
				end
			elseif msg.select and type(msg.select) == "table" and type(msg.select.caret) == "number" then
				state.caret = msg.select.caret
			elseif msg.ac_pick and type(msg.ac_pick) == "table" and type(msg.ac_pick.value) == "string" then
				state.draft = msg.ac_pick.value
				state.caret = if type(msg.ac_pick.caret) == "number" then msg.ac_pick.caret else #state.draft
				state.ac_dismissed = false
			elseif msg.composer_emoji then
				state.draft = state.draft .. tostring(msg.composer_emoji)
				state.caret = #state.draft
				state.emoji_open = false
			elseif msg.emoji_query ~= nil then
				state.emoji_query = tostring(msg.emoji_query)
			elseif msg.remove_att then
				local kept: { Attachment } = {}
				for _, att in state.attachments do
					if att.id ~= msg.remove_att then
						table.insert(kept, att)
					end
				end
				state.attachments = kept
			elseif msg.hover_msg ~= nil then
				if msg.phase == "enter" or msg.phase == "move" then
					state.hovered_id = tostring(msg.hover_msg)
				elseif msg.phase == "leave" and state.hovered_id == tostring(msg.hover_msg) then
					state.hovered_id = nil
				end
			elseif msg.open_msg_picker then
				local id = tostring(msg.open_msg_picker)
				state.picker_msg_id = if state.picker_msg_id == id then nil else id
			elseif msg.pick_msg_react and state.picker_msg_id then
				local id = state.picker_msg_id
				state.picker_msg_id = nil
				return state, send_provider({ cmd = "toggle_reaction", message_id = id, emoji = tostring(msg.pick_msg_react) })
			elseif msg.quick_react and state.hovered_id then
				return state, send_provider({ cmd = "toggle_reaction", message_id = state.hovered_id, emoji = tostring(msg.quick_react) })
			elseif msg.react and msg.message_id then
				return state, send_provider({ cmd = "toggle_reaction", message_id = msg.message_id, emoji = msg.react })
			elseif msg.start_reply then
				state.reply_to = { author = tostring(msg.author or ""), text = tostring(msg.text or "") }
			elseif msg.start_edit then
				state.editing_id = tostring(msg.start_edit)
				state.edit_draft = tostring(msg.text or "")
			elseif msg.edit_draft ~= nil then
				state.edit_draft = tostring(msg.edit_draft)
			elseif msg.vote_poll and msg.message_id then
				return state, send_provider({ cmd = "vote_poll", message_id = msg.message_id, option_id = msg.vote_poll })
			elseif msg.audio_seek and msg.message_id then
				local ratio = if type(msg.audio_seek) == "number" then msg.audio_seek
					elseif type(msg.value) == "number" then msg.value
					elseif type(msg.x) == "number" then msg.x
					else 0.5
				return state, send_provider({ cmd = "audio_seek", message_id = msg.message_id, progress = ratio })
			elseif msg.reveal_media and type(msg.index) == "number" then
				return state, send_provider({ cmd = "reveal_media", message_id = msg.reveal_media, index = msg.index })
			elseif msg.open_media and type(msg.index) == "number" then
				state.lightbox_msg = tostring(msg.open_media)
				state.lightbox_index = msg.index
				state.lightbox_pic = nil
			elseif type(msg.picture) == "number" then
				state.lightbox_pic = msg.picture
			elseif msg.scroll_at_end ~= nil then
				state.at_end = msg.scroll_at_end == true
			elseif msg.open_url and type(msg.open_url) == "string" and msg.open_url ~= "" then
				return state, { { to = "app:open", msg = msg.open_url } }
			elseif msg.cmd then
				return state, send_provider(msg)
			end
		end
	end,

	view = function(state, app)
		local chorus = app.chorus
		if not chorus or not chorus.channel then
			return ui.column { class = "ch-main", grow = true }
		end

		local ch = chorus.channel
		local cid = ch.id
		local drawer = chorus.drawer
		local huddle_on = chorus.huddle and chorus.huddle.connected == true
		local self_id = if chorus.self and chorus.self.id then chorus.self.id else "alex"
		local caps = chorus.capabilities or {}
		-- A real server (Campfire, a plugged-in backend) has no demo slash commands
		-- or sample files; IRC has its own commands.
		local is_irc = chorus.backend == "irc"
		local is_campfire = chorus.backend ~= "demo" and not is_irc

		-- Header member avatars preview
		local header_members: { any } = {}
		for i, m in chorus.members or {} do
			if i <= 4 then
				table.insert(header_members, { name = m.name, color = m.avatar_color })
			end
		end

		local header = channel_header {
			title = ch.name,
			kind = ch.kind,
			color = ch.color,
			presence = ch.presence,
			status_emoji = ch.status_emoji,
			topic = ch.topic,
			topic_placeholder = "Add a channel topic…",
			edit_topic = { cmd = "set_drawer", drawer = "details", force = true },
			starred = ch.starred,
			star = if not ch.is_dm then { cmd = "toggle_star", channel_id = cid } else nil,
			pins = if caps.pins ~= false then #(chorus.pinned or {}) else nil,
			pins_open = drawer == "details",
			pins_msg = if caps.pins ~= false then { cmd = "set_drawer", drawer = "details" } else nil,
			threads_open = drawer == "thread",
			threads_msg = if caps.threads ~= false then { cmd = "set_drawer", drawer = "thread" } else nil,
			members = header_members,
			member_count = ch.member_count or #(chorus.members or {}),
			members_open = drawer == "members",
			members_msg = { cmd = "set_drawer", drawer = "members" },
			details_open = drawer == "details",
			details_msg = { cmd = "set_drawer", drawer = "details" },
			call_active = huddle_on,
			call = if caps.voice ~= false then { cmd = "sim_huddle" } else nil,
			search = { cmd = "set_view", view = "search" },
			to = "provider:chorus",
		}

		-- Render message list entries
		local feed_rows: { Element } = {}
		local lightbox_items: { any }? = nil

		for _, item in chorus.messages or {} do
			if item.entry == "divider" then
				table.insert(
					feed_rows,
					date_divider {
						label = item.label,
						unread = item.unread == true,
					}
				)
			elseif item.entry == "system" then
				local sys_action: any = nil
				if item.action then
					sys_action = {
						label = item.action.label,
						icon = item.action.icon,
						msg = { cmd = "sim_huddle" },
					}
				end
				table.insert(
					feed_rows,
					system_message {
						kind = item.kind,
						parts = item.parts,
						time = item.time,
						action = sys_action,
						to = "provider:chorus",
					}
				)
			elseif item.entry == "message" then
				local mid = item.id
				local widgets: { Element } = {}

				-- Mention chips row if present
				if item.mentions and #item.mentions > 0 then
					local chips: { Element } = {}
					for _, mn in item.mentions do
						local click_msg: any = nil
						if mn.channel_id then
							click_msg = { cmd = "open_channel", channel_id = mn.channel_id }
						elseif mn.member_id then
							click_msg = { cmd = "open_profile", member_id = mn.member_id }
						end
						table.insert(
							chips,
							mention_chip {
								kind = mn.kind,
								label = mn.label,
								highlight = mn.highlight == true,
								msg = click_msg,
								to = if click_msg then "provider:chorus" else nil,
							}
						)
					end
					table.insert(widgets, ui.row { wrap = true, gap = "small", table.unpack(chips) })
				end

				-- Rich embed card
				if item.embed and not item.embed.dismissed then
					local emb = item.embed
					table.insert(
						widgets,
						embed_card {
							color = emb.color,
							site = emb.site,
							title = emb.title,
							description = emb.description,
							fields = emb.fields,
							footer = emb.footer,
							dismiss = { cmd = "dismiss_embed", channel_id = cid, message_id = mid },
							to = "provider:chorus",
						}
					)
				end

				-- Interactive poll card
				if item.poll then
					local pl = item.poll
					local opts: { any } = {}
					for _, opt in pl.options or {} do
						local voters: { any } = {}
						for _, v in opt.voters or {} do
							table.insert(voters, { name = v })
						end
						table.insert(opts, {
							id = opt.id,
							label = opt.label,
							votes = opt.votes,
							voted = opt.voted,
							voters = voters,
							msg = { cmd = "vote_poll", channel_id = cid, message_id = mid, option_id = opt.id },
						})
					end
					table.insert(
						widgets,
						poll_card {
							question = pl.question,
							options = opts,
							multiple = pl.multiple,
							anonymous = pl.anonymous,
							closed = pl.closed,
							show_results = pl.show_results,
							remaining = pl.remaining,
							end_poll = if not pl.closed then { cmd = "end_poll", channel_id = cid, message_id = mid } else nil,
							to = "provider:chorus",
						}
					)
				end

				-- Voice audio clip player
				if item.audio then
					local a = item.audio
					table.insert(
						widgets,
						audio_clip {
							peaks = a.peaks,
							progress = a.progress,
							duration = a.duration,
							elapsed = a.elapsed,
							playing = a.playing,
							speed = a.speed,
							transcript = a.transcript,
							transcript_open = a.transcript_open,
							label = a.label,
							toggle = { cmd = "audio_toggle", channel_id = cid, message_id = mid },
							seek = { audio_seek = true, message_id = mid },
							speed_msg = { cmd = "audio_speed", channel_id = cid, message_id = mid },
							transcript_msg = { cmd = "audio_transcript", channel_id = cid, message_id = mid },
						}
					)
				end

				-- Sent file attachments
				if item.attachments and #item.attachments > 0 then
					local cards: { Element } = {}
					for _, att in item.attachments do
						table.insert(
							cards,
							file_card {
								name = att.name,
								src = if type(att.src) == "string" and att.src ~= "" and not string.match(att.src, "^https?://")
									then att.src
									else nil,
								detail = att.detail,
								layout = "row",
								msg = if att.url and att.url ~= "" then { open_url = att.url } else nil,
							}
						)
					end
					table.insert(widgets, ui.column { gap = "small", table.unpack(cards) })
				end

				-- Adaptive media grid (with spoiler reveal + lightbox)
				if item.media and #item.media > 0 then
					if state.lightbox_msg == mid then
						lightbox_items = item.media
					end
					table.insert(
						widgets,
						media_grid {
							items = item.media,
							width = 460,
							msg = { open_media = mid },
							reveal = { reveal_media = mid },
						}
					)
				end

				-- Reaction pills with direct toggle messages
				local reacts: { any } = {}
				for _, r in item.reactions or {} do
					table.insert(reacts, {
						emoji = r.emoji,
						count = r.count,
						mine = r.mine,
						tooltip = r.tooltip,
						msg = { cmd = "toggle_reaction", channel_id = cid, message_id = mid, emoji = r.emoji },
					})
				end

				local thread_info: any = nil
				if item.thread_summary and item.thread_summary.count > 0 then
					thread_info = {
						participants = item.thread_summary.participants,
						count = item.thread_summary.count,
						last_reply = item.thread_summary.last_reply,
						unread = item.thread_summary.unread,
						msg = { cmd = "open_thread", channel_id = cid, message_id = mid },
					}
				end

				local is_hovered = state.hovered_id == mid or state.picker_msg_id == mid
				local quick_actions = message_actions {
					quick_reactions = { "👍", "🚀", "👀" },
					react = "quick_react",
					add_reaction = { open_msg_picker = mid },
					picker = emoji_picker {
						event = "pick_msg_react",
						cancel = "dismiss-msg-picker",
					},
					picker_open = state.picker_msg_id == mid,
					picker_dismiss = "dismiss-msg-picker",
					reply = if caps.threads ~= false then { cmd = "open_thread", channel_id = cid, message_id = mid } else nil,
					bookmark = if caps.bookmarks ~= false then { cmd = "toggle_bookmark", channel_id = cid, message_id = mid } else nil,
					bookmarked = item.bookmarked == true,
					pin = if caps.pins ~= false then { cmd = "toggle_pin", channel_id = cid, message_id = mid } else nil,
					pinned = item.pinned ~= nil and item.pinned ~= false,
					edit = if item.author_id == self_id and caps.edit ~= false then { start_edit = mid, text = item.body } else nil,
					delete = if item.author_id == self_id and caps.edit ~= false
						then { cmd = "delete_message", channel_id = cid, message_id = mid }
						else nil,
				}

				local row_props: { [any]: any } = {
					id = mid,
					author = item.author,
					avatar_color = item.avatar_color,
					color = item.color,
					badge = item.badge,
					badge_tone = item.badge_tone,
					author_msg = { cmd = "open_profile", member_id = item.author_id },
					time = item.time,
					short_time = item.short_time,
					body = item.body,
					compact = item.compact == true,
					edited = item.edited,
					pinned = item.pinned,
					bookmarked = item.bookmarked == true,
					mentioned = item.mentioned == true,
					reply_to = item.reply_to,
					editing = state.editing_id == mid,
					edit_value = state.edit_draft,
					edit_change = "edit_draft",
					edit_save = "save-edit",
					edit_cancel = "cancel-edit",
					reactions = reacts,
					add_reaction = { open_msg_picker = mid },
					thread = thread_info,
					actions = quick_actions,
					hovered = is_hovered,
					selected = chorus.focused_message_id == mid,
					pointer = { hover_msg = mid },
					hover = true,
				}
				for idx, widget in widgets do
					row_props[idx] = widget
				end
				table.insert(feed_rows, ui.column { key = `msg-{mid}`, gap = "none", message_row(row_props) })
			end
		end

		-- Autocomplete lists for chat-composer
		local ac_people: { any } = {}
		for _, m in chorus.members or {} do
			table.insert(ac_people, {
				id = m.id,
				name = m.name,
				detail = m.title,
				status = m.status,
				insert = `@{m.handle or m.id} `,
			})
		end
		local ac_channels: { any } = {}
		for _, c in chorus.channels or {} do
			table.insert(ac_channels, {
				id = c.id,
				name = c.name,
				detail = c.topic,
				private = c.kind == "private",
			})
		end

		local att_props: { any } = {}
		for _, att in state.attachments do
			table.insert(att_props, {
				id = att.id,
				name = att.name,
				detail = att.detail,
				remove = { remove_att = att.id },
			})
		end

		local composer = chat_composer {
			id = composer_id(cid),
			value = state.draft,
			caret = state.caret,
			placeholder = if ch.is_dm then `Message {ch.name}…`
				elseif is_irc then `Message #{ch.name}… (try /me, /join #channel, /msg nick)`
				else `Message #{ch.name}… (try @maya, #design, :rocket, /poll)`,
			change = "draft",
			select = "select",
			submit = "send-message",
			send = "send-message",
			formatting = state.formatting,
			toggle_formatting = "toggle-formatting",
			people = ac_people,
			broadcasts = true,
			channels = ac_channels,
			emoji = SHORTCODES,
			commands = if is_irc then IRC_COMMANDS elseif is_campfire then nil else COMMANDS,
			highlighted = state.highlighted,
			event = "ac_pick",
			dismiss = "dismiss-ac",
			dismissed = state.ac_dismissed,
			attachments = att_props,
			attach = if is_campfire or is_irc then nil else "attach-sample",
			mention = "insert-at",
			emoji_open = state.emoji_open,
			toggle_emoji = "toggle-emoji",
			dismiss_emoji = "dismiss-emoji",
			emoji_event = "composer_emoji",
			emoji_query = state.emoji_query,
			emoji_search = "emoji_query",
			reply_to = if state.reply_to
				then { author = state.reply_to.author, preview = state.reply_to.text, cancel = "cancel-reply" }
				else nil,
			max_length = if #state.draft > 1200 then 2000 else nil,
			show_count = #state.draft > 1200,
			hint = if is_irc then `⌘↩ to send · /join, /me, /msg, /nick · Connected to {(chorus.irc or {}).network or "IRC"}`
				elseif chorus.backend == "campfire" then "⌘↩ to send · Connected to ONCE Campfire"
				elseif is_campfire then `⌘↩ to send · Connected to {chorus.workspace and chorus.workspace.name or "the server"}`
				else "⌘↩ to send · Try /poll or Demo Mode ↗",
		}

		-- Lightbox when a media-grid image is clicked (maps tile index -> filtered visible index)
		local lb_el: Element? = nil
		if lightbox_items and state.lightbox_index then
			local pics: { any } = {}
			local mapped_index = 1
			for raw_idx, m in lightbox_items do
				if not m.spoiler or m.revealed then
					table.insert(pics, { src = m.src, title = m.alt })
					if raw_idx == state.lightbox_index then
						mapped_index = #pics
					end
				end
			end
			if #pics > 0 then
				local active_index = if state.lightbox_pic
					then math.clamp(state.lightbox_pic, 1, #pics)
					else mapped_index
				lb_el = lightbox {
					open = true,
					pictures = pics,
					index = active_index,
					dismiss = "close-lightbox",
				}
			end
		end

		local focused_id = chorus.focused_message_id
		local scroll_target: any = nil
		if focused_id then
			scroll_target = { key = `msg-{focused_id}`, seq = chorus.focus_seq }
		elseif state.jump_bottom_seq > 0 then
			scroll_target = { key = "feed-bottom", seq = state.jump_bottom_seq }
		end

		table.insert(feed_rows, ui.row { key = "feed-bottom", height = 1 })

		return ui.column {
			class = "ch-main",
			grow = true,
			gap = "none",
			header,
			ui.column {
				grow = true,
				gap = "none",
				ui.column {
					grow = true,
					scroll = true,
					follow = focused_id == nil,
					scroll_to = scroll_target,
					style = { padding = { 8, 12 } },
					gap = "small",
					table.unpack(feed_rows),
				},
				(focused_id ~= nil or not state.at_end) and jump_to_present {
					count = if focused_id then nil else 2,
					label = if focused_id then "Viewing jumped message" else nil,
					jump = "jump-bottom",
					floating = true,
				},
			},
			typing_indicator {
				people = chorus.typing or {},
				phase = chorus.typing_phase,
				reserve = true,
			},
			ui.column {
				style = { padding = { 0, 12, 12, 12 } },
				shrink = false,
				composer,
			},
			lb_el,
		}
	end,
}
