-- feature: messaging
-- Rich 1-to-1 and small-group bubble thread: extends the `message-thread`
-- visual grammar with inline `media-grid`, `audio-clip`, `poll-card`,
-- `file-card`, `ui.map` location cards, inline call-event cards, `reaction-bar`,
-- hover `message-actions`, group sender headers, and `read` (`check-check`),
-- `edited`, `forwarded`, and `deleted` states.

local audio_clip = use "audio-clip"
local avatar = use "avatar"
local date_divider = use "date-divider"
local file_card = use "file-card"
local media_grid = use "media-grid"
local message_actions = use "message-actions"
local poll_card = use "poll-card"
local reaction_bar = use "reaction-bar"
local system_message = use "system-message"

type Props = {
	messages: { any },
	is_group: boolean?,
	disappearing: string?,
	map_enabled: boolean?,
	hovered_id: string?,
	revealed: { [string]: { [number]: boolean } }?,
	on_reply: string?,
	on_edit: string?,
	on_delete: string?,
	on_pin: string?,
	on_react: string?,
	on_retry: string?,
	on_audio_toggle: string?,
	on_audio_seek: string?,
	on_audio_speed: string?,
	on_audio_transcript: string?,
	on_vote: string?,
	to: string?,
	provider: string?,
}

local STATES: { [string]: { icon: string, label: string, is_read: boolean? } } = {
	pending = { icon = "clock", label = "Pending" },
	sent = { icon = "check", label = "Sent" },
	delivered = { icon = "circle-check", label = "Delivered" },
	read = { icon = "check-check", label = "Read", is_read = true },
	failed = { icon = "circle-alert", label = "Not delivered" },
}

local function quote_box(reply: any, mine: boolean): Element
	return ui.column {
		class = if mine then { "rich-thread-quote", "rich-thread-quote-mine" } else "rich-thread-quote",
		reply.author and ui.text { reply.author, size = "small", weight = "semibold", truncate = true },
		ui.text { reply.text or "", size = "small", lines = 2 },
	}
end

local function location_card(loc: any, map_enabled: boolean): Element
	local visual: Element
	if map_enabled and loc.lat and loc.lon then
		visual = ui.row {
			width = 276,
			height = 128,
			shrink = false,
			ui.map {
				center = { loc.lat, loc.lon },
				zoom = 15,
				width = 276,
				height = 128,
				pins = { { lat = loc.lat, lon = loc.lon, shape = "balloon", color = "#ef4444", pulse = loc.live ~= nil } },
			},
			loc.live and ui.row {
				class = "rich-thread-location-live",
				float = { top = 8, left = 8 },
				align = "center",
				ui.icon { name = "circle-dot", size = "small", tone = "success" },
				ui.text { loc.live, size = "small", weight = "medium" },
			},
		}
	else
		visual = ui.column {
			width = 276,
			height = 96,
			align = "center",
			justify = "center",
			gap = "small",
			style = { background = "secondary" },
			ui.icon { name = "map-pin", size = "large", tone = "accent" },
			loc.live and ui.text { loc.live, size = "small", tone = "success" },
		}
	end

	return ui.column {
		class = "rich-thread-location",
		width = 276,
		visual,
		ui.column {
			class = "rich-thread-location-foot",
			ui.text { loc.label or "Shared location", size = "small", weight = "semibold", truncate = true },
			loc.address and ui.text { loc.address, size = "small", tone = "muted", truncate = true },
		},
	}
end

local function call_card(ev: any, time_str: string?): Element
	local is_video = ev.kind == "video"
	local missed = ev.missed == true
	local title = if missed
		then (if is_video then "Missed video call" else "Missed voice call")
		elseif ev.direction == "outgoing" then (if is_video then "Outgoing video call" else "Outgoing voice call")
		else (if is_video then "Incoming video call" else "Incoming voice call")
	local icon_name = if missed
		then "phone-missed"
		elseif is_video then "video"
		elseif ev.direction == "outgoing" then "phone-outgoing"
		else "phone-incoming"
	local sub = if ev.duration then `{ev.duration}{if time_str then ` · {time_str}` else ""}` else (time_str or "")
	return ui.row {
		class = "rich-thread-call-event",
		align = "center",
		hug = true,
		ui.row {
			class = if missed then "rich-thread-call-icon-missed" else "rich-thread-call-icon",
			align = "center",
			justify = "center",
			shrink = false,
			ui.icon { name = icon_name :: any, size = "small" },
		},
		ui.column {
			gap = "none",
			ui.text { title, size = "small", weight = "semibold" },
			ui.text { sub, size = "small", tone = "muted" },
		},
	}
