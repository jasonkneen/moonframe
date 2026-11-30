-- Five conversations: click one to open it, which marks it read. The
-- switch takes Kenji online and back.
local conversation_list = use "conversation-list"
local switch = use "switch"

type State = { open: string, read: { [string]: boolean }, kenji: boolean }

return mod<<State>> {
	init = function(previous)
		return previous or { open = "ana", read = {}, kenji = false }
	end,

	update = function(state, msg)
		if msg == "kenji" then
			state.kenji = not state.kenji
		elseif typeof(msg) == "table" and msg.select then
			state.open = msg.select
			state.read[msg.select] = true
		end
	end,

	view = function(state)
		local function unread(id: string, count: number): number?
			return if state.read[id] then nil else count
		end
		return ui.column {
			gap = "normal",
			width = 340,
			switch { label = "Kenji online", on = state.kenji, msg = "kenji", small = true },
			conversation_list {
				selected = state.open,
				conversations = {
					{ id = "ana", name = "Ana Souza", preview = "See you at the station at nine", time = "9:41", online = true, verified = true },
					{ id = "kenji", name = "Kenji Mori", preview = "I sent the photos from Saturday", time = "9:12", unread = unread("kenji", 3), online = state.kenji },
					{ id = "lea", name = "Léa Martin", preview = "Thanks, that works for me", time = "Tue", mine = true, online = true },
					{ id = "omar", name = "Omar Haddad", preview = "Can you check the second page?", time = "Mon", draft = true },
					{ id = "priya", name = "Priya Nair", preview = "Happy birthday!! 🎉", time = "Oct 3", unread = unread("priya", 12), verified = true },
				},
			},
		}
	end,
}
