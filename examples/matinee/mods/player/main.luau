-- The player: the picture fills the window, its controls in a bar under
-- it (a native video view lies above the window's drawing, so nothing can
-- float over the picture). Buttons send commands; what shows comes from
-- what `app.engine` says afterwards.
local icon_button = use "icon-button"
local scrubber = use "scrubber"
local track_panel = use "track-panel"

local TYPES = { "mkv", "mp4", "m4v", "mov", "avi", "ts", "m2ts", "webm" }
-- Horizontal room the bar's other pieces take, so the scrubber gets the rest.
local AROUND_SCRUB = 590
-- How long after resuming "Start over" stays offered, seconds.
local START_OVER_FOR = 20

local function clock(seconds: number?): string
	local total = math.max(0, math.floor(seconds or 0))
	local hours, minutes, rest = total // 3600, total // 60 % 60, total % 60
	if hours > 0 then
		return string.format("%d:%02d:%02d", hours, minutes, rest)
	end
	return string.format("%d:%02d", minutes, rest)
end

local function name(path: string?): string
	if not path then
		return "No film open"
	end
	return string.match(path, "([^/]+)$") or path
end

type State = {
	-- Where the scrubber is being dragged to, until the engine catches up.
	scrubbing: number?,
	stats: { [string]: any },
	-- The audio and subtitles panel beside the picture.
	tracks: boolean,
}