end

local function meta_line(props: Props, msg: any, mine: boolean): Element?
	local st = if mine and msg.state then STATES[msg.state] else nil
	if not msg.time and not st and not msg.edited then
		return nil
	end
	local failed = msg.state == "failed"
	local meta_class = if failed then { "rich-thread-meta", "rich-thread-meta-failed" } else "rich-thread-meta"
	return ui.row {
		class = meta_class,
		align = "center",
		justify = if mine then "end" else "start",
		msg.time and ui.text { msg.time, size = "small" },
		msg.edited and ui.text { "· Edited", size = "small", tone = "muted" },
		st and ui.row {
			align = "center",
			style = { gap = 3 },
			class = if st.is_read then "rich-thread-meta-read" else nil,
			tooltip = st.label,
			ui.icon { name = st.icon :: any, size = "small" },
			(failed or msg.state == "pending" or st.is_read) and ui.text { st.label, size = "small" },
		},
		failed and props.on_retry and ui.button {
			"Retry",
			small = true,
			variant = "ghost",
			msg = { cmd = props.on_retry, id = msg.id },
			to = props.provider,
		},
	}
end

return component {
	title = "Rich Thread",
	category = "Messaging",
	icon = "messages-square",
	description = "Rich 1-to-1 and small-group bubble thread supporting inline media grids, voice clips, live map locations, polls, call events, reactions, hover actions, and double-check read receipts.",
	when = "The main feed of a 1-to-1 or small-group messaging app where bubbles carry photos, voice clips, maps, polls, or reactions. For simpler plain-text 1-to-1 threads use `message-thread`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["messages"] = "oldest-first list of message tables: `{ id, mine?, sender?, text?, time?, day?, state?, reply?, media?, audio?, location?, poll?, file?, call_event?, reactions?, edited?, forwarded?, deleted? }`",
		["is_group"] = "show sender name and small avatar on incoming bubbles",
		["disappearing"] = "disappearing timer label shown in the encryption header notice (\"24h\", \"7d\", or \"off\")",
		["map_enabled"] = "render live `ui.map` inside location cards when true",
		["hovered_id"] = "currently hovered message id (reveals floating `message-actions`)",
		["revealed"] = "map of `{ [message_id] = { [tile_index] = true } }` for spoiler veils",
		["on_reply"] = "local message key sent when Reply is clicked",
		["on_edit"] = "local message key sent when Edit is clicked",
		["on_delete"] = "command name sent when Delete is clicked",
		["on_pin"] = "command name sent when Pin is clicked",
		["on_react"] = "command name sent when a reaction pill is clicked",
		["on_retry"] = "command name sent when Retry is clicked on a failed message",
		["on_audio_toggle"] = "command name for `audio-clip` play/pause (default \"audio_toggle\")",
		["on_audio_seek"] = "command name for `audio-clip` scrub (default \"audio_seek\")",
		["on_audio_speed"] = "command name for `audio-clip` speed cycle (default \"audio_speed\")",
		["on_audio_transcript"] = "command name for `audio-clip` transcript toggle (default \"audio_transcript\")",
		["on_vote"] = "command name for `poll-card` voting (default \"vote_poll\")",
		["to"] = "mod target for local UI events (hover, reply, edit, spoiler)",
		["provider"] = "provider target for data mutations (react, retry, audio, poll, pin, delete)",
	},
	styles = {
		[".rich-thread"] = { gap = 3, padding = { 12, 18 } },
		[".rich-thread-bubble"] = { radius = 16, padding = { 8, 12 }, gap = 6 },
		[".rich-thread-mine"] = { background = "accent", color = "accent-foreground" },
		[".rich-thread-theirs"] = { background = "card", color = "foreground", border = "all", border_color = "border" },
		[".rich-thread-mine-first"] = { radius = { 16, 16, 4, 16 } },
		[".rich-thread-mine-middle"] = { radius = { 16, 4, 4, 16 } },
		[".rich-thread-mine-last"] = { radius = { 16, 4, 16, 16 } },
		[".rich-thread-theirs-first"] = { radius = { 16, 16, 16, 4 } },
		[".rich-thread-theirs-middle"] = { radius = { 4, 16, 16, 4 } },
		[".rich-thread-theirs-last"] = { radius = { 4, 16, 16, 16 } },
		[".rich-thread-pending"] = { opacity = 0.72 },
		[".rich-thread-deleted"] = { background = "secondary", color = "muted-foreground", border = "all", border_color = "border" },
		[".rich-thread-sender"] = { size = "small", weight = "semibold", color = "accent" },
		[".rich-thread-forwarded"] = { size = "small", color = "muted-foreground", gap = 4 },
		[".rich-thread-forwarded-mine"] = { size = "small", color = "accent-foreground/80", gap = 4 },
		[".rich-thread-quote"] = { radius = 8, padding = { 4, 8 }, gap = 1, background = "background/55", border = "left", border_color = "accent" },
		[".rich-thread-quote-mine"] = { background = "accent-foreground/15", border_color = "accent-foreground" },
		[".rich-thread-meta"] = { gap = 4, color = "muted-foreground", padding = { 0, 6 } },
		[".rich-thread-meta-failed"] = { color = "danger" },
		[".rich-thread-meta-read"] = { color = "accent" },
		[".rich-thread-location"] = { background = "background", border = "all", border_color = "border", radius = 10, clip = true, gap = 0 },
		[".rich-thread-location-foot"] = { padding = { 8, 10 }, gap = 2 },
		[".rich-thread-location-live"] = { background = "background/85", radius = 999, padding = { 2, 8 }, gap = 5, border = "all", border_color = "border" },
		[".rich-thread-call-event"] = { background = "card", border = "all", border_color = "border", radius = 14, padding = { 8, 12 }, gap = 10 },
		[".rich-thread-call-icon"] = { width = 32, height = 32, radius = 999, background = "success/15", color = "success" },
		[".rich-thread-call-icon-missed"] = { width = 32, height = 32, radius = 999, background = "danger/15", color = "danger" },
	},
	example = {
		disappearing = "24h",
		messages = {
			{ id = "1", day = "Today", mine = false, text = "See you at platform 4!", time = "9:38" },
			{ id = "2", day = "Today", mine = true, text = "On my way with coffee", time = "9:39", state = "read" },
		},
	},
	usage = [[local rich_thread = use "rich-thread"

ui.column { scroll = true, follow = true, grow = true,
	rich_thread {
		messages = state.messages,
		disappearing = "24h",
		map_enabled = app.capabilities.map == true,
		hovered_id = state.hovered_id,
		on_reply = "reply",
		provider = "provider:relay",
	},
}]],

	build = function(props: Props)
		local messages = props.messages or {}
		local children: { Element } = {}

		local timer_note = if props.disappearing and props.disappearing ~= "off"
			then ` · Disappearing timer: {props.disappearing}`
			else ""
		table.insert(children, system_message {
			text = `Messages and calls are end-to-end encrypted{timer_note}`,
			icon = "lock",
		})

		for index, msg in messages do
			local before, after = messages[index - 1], messages[index + 1]
			local new_day = msg.day ~= nil and (before == nil or before.day ~= msg.day)
			if new_day then
				table.insert(children, date_divider { label = msg.day })
			end

			local mine = msg.mine == true
			local same_before = before ~= nil and (before.mine == true) == mine and (not props.is_group or before.sender == msg.sender)
			local same_after = after ~= nil and (after.mine == true) == mine and (not props.is_group or after.sender == msg.sender)
			local first = new_day or not same_before
			local last = after == nil or not same_after or (after.day ~= nil and after.day ~= msg.day)

			if first and not new_day and before ~= nil then
				table.insert(children, ui.row { height = 6, shrink = false })
			end

			local content: Element
			if msg.call_event then
				content = call_card(msg.call_event, msg.time)
			else
				local side = if mine then "rich-thread-mine" else "rich-thread-theirs"
				local place = if first and last then nil elseif first then "first" elseif last then "last" else "middle"
				local classes = { "rich-thread-bubble", side }
				if place then
					table.insert(classes, `{side}-{place}`)
				end
				if msg.state == "pending" then
					table.insert(classes, "rich-thread-pending")
				end
				if msg.deleted then
					classes = { "rich-thread-bubble", "rich-thread-deleted" }
				end

				local parts: { Element } = {}
				if msg.deleted then
					table.insert(parts, ui.text { "This message was deleted", size = "small", tone = "muted" })
				else
					if props.is_group and not mine and first and msg.sender then
						table.insert(parts, ui.text { msg.sender, class = "rich-thread-sender" })
					end
					if msg.forwarded then
						table.insert(parts, ui.row {
							class = if mine then "rich-thread-forwarded-mine" else "rich-thread-forwarded",
							align = "center",
							ui.icon { name = "forward", size = "small" },
							ui.text { "Forwarded", size = "small" },
						})
					end
					if msg.reply then
						table.insert(parts, quote_box(msg.reply, mine))
					end
					if msg.media and #msg.media > 0 then
						local rev = if props.revealed then props.revealed[msg.id] else nil
						table.insert(parts, media_grid {
							items = msg.media,
							width = 280,
							height = 170,
							revealed = rev,
							reveal = { reveal = msg.id },
							to = props.to,
						})
					end
					if msg.audio then
						table.insert(parts, audio_clip {
							peaks = msg.audio.peaks,
							progress = msg.audio.progress,
							duration = msg.audio.duration,
							elapsed = msg.audio.elapsed,
							playing = msg.audio.playing,
							speed = msg.audio.speed,
							transcript = msg.audio.transcript,
							transcript_open = msg.audio.transcript_open,
							width = 290,
							toggle = { cmd = props.on_audio_toggle or "audio_toggle", id = msg.id },
							seek = { cmd = props.on_audio_seek or "audio_seek", id = msg.id },
							speed_msg = { cmd = props.on_audio_speed or "audio_speed", id = msg.id },
							transcript_msg = { cmd = props.on_audio_transcript or "audio_transcript", id = msg.id },
							to = props.provider,
						})
					end
					if msg.location then
						table.insert(parts, location_card(msg.location, props.map_enabled == true))
					end
					if msg.poll then
						local total_votes = 0
						local opts: { any } = {}
						for _, opt in msg.poll.options or {} do
							total_votes += (opt.votes or 0)
							table.insert(opts, {
								id = opt.id,
								label = opt.label,
								votes = opt.votes,
								voted = opt.mine == true,
								msg = { cmd = props.on_vote or "vote_poll", id = msg.id, option = opt.id },
							})
						end
						table.insert(parts, poll_card {
							question = msg.poll.question,
							options = opts,
							multiple = msg.poll.multiple,
							total_votes = total_votes,
							width = 300,
							to = props.provider,
						})
					end
					if msg.file then
						table.insert(parts, file_card {
							name = msg.file.name,
							detail = msg.file.detail,
							width = 260,
						})
					end
					if msg.text and msg.text ~= "" then
						table.insert(parts, ui.text { msg.text, wrap = true })
					end
				end

				content = ui.column {
					class = classes,
					max_width = 420,
					hug = true,
					shrink = false,
					table.unpack(parts),
				}
			end

			local is_hovered = props.hovered_id == msg.id and not msg.deleted
			local actions_bar = if is_hovered
				then message_actions {
					quick_reactions = { "👍", "❤️", "🔥" },
					react = "quick_react",
					reply = if props.on_reply then { [props.on_reply] = { id = msg.id, author = if mine then "You" else (msg.sender or "Contact"), text = msg.text or "Attachment" } } else nil,
					pin = if props.on_pin then { cmd = props.on_pin, id = msg.id } else nil,
					edit = if mine and props.on_edit and msg.text and msg.text ~= "" then { [props.on_edit] = { id = msg.id, text = msg.text } } else nil,
					delete = if mine and props.on_delete then { cmd = props.on_delete, id = msg.id } else nil,
					to = props.to,
				}
				else nil

			local react_row = nil
			if msg.reactions and #msg.reactions > 0 and not msg.deleted then
				local items: { any } = {}
				for _, r in msg.reactions do
					table.insert(items, {
						emoji = r.emoji,
						count = r.count,
						mine = r.mine,
						msg = { cmd = props.on_react or "toggle_reaction", id = msg.id, emoji = r.emoji },
					})
				end
				react_row = reaction_bar {
					reactions = items,
					size = "small",
					to = props.provider,
				}
			end

			local own_meta = msg.state == "pending" or msg.state == "failed" or msg.call_event ~= nil or msg.edited == true
			local bubble_col = ui.column {
				gap = "none",
				align = if mine then "end" else "start",
				shrink = false,
				content,
				react_row,
				(last or own_meta) and not msg.call_event and meta_line(props, msg, mine),
			}

			local row_children: { any } = {}
			if mine then
				if actions_bar then
					table.insert(row_children, actions_bar)
				end
				table.insert(row_children, bubble_col)
			else
				if props.is_group then
					if last then
						table.insert(row_children, avatar { name = msg.sender or "?", letters = 2, shape = "circle", size = "small" })
					else
						table.insert(row_children, ui.row { width = 24, shrink = false })
					end
				end
				table.insert(row_children, bubble_col)
				if actions_bar then
					table.insert(row_children, actions_bar)
				end
			end

			table.insert(children, ui.row {
				key = `rm-{msg.id}`,
				justify = if mine then "end" else "start",
				align = "end",
				gap = "small",
				shrink = false,
				hover = true,
				pointer = { hover_msg = msg.id },
				to = props.to,
				table.unpack(row_children),
			})
		end

		return ui.column {
			class = "rich-thread",
			shrink = false,
			table.unpack(children),
		}
	end,
}
