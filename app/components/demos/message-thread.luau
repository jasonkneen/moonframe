-- A morning's messages with Ana. A failed message has a Retry, which queues
-- it again; "Ana comes online" delivers whatever waits. Right-click a bubble
-- to answer it.
local message_thread = use "message-thread"

type Message = { id: string, mine: boolean?, text: string, time: string?, day: string?, state: string?, reply: any }
type State = { messages: { Message }, replying: string? }

local function fresh(): { Message }
	return {
		{ id = "1", day = "Yesterday", text = "Did you get the tickets?", time = "18:02" },
		{ id = "2", day = "Yesterday", text = "Yes, two for the 9:10", mine = true, time = "18:05", state = "delivered" },
		{ id = "3", day = "Today", text = "Morning! Still on for the train?", time = "8:31" },
		{ id = "4", day = "Today", text = "I'll be a few minutes late\n\nSave me a seat by the window", time = "8:32" },
		{ id = "5", day = "Today", text = "Of course", mine = true, state = "delivered" },
		{ id = "6", day = "Today", text = "I'll bring coffee", mine = true, time = "8:40", state = "sent" },
		{ id = "7", day = "Today", text = "Perfect", time = "8:41", reply = { author = "You", text = "I'll bring coffee" } },
		{ id = "8", day = "Today", text = "Platform 4, carriage 7", mine = true, time = "8:44", state = "failed" },
		{ id = "9", day = "Today", text = "See you there", mine = true, time = "8:45", state = "pending" },
	}
end

return mod<<State>> {
	init = function(previous)
		return previous or { messages = fresh() }
	end,

	update = function(state, msg)
		if msg == "online" then
			for _, message in state.messages do
				if message.state == "pending" or message.state == "sent" then
					message.state = "delivered"
				end
			end
		elseif msg == "reset" then
			state.messages = fresh()
			state.replying = nil
		elseif typeof(msg) == "table" and msg.retry then
			for _, message in state.messages do
				if message.id == msg.retry then
					message.state = "pending"
				end
			end
		elseif typeof(msg) == "table" and msg.reply then
			state.replying = msg.reply
		end
	end,

	view = function(state)
		local replying = nil
		for _, message in state.messages do
			if message.id == state.replying then
				replying = message.text
			end
		end
		return ui.column {
			gap = "normal",
			width = 440,
			ui.row {
				gap = "small",
				ui.button { "Ana comes online", icon = "wifi", small = true, msg = "online" },
				ui.button { "Reset", small = true, variant = "outline", msg = "reset" },
			},
			replying and ui.text { `Replying to “{replying}”`, size = "small", tone = "muted" },
			ui.column {
				height = 520,
				scroll = true,
				follow = true,
				message_thread { messages = state.messages, contact = "Ana", retry = "retry", reply = "reply" },
			},
		}
	end,
}
