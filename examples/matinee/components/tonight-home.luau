-- Home as tonight: one big thing to resume, the queue after it (what is in
-- progress, then the next episodes), and a short strip of what is new.
local scrim = use "scrim"
local top_nav = use "top-nav"
local watch_bar = use "watch-bar"

type Props = {
	home: any,
	tabs: { any },
	width: number,
	-- Seconds since midnight, for "ends at".
	clock: number?,
}

local WHITE = "#ffffff"
local DIM = "#ffffffa6"

local function minutes(seconds: number): string
	local total = math.max(1, math.floor(seconds / 60 + 0.5))
	if total >= 60 then
		return `{total // 60} h {string.format("%02d", total % 60)}`
	end
	return `{total} min`
end

local function remaining(item: any): number
	return math.max(0, (item.duration or 0) - (item.position or 0))
end

local function queued(number: number, item: any)
	return ui.row {
		align = "center",
		msg = { open = item },
		style = { gap = 12, padding = { 8, 10 }, radius = 10, background = if number == 1 then "muted-foreground/8" else nil },
		ui.row { width = 18, ui.text { tostring(number), size = "title", weight = "bold", style = { color = "muted-foreground/60" } } },
		if item.thumb or item.backdrop
			then ui.image { src = item.thumb or item.backdrop, width = 112, height = 63, fit = "cover", style = { radius = 6 } }
			else ui.column { width = 112, height = 63, style = { radius = 6, background = "muted" } },
		ui.column {
			grow = true,
			style = { gap = 2 },
			ui.text { item.title or "", weight = "semibold", truncate = true },
			ui.text { if item.kind == "Episode" then (item.subtitle or "") else "Film", size = "small", truncate = true, style = { color = "muted-foreground" } },
			ui.text {
				if (item.progress or 0) > 0 then `{minutes(remaining(item))} left` else minutes(item.duration or 0),
				size = "small",
				style = { color = "muted-foreground" },
			},
		},
		item.play and ui.button { icon = "play", msg = { play = item.play }, variant = "ghost", tooltip = "Play" },
	}
end

return component {
	title = "Tonight Home",
	category = "Content",
	icon = "circle-play",
	description = "Home as one big title to resume, the queue after it, and what is new this week.",
	when = "Matinee's Home in the Tonight style. For a cinematic hero with rows use `marquee-home`.",
	props = {
		home = "the library's home rows",
		tabs = "the top nav's tabs",
		width = "the window's width",
		clock = "seconds since midnight, for when the queue ends",
	},
	example = { home = { continue = { { id = "1", title = "Landman", subtitle = "S2:E3 · Sticks and Stones", kind = "Episode", progress = 0.3, duration = 3000, position = 900, year = 2024 } }, next_up = {}, latest = {} }, tabs = { { id = "home", label = "Home" }, { id = "films", label = "Films" } }, width = 1280, clock = 75600 },
	build = function(props: Props)
		local home: any = props.home or {}
		local queue: { any } = {}
		local seen: { [string]: boolean } = {}
		for _, list in { home.continue or {}, home.next_up or {} } do
			for _, item in list do
				if not seen[item.id] and item.play then
					seen[item.id] = true
					table.insert(queue, item)
				end
			end
		end
		local first: any = queue[1]
		local total = 0
		local rows: { Element } = {}
		for index, item in queue do
			total += remaining(item)
			if index > 1 and index <= 6 then
				table.insert(rows, queued(index - 1, item))
			end
		end
		local fresh: { Element } = {}
		for _, latest in home.latest or {} do
			for _, item in latest.items or {} do
				if #fresh < 10 and item.poster then
					table.insert(fresh, ui.column {
						msg = { open = item },
						ui.image { src = item.poster :: string, width = 104, height = 156, fit = "cover", style = { radius = 6 } },
					})
				end
			end
		end
		local width = math.max(props.width or 1280, 900)
		local big = math.floor(math.min(720, (width - 96) * 0.58))
		local clock = props.clock or 0
		local function at(seconds: number): string
			local time = (clock + seconds) % 86400
			return string.format("%02d:%02d", time // 3600, time // 60 % 60)
		end
		return ui.column {
			grow = true,
			gap = "none",
			top_nav { tabs = props.tabs, current = "home" },
			ui.column {
				grow = true,
				scroll = true,
				style = { gap = 22, padding = { 6, 48, 24, 48 } },
				ui.text { if first then "Pick up where you left off" else "Nothing in progress", size = "headline", weight = "bold" },
				first and ui.row {
					style = { gap = 28 },
					scrim {
						src = first.backdrop or first.thumb,
						width = big,
						height = math.floor(big * 9 / 16),
						radius = 16,
						msg = { open = first },
						ui.column {
							float = { left = 28, right = 28, bottom = 24 },
							style = { gap = 10 },
							ui.text { first.title or "", size = "headline", weight = "bold", style = { color = WHITE } },
							ui.text { if first.kind == "Episode" then (first.subtitle or "") else (first.year and tostring(first.year) or "Film"), style = { color = DIM } },
							(first.progress or 0) > 0 and ui.row {
								align = "center",
								style = { gap = 10 },
								watch_bar { value = first.progress, width = math.floor(big * 0.5), light = true },
								ui.text { `{minutes(remaining(first))} left  ·  ends at {at(remaining(first))}`, size = "small", style = { color = DIM } },
							},
							ui.row {
								style = { gap = 10 },
								ui.button { if (first.progress or 0) > 0 then "Resume" else "Play", icon = "play", variant = "primary", msg = { play = first.play } },
								(first.progress or 0) > 0 and ui.button { "Start Over", msg = { play = first.play, over = true } },
								ui.button { "Details", msg = { open = first } },
							},
						},
					},
					ui.column {
						grow = true,
						style = { gap = 6 },
						ui.text { "Then", weight = "semibold" },
						ui.column { style = { gap = 6 }, table.unpack(rows) },
						ui.spacer(),
						#queue > 1 and ui.text { `All of it runs {minutes(total)}  ·  done by {at(total)}`, size = "small", style = { color = "muted-foreground" } },
					},
				},
				#fresh > 0 and ui.column {
					style = { gap = 10 },
					ui.text { "Or something new", weight = "semibold" },
					ui.row { scroll = "x", style = { gap = 14 }, table.unpack(fresh) },
				},
			},
		}
	end,
}
