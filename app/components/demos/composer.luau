-- Messages to Ana: while she is offline the field says so and, with "Hold
-- until online" off, sending is off too; with it on, messages queue.
local composer = use "composer"
local switch = use "switch"

type State = { online: boolean, queue: boolean, draft: string, sent: { string } }

return mod<<State>> {
	init = function(previous)
		return previous or { online = false, queue = true, draft = "", sent = {} }
	end,

	update = function(state, msg)
		if msg == "online" then
			state.online = not state.online
		elseif msg == "queue" then
			state.queue = not state.queue
		elseif typeof(msg) == "table" and msg.msg == "type" then
			state.draft = msg.value
		elseif msg == "send" or (typeof(msg) == "table" and msg.msg == "send") then
			local text = if typeof(msg) == "table" and msg.value then msg.value else state.draft
			if string.match(text, "%S") then
				table.insert(state.sent, if state.online then text else text .. "  (pending)")
			end
			state.draft = ""
		end
	end,

	view = function(state)
		local offline = not state.online
		local sent: { any } = {}
		for _, text in state.sent do
			table.insert(sent, ui.text { text, size = "small", tone = "muted" })
		end
		return ui.column {
			gap = "normal",
			width = 440,
			ui.row {
				gap = "large",
				switch { label = "Ana online", on = state.online, msg = "online", small = true },
				switch { label = "Hold until online", on = state.queue, msg = "queue", small = true },
			},
			ui.column { gap = "small", table.unpack(sent) },
			composer {
				id = "demo-message",
				value = state.draft,
				placeholder = "Message Ana",
				multiline = true,
				change = "type",
				submit = "send",
				send = "send",
				disabled = offline and not state.queue,
				reason = if not offline
					then nil
					elseif state.queue then "Ana is offline: messages wait here until you are both online"
					else "Ana is offline: messages are delivered only while you are both online",
			},
		}
	end,
}
