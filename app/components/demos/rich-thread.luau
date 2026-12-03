-- Rich 1-to-1 bubble thread with media spoilers, voice note, call event, reactions, and read receipts.
local rich_thread = use "rich-thread"

type State = { hovered_id: string?, revealed: { [string]: { [number]: boolean } }, playing: boolean }

local PEAKS: { number } = { 0.25, 0.55, 0.80, 0.45, 0.90, 0.65, 0.35, 0.72, 0.88, 0.50, 0.40, 0.68 }

return mod<<State>> {
	init = function(previous)
		return previous or { hovered_id = nil, revealed = {}, playing = false }
	end,

	update = function(state, msg)
		if type(msg) == "table" then
			if msg.hover_msg then
				state.hovered_id = if msg.phase == "leave" then nil else msg.hover_msg
			elseif msg.reveal and msg.index then
				local map = state.revealed[msg.reveal] or {}
				map[msg.index] = not map[msg.index]
				state.revealed[msg.reveal] = map
			elseif msg.cmd == "audio_toggle" then
				state.playing = not state.playing
			end
		end
	end,

	view = function(state)
		return ui.column {
			width = 480,
			rich_thread {
				disappearing = "24h",
				hovered_id = state.hovered_id,
				revealed = state.revealed,
				on_reply = "reply",
				messages = {
					{
						id = "1",
						day = "Today",
						mine = false,
						sender = "Ana Souza",
						text = "Booked seats in coach 3 — tap the spoiler to peek!",
						time = "9:38",
						media = {
							{ alt = "Platform map", kind = "image" },
							{ alt = "Dessert surprise", kind = "image", spoiler = true },
						},
						reactions = { { emoji = "🔥", count = 1, mine = true } },
					},
					{
						id = "2",
						day = "Today",
						mine = true,
						text = "On my way with coffee!",
						time = "9:39",
						state = "read",
						reply = { author = "Ana Souza", text = "Booked seats in coach 3" },
					},
					{
						id = "3",
						day = "Today",
						mine = true,
						text = "",
						time = "9:40",
						state = "read",
						audio = {
							duration = 18,
							elapsed = 7,
							progress = 0.39,
							playing = state.playing,
							speed = 1.5,
							peaks = PEAKS,
						},
					},
					{
						id = "4",
						day = "Today",
						mine = false,
						text = "",
						time = "9:41",
						call_event = { kind = "video", direction = "incoming", duration = "12m 04s" },
					},
				},
			},
		}
	end,
}