return mod<<State>> {
	region = "player",

	-- Space types text, which keys never take: a click on the picture
	-- plays and pauses instead.
	keys = {
		up = { nudge = 0.1 },
		down = { nudge = -0.1 },
		["ctrl-secondary-f"] = "fullscreen",
		["secondary-shift-m"] = "mute",
		["secondary-shift-t"] = "tracks",
		left = { skip = -10 },
		right = { skip = 10 },
		["shift-left"] = { skip = -60 },
		["shift-right"] = { skip = 60 },
		["secondary-o"] = "open",
		["secondary-["] = "back",
	} :: { [string]: any },

	init = function(previous)
		return previous or { scrubbing = nil :: number?, stats = {}, tracks = false }
	end,

	update = function(state, msg)
		if msg == "open" then
			return state,
				{
					{
						to = "app:pick",
						msg = { kind = "open", prompt = "Play", types = TYPES, reply = { picked = true } },
					},
				}
		elseif msg == "toggle" or msg == "stop" or msg == "mute" then
			return state, { { to = "provider:engine", msg = msg } }
		elseif msg == "fullscreen" then
			return state, { { to = "app:command", msg = "toggle-fullscreen" } }
		elseif msg == "tracks" then
			state.tracks = not state.tracks
			return state
		elseif msg == "back" then
			-- Stopping tells the server where it stopped; home shows it.
			return state,
				{
					{ to = "provider:engine", msg = "stop" },
					{ to = "provider:library", msg = "refresh" },
					{ to = "shell", msg = { screen = "home" } },
				}
		elseif msg == "start-over" then
			return state, { { to = "provider:engine", msg = { seek = 0 } } }
		end
		if typeof(msg) ~= "table" then
			return
		end
		if msg.picked then
			local path = msg.paths and msg.paths[1]
			if path then
				return state,
					{
						{ to = "provider:engine", msg = { open = path } },
						{ to = "shell", msg = { screen = "player" } },
					}
			end
		elseif msg.skip then
			return state, { { to = "provider:engine", msg = { skip = msg.skip } } }
		elseif msg.scrub then
			local at = msg.value or 0
			state.scrubbing = if msg.phase == "up" then nil else at
			return state, { { to = "provider:engine", msg = { seek = at } } }
		elseif msg.volume then
			return state, { { to = "provider:engine", msg = { volume = (msg.value or 0) / 100 } } }
		elseif msg.nudge then
			return state, { { to = "provider:engine", msg = { nudge = msg.nudge } } }
		elseif msg.audio then
			return state, { { to = "provider:engine", msg = { audio = msg.audio } } }
		elseif msg.subtitles then
			return state, { { to = "provider:engine", msg = { subtitles = msg.subtitles } } }
		elseif msg.stats then
			state.stats = msg
		elseif msg.stage then
			if msg.phase == "up" and (msg.clicks or 1) == 1 then
				return state, { { to = "provider:engine", msg = "toggle" } }
			end
		end
	end,

	view = function(state, app)
		local engine: any = (app :: any).engine or {}
		local link: any = (app.links or {} :: any).engine or {}
		local media: any = engine.media or {}
		local video: any = media.video or {}
		local audio: any = media.audio
		local stats: any = state.stats
		local duration = engine.duration or 0
		local position = state.scrubbing or engine.position or 0
		local playing = engine.state == "playing"
		local window: any = app.window
		local width = (window.width or 1280) - AROUND_SCRUB
		local tracks: any = media.tracks or {}
		local has_tracks = #(tracks.audio or {}) > 1 or #(tracks.subtitles or {}) > 0
		local resumed: number? = engine.resumed
		local offer_start_over = resumed ~= nil and position < resumed + START_OVER_FOR

		local status = if engine.error then engine.error
			elseif not link.connected or not engine.state then "Starting the engine…"
			else name(engine.file)

		local facts = {}
		if video.codec then
			table.insert(
				facts,
				`{string.upper(video.codec)} {video.width}×{video.height} {engine.format or ""}{if video.hdr then " HDR" else ""} · {if video.hardware then "VideoToolbox" else "software"}`
			)
		end
		if audio then
			table.insert(facts, `{string.upper(audio.codec)} {audio.channels} ch`)
		end
		if stats.fps then
			table.insert(facts, string.format("%.1f i/s shown · %d dropped", stats.fps, engine.dropped or 0))
		end

		return ui.column {
			grow = true,
			ui.row {
				class = "top-bar",
				align = "center",
				drag = true,
				ui.button { "Back", icon = "chevron-left", msg = "back", variant = "ghost" },
				ui.text { status, tone = if engine.error then "danger" else "muted", truncate = true },
				ui.spacer(),
				offer_start_over and ui.text { `Resumed at {clock(resumed)}`, class = "time" },
				offer_start_over and ui.button { "Start over", msg = "start-over", variant = "ghost" },
				ui.button { "Open…", msg = "open" },
			},
			ui.row {
				grow = true,
				gap = "none",
				ui.column {
					class = "stage",
					grow = true,
					pointer = { stage = true },
					ui.video {
						source = "matinee",
						color = video.color or "rec709",
						extended = video.hdr or false,
						filter = "linear",
						stats = { stats = true },
					},
				},
				state.tracks and track_panel { tracks = tracks, chosen = media.chosen, close = "tracks" },
			},
			ui.row {
				class = "controls",
				align = "center",
				icon_button { icon = "chevrons-left", tooltip = "Back 10 s (←)", msg = { skip = -10 } },
				icon_button {
					icon = if playing then "pause" else "play",
					tooltip = if playing then "Pause" else "Play",
					msg = "toggle",
				},
				icon_button { icon = "chevrons-right", tooltip = "Forward 10 s (→)", msg = { skip = 10 } },
				ui.text { clock(position), class = "time" },
				scrubber {
					value = position,
					max = math.max(duration, 1),
					width = math.max(width, 120),
					change = { scrub = true },
					disabled = duration <= 0,
				},
				ui.text { clock(duration), class = "time" },
				icon_button {
					icon = if engine.muted then "volume-x" else "volume-2",
					tooltip = if engine.muted then "Unmute (⇧⌘M)" else "Mute (⇧⌘M)",
					msg = "mute",
				},
				scrubber {
					value = if engine.muted then 0 else (engine.volume or 1) * 100,
					max = 100,
					width = 90,
					change = { volume = true },
				},
				icon_button {
					icon = "list",
					tooltip = "Audio & Subtitles (⇧⌘T)",
					msg = "tracks",
					active = state.tracks,
					disabled = not has_tracks,
				},
				icon_button {
					icon = if window.fullscreen then "minimize" else "maximize",
					tooltip = if window.fullscreen then "Leave full screen (⌃⌘F)" else "Full screen (⌃⌘F)",
					msg = "fullscreen",
				},
			},
			ui.row {
				class = "facts-bar",
				ui.text { table.concat(facts, "   ·   "), class = "facts" },
			},
		}
	end,
}
