-- feature: messaging
-- Right-hand Contact Info inspector drawer for a 1-to-1 or small-group
-- conversation: avatar and handle, quick audio/video/mute/pin actions, safety
-- number status, disappearing messages timer, read receipts toggle, shared
-- media summary, groups in common, archive and block.

local avatar = use "avatar"
local pill = use "pill"
local switch = use "switch"

type Props = {
	chat: any,
	close: any,
	call_audio: any,
	call_video: any,
	toggle_mute: any,
	toggle_pin: any,
	toggle_archive: any,
	open_safety: any,
	set_disappearing: string?,
	toggle_receipts: any,
	block: any,
	to: string?,
}

local TIMERS: { { id: string, label: string } } = {
	{ id = "off", label = "Off" },
	{ id = "5m", label = "5m" },
	{ id = "24h", label = "24h" },
	{ id = "7d", label = "7d" },
}

local function quick_action(icon: string, label: string, msg: any, to: string?): Element
	return ui.column {
		class = "contact-inspector-qbtn",
		grow = true,
		align = "center",
		msg = msg,
		to = to,
		ui.icon { name = icon :: any, size = "small" },
		ui.text { label, size = "small" },
	}
end

return component {
	title = "Contact Inspector",
	category = "Messaging",
	icon = "user",
	description = "Right-hand 1-to-1 contact info drawer: profile, call/mute/pin actions, safety number, disappearing timer, read receipts, shared media summary, groups in common, archive and block.",
	when = "Beside a `message-thread` or `rich-thread` in a 1-to-1 messaging app. For a Slack-style channel inspector use `channel-details`; for a compact hover popover use `profile-card`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["chat"] = "conversation table: `{ id, name, handle?, phone?, bio?, color?, avatar?, verified?, muted?, pinned?, archived?, is_group?, disappearing?, read_receipts?, groups_in_common?, messages? }`",
		["close"] = "message sent when the close button is clicked",
		["call_audio"] = "message sent for Audio call",
		["call_video"] = "message sent for Video call",
		["toggle_mute"] = "message sent for Mute toggle",
		["toggle_pin"] = "message sent for Pin toggle",
		["toggle_archive"] = "message sent for Archive toggle",
		["open_safety"] = "message sent when the Safety Number row is clicked",
		["set_disappearing"] = "command name sent with disappearing timer `value` (`{ cmd = ..., value = \"24h\" }`)",
		["toggle_receipts"] = "message sent when the Read receipts switch toggles",
		["block"] = "message sent when Block is clicked",
		["to"] = "mod or provider to send messages to, if not the drawing one",
	},
	styles = {
		[".contact-inspector"] = { background = "background", border = "left", border_color = "border" },
		[".contact-inspector-head"] = { padding = { 11, 14 }, border = "bottom", border_color = "border" },
		[".contact-inspector-section"] = { padding = { 12, 14 }, border = "bottom", border_color = "border", gap = 8 },
		[".contact-inspector-row"] = { padding = { 7, 10 }, radius = 8, background = "card", border = "all", border_color = "border", gap = 8 },
		[".contact-inspector-row:hover"] = { background = "list-hover" },
		[".contact-inspector-qbtn"] = { padding = { 8, 10 }, radius = 9, background = "card", border = "all", border_color = "border", gap = 4 },
		[".contact-inspector-qbtn:hover"] = { border_color = "accent/50", background = "accent/10" },
		[".contact-inspector-thumb"] = { radius = 8, background = "card", border = "all", border_color = "border", padding = 6 },
	},
	example = {
		chat = {
			id = "ana",
			name = "Ana Souza",
			handle = "@ana.souza",
			phone = "+41 79 412 88 01",
			bio = "Product designer in Zurich.",
			color = "#3b82f6",
			verified = true,
			disappearing = "24h",
			read_receipts = true,
			groups_in_common = { "Weekend Cabin" },
			messages = {},
		},
		close = "close",
	},
	usage = [[local contact_inspector = use "contact-inspector"

contact_inspector {
	chat = state.active,
	close = "close-drawer",
	open_safety = "open-safety",
	set_disappearing = "set_disappearing",
	toggle_receipts = "toggle-receipts",
}]],

	build = function(props: Props)
		local chat = props.chat
		if not chat then
			return ui.column {
				class = "contact-inspector",
				grow = true,
				align = "center",
				justify = "center",
				ui.text { "Select a conversation", tone = "muted" },
			}
		end

		local media_count = 0
		local audio_count = 0
		local location_count = 0
		for _, m in chat.messages or {} do
			if m.media then
				media_count += #m.media
			end
			if m.audio then
				audio_count += 1
			end
			if m.location then
				location_count += 1
			end
		end

		local timer_buttons: { Element } = {}
		local active_timer = chat.disappearing or "off"
		for _, t in TIMERS do
			table.insert(timer_buttons, ui.button {
				t.label,
				small = true,
				variant = if active_timer == t.id then "primary" else "outline",
				msg = { cmd = props.set_disappearing or "set_disappearing", value = t.id },
				to = props.to,
			})
		end

		local groups: { Element } = {}
		for _, g in chat.groups_in_common or {} do
			table.insert(groups, ui.row {
				class = "contact-inspector-row",
				align = "center",
				ui.icon { name = "users", size = "small", tone = "muted" },
				ui.text { g, size = "small", truncate = true },
			})
		end

		return ui.column {
			class = "contact-inspector",
			grow = true,
			gap = "none",
			ui.row {
				class = "contact-inspector-head",
				align = "center",
				shrink = false,
				ui.text { if chat.is_group then "Group Info" else "Contact Info", weight = "semibold" },
				ui.spacer(),
				props.close ~= nil and ui.button {
					icon = "close",
					variant = "ghost",
					small = true,
					msg = props.close,
					to = props.to,
				},
			},
			ui.column {
				scroll = true,
				grow = true,
				gap = "none",
				ui.column {
					class = "contact-inspector-section",
					align = "center",
					shrink = false,
					ui.row {
						justify = "center",
						avatar { name = chat.name, letters = 2, src = chat.avatar, color = chat.color, shape = "circle", size = "xlarge" },
					},
					ui.text { chat.name, weight = "semibold" },
					chat.handle and ui.text { chat.handle, size = "small", tone = "muted" },
					chat.phone and ui.text { chat.phone, size = "small", tone = "muted" },
					chat.bio and ui.text { chat.bio, size = "small", tone = "muted", wrap = true },
					ui.row {
						gap = "small",
						style = { width = 252, padding = { top = 4 } },
						quick_action("phone", "Audio", props.call_audio, props.to),
						quick_action("video", "Video", props.call_video, props.to),
						quick_action(if chat.muted then "bell" else "bell-off", if chat.muted then "Unmute" else "Mute", props.toggle_mute, props.to),
						quick_action(if chat.pinned then "pin-off" else "pin", if chat.pinned then "Unpin" else "Pin", props.toggle_pin, props.to),
					},
				},

				ui.column {
					class = "contact-inspector-section",
					shrink = false,
					ui.text { "Privacy & Security", size = "small", weight = "semibold", tone = "muted" },
					not chat.is_group and ui.row {
						class = "contact-inspector-row",
						align = "center",
						msg = props.open_safety,
						to = props.to,
						ui.icon {
							name = if chat.verified then "shield" else "triangle-alert",
							size = "small",
							tone = if chat.verified then "success" else "warning",
						},
						ui.text { "Safety Number", size = "small" },
						ui.spacer(),
						pill {
							label = if chat.verified then "Verified" else "Verify",
							tone = if chat.verified then "success" else "warning",
						},
					},
					ui.column {
						gap = "small",
						ui.row {
							align = "center",
							gap = "small",
							ui.icon { name = "timer", size = "small", tone = "muted" },
							ui.text { "Disappearing Messages", size = "small" },
						},
						ui.row { gap = "small", wrap = true, table.unpack(timer_buttons) },
					},
					switch {
						on = chat.read_receipts ~= false,
						label = "Read receipts",
						description = "Share when you have read messages",
						small = true,
						msg = props.toggle_receipts,
						to = props.to,
					},
				},

				ui.column {
					class = "contact-inspector-section",
					shrink = false,
					ui.text { "Shared Media & Items", size = "small", weight = "semibold", tone = "muted" },
					ui.row {
						gap = "small",
						ui.column {
							class = "contact-inspector-thumb",
							grow = true,
							align = "center",
							ui.icon { name = "image", size = "small", tone = "accent" },
							ui.text { if media_count == 1 then "1 photo" else `{media_count} photos`, size = "small", tone = "muted" },
						},
						ui.column {
							class = "contact-inspector-thumb",
							grow = true,
							align = "center",
							ui.icon { name = "headphones", size = "small", tone = "accent" },
							ui.text { `{audio_count} voice`, size = "small", tone = "muted" },
						},
						ui.column {
							class = "contact-inspector-thumb",
							grow = true,
							align = "center",
							ui.icon { name = "map-pin", size = "small", tone = "accent" },
							ui.text { if location_count == 1 then "1 map" else `{location_count} maps`, size = "small", tone = "muted" },
						},
					},
				},

				#groups > 0 and ui.column {
					class = "contact-inspector-section",
					shrink = false,
					ui.text { `Groups in Common ({#groups})`, size = "small", weight = "semibold", tone = "muted" },
					table.unpack(groups),
				},

				ui.column {
					class = "contact-inspector-section",
					shrink = false,
					props.toggle_archive ~= nil and ui.button {
						if chat.archived then "Unarchive Conversation" else "Archive Conversation",
						icon = "archive",
						variant = "outline",
						small = true,
						msg = props.toggle_archive,
						to = props.to,
					},
					not chat.is_group and props.block ~= nil and ui.button {
						`Block {chat.name}`,
						icon = "ban",
						variant = "danger",
						small = true,
						msg = props.block,
						to = props.to,
					},
				},
			},
		}
	end,
}
