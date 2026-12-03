-- feature: messaging
-- The messages between you and one person: a line for each day, bubbles
-- grouped while one sender keeps writing (yours on the right in the accent
-- colour, theirs on the left), the time under each group, and the state of
-- each of yours: pending (queued until you are both online), sent,
-- delivered or failed, with a retry. A message can quote the one it
-- replies to.

type Reply = { author: string?, text: string }

type Message = {
	id: string,
	mine: boolean?,
	text: string,
	time: string?,
	day: string?,
	state: string?,
	reply: Reply?,
}

type Props = {
	messages: { Message },
	contact: string?,
	retry: any,
	reply: any,
	pending: string?,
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

local STATES: { [string]: { icon: string, label: string } } = {
	pending = { icon = "clock", label = "Pending" },
	sent = { icon = "check", label = "Sent" },
	delivered = { icon = "circle-check", label = "Delivered" },
	read = { icon = "check-check", label = "Read" },
	failed = { icon = "circle-alert", label = "Not delivered" },
}

local function paragraphs(text: string): { Element }
	local result: { Element } = {}
	for paragraph in string.gmatch(text .. "\n\n", "(.-)\n\n") do
		if string.match(paragraph, "%S") then
			table.insert(result, ui.text { paragraph, wrap = true })
		end
	end
	return result
end

local function quote(reply: Reply, mine: boolean): Element
	return ui.column {
		class = if mine then { "message-thread-quote", "message-thread-quote-mine" } else "message-thread-quote",
		reply.author and ui.text { reply.author, class = "message-thread-quote-author", truncate = true },
		ui.text { reply.text, class = "message-thread-quote-text", lines = 2 },
	}
end

-- The muted line under a message: its time and, for yours, its state.
local function meta(props: Props, message: Message, mine: boolean): Element?
	local state = if mine and message.state then STATES[message.state] else nil
	if not message.time and not state then
		return nil
	end
	local failed = message.state == "failed"
	local tooltip = nil
	if message.state == "pending" then
		tooltip = props.pending
			or (if props.contact
				then `Waiting until you and {props.contact} are both online`
				else "Waiting until you are both online")
	end
	return ui.row {
		class = if failed then { "message-thread-meta", "message-thread-failed" } else "message-thread-meta",
		align = "center",
		justify = if mine then "end" else "start",
		message.time and ui.text { message.time, size = "small" },
		state and ui.row {
			class = "message-thread-state",
			align = "center",
			tooltip = tooltip,
			ui.icon { name = state.icon :: any, size = "small" },
			(failed or message.state == "pending") and ui.text { state.label, size = "small" },
		},
		failed and props.retry ~= nil and ui.button {
			"Retry",
			small = true,
			variant = "ghost",
			class = "message-thread-retry",
			msg = { [props.retry] = message.id },
			to = props.to,
		},
	}
end

local function bubble(props: Props, message: Message, first: boolean, last: boolean, key: string?): Element
	local mine = message.mine == true
	local side = if mine then "message-thread-mine" else "message-thread-theirs"
	-- Where it sits in its group: corners that meet a neighbour are tighter.
	local place = if first and last then nil elseif first then "first" elseif last then "last" else "middle"
	local classes = { "message-thread-bubble", side }
	if place then
		table.insert(classes, `{side}-{place}`)
	end
	if message.state == "pending" then
		table.insert(classes, "message-thread-pending")
	end
	local body = paragraphs(message.text)
	if message.reply then
		table.insert(body, 1, quote(message.reply, mine))
	end
	-- Each message keeps its state line while it is pending or failed; the
	-- others share the one under their group.
	local own = message.state == "pending" or message.state == "failed"
	return ui.column {
		key = key,
		class = "message-thread-message",
		shrink = false,
		ui.row {
			justify = if mine then "end" else "start",
			shrink = false,
			ui.column {
				class = classes,
				max_width = 420,
				hug = true,
				shrink = false,
				context = if props.reply ~= nil then { [props.reply] = message.id } else nil,
				to = props.to,
				table.unpack(body),
			},
		},
		(last or own) and meta(props, message, mine),
	}
end

return component {
	title = "Message Thread",
	category = "Messaging",
	icon = "message-square",
	description = "Messages between two people: day separators, bubbles grouped by sender, times, a reply quote, and the state of each of yours: pending, sent, delivered, or failed with a retry.",
	when = "The middle of a conversation with a person, in a scrolling column with `follow = true`, under a `contact-header` and over a `composer`. For a chat with an agent use `chat-message`; for an email use `message-header` and `markdown`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["messages"] = "oldest first: { id, text, mine? (true for yours), time? (already formatted, \"9:41\"), day? (\"Today\": a separator where it changes), state? (yours: pending | sent | delivered | failed), reply? { author?, text } (the message it answers) }",
		["contact"] = "the other person's name, for the pending tooltip",
		["pending"] = "the pending tooltip instead of \"Waiting until you and NAME are both online\"",
		["retry"] = "key of the message the Retry button of a failed one sends: { [retry] = id }; no button without it",
		["reply"] = "key of the message a right-click on a bubble sends: { [reply] = id }, to answer it",
		["to"] = "mod to send them to, if not the drawing one",
	},
	styles = {
		[".message-thread"] = { gap = 2, padding = { 12, 16 } },
		[".message-thread-day"] = { gap = 10, padding = { 12, 0, 8, 0 } },
		[".message-thread-day-line"] = { background = "border" },
		[".message-thread-day-label"] = { color = "muted-foreground", size = "small", weight = "medium" },
		[".message-thread-message"] = { gap = 2 },
		[".message-thread-bubble"] = { radius = 16, padding = { 8, 12 }, gap = 6 },
		[".message-thread-mine"] = { background = "accent", color = "accent-foreground" },
		[".message-thread-theirs"] = { background = "secondary", color = "foreground" },
		[".message-thread-mine-first"] = { radius = { 16, 16, 4, 16 } },
		[".message-thread-mine-middle"] = { radius = { 16, 4, 4, 16 } },
		[".message-thread-mine-last"] = { radius = { 16, 4, 16, 16 } },
		[".message-thread-theirs-first"] = { radius = { 16, 16, 16, 4 } },
		[".message-thread-theirs-middle"] = { radius = { 4, 16, 16, 4 } },
		[".message-thread-theirs-last"] = { radius = { 4, 16, 16, 16 } },
		[".message-thread-pending"] = { opacity = 0.7 },
		[".message-thread-quote"] = { radius = 8, padding = { 4, 8 }, gap = 1, background = "background/50", border = "left", border_color = "accent" },
		[".message-thread-quote-mine"] = { background = "accent-foreground/15", border_color = "accent-foreground" },
		[".message-thread-quote-author"] = { size = "small", weight = "semibold" },
		[".message-thread-quote-text"] = { size = "small" },
		[".message-thread-meta"] = { gap = 4, color = "muted-foreground", padding = { 0, 6 } },
		[".message-thread-state"] = { gap = 3 },
		[".message-thread-failed"] = { color = "danger" },
		[".message-thread-retry"] = { color = "danger" },
		[".message-thread-empty"] = { color = "muted-foreground", padding = 24 },
	},
	example = {
		contact = "Ana",
		retry = "retry",
		messages = {
			{ id = "1", day = "Today", text = "Are we still on for the train tomorrow?", time = "9:38" },
			{ id = "2", day = "Today", text = "Yes! 9:10 from platform 4", mine = true, state = "delivered" },
			{ id = "3", day = "Today", text = "I'll bring coffee", mine = true, time = "9:40", state = "delivered" },
			{ id = "4", day = "Today", text = "Perfect", time = "9:41", reply = { author = "You", text = "I'll bring coffee" } },
			{ id = "5", day = "Today", text = "See you there", mine = true, time = "9:42", state = "pending" },
		},
	},
	usage = [[local message_thread = use "message-thread"

ui.column { scroll = true, follow = true, grow = true,
	message_thread {
		messages = state.messages, -- { id, text, mine, time, day, state, reply }
		contact = "Ana", retry = "retry", reply = "reply",
	},
}
-- update: msg.retry is the id of a failed message to send again;
-- msg.reply the id of the one to answer.]],

	build = function(props: Props)
		local messages = props.messages or {}
		if #messages == 0 then
			return ui.column {
				class = "message-thread",
				align = "center",
				ui.text { "No messages yet", class = "message-thread-empty" },
			}
		end
		local children: { Element } = {}
		local seen: { [string]: boolean } = {}
		for index, message in messages do
			local before, after = messages[index - 1], messages[index + 1]
			local new_day = message.day ~= nil and (before == nil or before.day ~= message.day)
			if new_day then
				table.insert(children, ui.row {
					key = key_for("day", message.id, seen),
					class = "message-thread-day",
					shrink = false,
					align = "center",
					ui.row { class = "message-thread-day-line", grow = true, height = 1 },
					ui.text { message.day :: string, class = "message-thread-day-label" },
					ui.row { class = "message-thread-day-line", grow = true, height = 1 },
				})
			end
			local mine = message.mine == true
			local first = new_day or before == nil or (before.mine == true) ~= mine
			local last = after == nil or (after.mine == true) ~= mine or (after.day ~= nil and after.day ~= message.day)
			if first and not new_day and before ~= nil then
				table.insert(children, ui.row { key = key_for("gap", message.id, seen), height = 8, shrink = false })
			end
			table.insert(children, bubble(props, message, first, last, key_for("m", message.id, seen)))
		end
		return ui.column { class = "message-thread", shrink = false, table.unpack(children) }
	end,
}
