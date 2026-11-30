-- feature: messaging
-- The conversations of a messaging app, one row each: the contact's avatar
-- with a dot for online or offline, the name and the time of the last
-- message, a line of its preview, and how many are unread. The app feeds
-- the rows and opens the one a click picks.

local avatar = use "avatar"
local count_bubble = use "count-bubble"

type Conversation = {
	id: string,
	name: string,
	preview: string?,
	time: string?,
	unread: number?,
	online: boolean?,
	avatar: string?,
	color: string?,
	mine: boolean?,
	draft: boolean?,
	verified: boolean?,
}

type Props = {
	conversations: { Conversation },
	selected: string?,
	event: string?,
	empty: string?,
	to: string?,
}

-- A key for the element of `id` among its siblings: the id itself when it
-- is plain and short enough for one (letters, digits, - and _, up to 64
-- with the prefix), else a hash of it. `seen` drops a second element with
-- the same key, which would make the two swap their state.
local function key_for(prefix: string, id: string, seen: { [string]: boolean }): string?
	local key: string
	if #id <= 62 - #prefix and string.match(id, "^[%w_-]+$") then
		key = `{prefix}-{id}`
	else
		local value = 5381
		for index = 1, #id do
			value = (value * 33 + string.byte(id, index)) % 4294967296
		end
		key = string.format("%s_%08x", prefix, value)
	end
	if seen[key] then
		return nil
	end
	seen[key] = true
	return key
end

local function row(props: Props, item: Conversation, key: string?): Element
	local unread = (item.unread or 0) > 0
	local selected = props.selected == item.id
	local preview = item.preview
	if preview and item.draft then
		preview = "Draft: " .. preview
	elseif preview and item.mine then
		preview = "You: " .. preview
	end
	return ui.row {
		key = key,
		class = "conversation-list-row",
		align = "center",
		selected = selected,
		msg = { [props.event or "select"] = item.id },
		to = props.to,
		ui.row {
			gap = "none",
			shrink = false,
			avatar { name = item.name, letters = 2, src = item.avatar, color = item.color, shape = "circle", size = "large" },
			ui.row {
				class = if item.online then { "conversation-list-presence", "conversation-list-online" } else "conversation-list-presence",
				width = 10,
				height = 10,
				float = { bottom = -1, right = -1 },
				tooltip = if item.online then "Online" else "Offline",
			},
		},
		ui.column {
			class = "conversation-list-body",
			grow = true,
			ui.row {
				align = "center",
				class = "conversation-list-line",
				ui.text {
					item.name,
					class = if unread then { "conversation-list-name", "conversation-list-name-unread" } else "conversation-list-name",
					truncate = true,
				},
				item.verified and ui.icon { name = "shield", size = "small", class = "conversation-list-verified", tooltip = "Verified" },
				ui.spacer(),
				item.time and ui.text {
					item.time,
					class = if unread then { "conversation-list-time", "conversation-list-time-unread" } else "conversation-list-time",
				},
			},
			ui.row {
				align = "center",
				class = "conversation-list-line",
				ui.text {
					preview or "",
					class = if item.draft then "conversation-list-draft" else "conversation-list-preview",
					truncate = true,
				},
				ui.spacer(),
				unread and count_bubble { count = item.unread :: number },
			},
		},
	}
end

return component {
	title = "Conversation List",
	category = "Messaging",
	icon = "messages-square",
	description = "Conversations with people, one row each: avatar with an online or offline dot, name, time of the last message, a preview line and the unread count; the open one is highlighted.",
	when = "The left column of a messaging app, beside a `contact-header`, a `message-thread` and a `composer`. For an inbox of mail use `mail-row`; for chats with agents use `t3-sessions`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["conversations"] = "the rows: { id, name, preview?, time? (already formatted, \"9:41\", \"Tue\"), unread? (a count), online?, avatar? (an image file), color?, mine? (the last message is yours: \"You: \" before it), draft? (the preview is an unsent draft), verified? (a shield after the name) }",
		["selected"] = "the id of the open conversation",
		["event"] = "key of the message a click sends, default \"select\": { select = id }",
		["empty"] = "text shown when there are no conversations (default \"No conversations yet\")",
		["to"] = "mod to send clicks to, if not the drawing one",
	},
	styles = {
		[".conversation-list"] = { gap = 2 },
		[".conversation-list-row"] = { padding = { 8, 10 }, gap = 10, radius = 10 },
		[".conversation-list-row:hover"] = { background = "list-hover" },
		[".conversation-list-row:selected"] = { background = "accent/12" },
		[".conversation-list-body"] = { gap = 2 },
		[".conversation-list-line"] = { gap = 6 },
		[".conversation-list-name"] = { weight = "medium" },
		[".conversation-list-name-unread"] = { weight = "bold" },
		[".conversation-list-verified"] = { color = "success" },
		[".conversation-list-time"] = { color = "muted-foreground", size = "small" },
		[".conversation-list-time-unread"] = { color = "accent", weight = "medium" },
		[".conversation-list-preview"] = { color = "muted-foreground" },
		[".conversation-list-draft"] = { color = "warning" },
		[".conversation-list-presence"] = { radius = 999, border = "all", border_color = "background", background = "muted-foreground/50" },
		[".conversation-list-online"] = { background = "success" },
		[".conversation-list-empty"] = { color = "muted-foreground", padding = 16 },
	},
	example = {
		selected = "ana",
		conversations = {
			{ id = "ana", name = "Ana Souza", preview = "See you at the station at nine", time = "9:41", online = true, verified = true },
			{ id = "kenji", name = "Kenji Mori", preview = "I sent the photos from Saturday", time = "Tue", unread = 3 },
			{ id = "lea", name = "Léa Martin", preview = "Thanks, that works for me", time = "Mon", mine = true, online = true },
		},
	},
	usage = [[local conversation_list = use "conversation-list"

ui.column { scroll = true, grow = true,
	conversation_list {
		conversations = state.conversations, -- { id, name, preview, time, unread, online }
		selected = state.open,
	},
}
-- update: msg.select is the id of the conversation to open.]],

	build = function(props: Props)
		local conversations = props.conversations or {}
		if #conversations == 0 then
			return ui.column {
				class = "conversation-list",
				ui.text { props.empty or "No conversations yet", class = "conversation-list-empty" },
			}
		end
		local rows: { Element } = {}
		local seen: { [string]: boolean } = {}
		for _, item in conversations do
			table.insert(rows, row(props, item, key_for("c", item.id, seen)))
		end
		return ui.column { class = "conversation-list", table.unpack(rows) }
	end,
}
