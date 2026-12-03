-- Home as a marquee: one title fills the top of the window with its
-- picture, what it is and Resume; Continue Watching rises out of its fade,
-- and the other rows follow below.
local scrim = use "scrim"
local top_nav = use "top-nav"
local watch_bar = use "watch-bar"

type Props = {
	home: any,
	tabs: { any },
	featured: number?,
	width: number,
	height: number,
}

local WHITE = "#ffffff"
local DIM = "#ffffffa6"
local GROUND = "#050505"

local function minutes(seconds: number): string
	local total = math.max(1, math.floor(seconds / 60 + 0.5))
	if total >= 60 then
		return `{total // 60} h {string.format("%02d", total % 60)}`
	end
	return `{total} min`
end

local function left(item: any): string?
	if (item.progress or 0) <= 0 or not item.duration then
		return nil
	end
	return `{minutes(item.duration - (item.position or 0))} left`
end

-- A still with its title and progress on it.
local function wide(item: any)
	return ui.column {
		width = 272,
		style = { gap = 6 },
		scrim {
			src = item.thumb or item.backdrop,
			width = 272,
			height = 153,
			radius = 10,
			msg = { open = item },
			ui.column {
				float = { at = "bottom-left", inset = 10 },
				style = { gap = 6 },
				ui.text { item.title or "", weight = "semibold", truncate = true, style = { color = WHITE } },
				(item.progress or 0) > 0 and ui.row {
					align = "center",
					style = { gap = 8 },
					watch_bar { value = item.progress, width = 120, light = true },
					ui.text { left(item) or "", size = "small", style = { color = DIM } },
				},
			},
		},
		ui.text { if item.kind == "Episode" then (item.subtitle or "") else "Film", size = "small", truncate = true, style = { color = DIM } },
	}
end

local function poster(item: any)
	return ui.column {
		width = 128,
		msg = { open = item },
		style = { gap = 6 },
		if item.poster
			then ui.image { src = item.poster, width = 128, height = 192, fit = "cover", style = { radius = 8 } }
			else ui.column { width = 128, height = 192, style = { radius = 8, background = "#202020" } },
		ui.text { item.title or "", size = "small", truncate = true, style = { color = DIM } },
	}
end

local function row(title: string, cards: { Element })
	return ui.column {
		style = { gap = 12, padding = { 18, 56, 0, 56 } },
		ui.text { title, weight = "semibold", style = { color = WHITE } },
		ui.row { scroll = "x", style = { gap = 14, padding = { 0, 0, 6, 0 } }, table.unpack(cards) },
	}
end

return component {
	title = "Marquee Home",
	category = "Content",
	icon = "image",
	description = "Home with one title filling the top, Continue Watching rising out of its fade, rows below.",
	when = "Matinee's Home in the Marquee style. For every title at once use `poster-wall`.",
	props = {
		home = "the library's home rows: { continue, next_up, latest = { { name, items } } }",
		tabs = "the top nav's tabs",
		featured = "which of the first titles is up top (1 to 4); its dots send `{ feature = n }`",
		width = "the window's width",
		height = "the window's height",
	},
	example = { home = { continue = { { id = "1", title = "Landman", subtitle = "S2:E3 · Sticks and Stones", kind = "Episode", progress = 0.3, duration = 3000, position = 900, year = 2024 } }, next_up = {}, latest = {} }, tabs = { { id = "home", label = "Home" }, { id = "films", label = "Films" } }, width = 1280, height = 800 },
	build = function(props: Props)
		local home: any = props.home or {}
		local candidates: { any } = {}
		for _, list in { home.continue or {}, home.next_up or {} } do
			for _, item in list do
				if #candidates < 4 and (item.backdrop or item.thumb) then
					table.insert(candidates, item)
				end
			end
		end
		local featured: any = candidates[math.clamp(props.featured or 1, 1, math.max(#candidates, 1))]
		local width = math.max(props.width or 1280, 900)
		local hero = math.floor(math.max(props.height or 800, 600) * 0.7)
		local continuing: { Element } = {}
		for _, item in home.continue or {} do
			table.insert(continuing, wide(item))
		end
		local dots: { Element } = {}
		for index in candidates do
			local on = candidates[index] == featured
			table.insert(dots, ui.row {
				width = if on then 18 else 6,
				height = 4,
				msg = { feature = index },
				style = { background = if on then WHITE else "#ffffff66", radius = 2 },
			})
		end
		local rows: { Element } = {}
		if #(home.next_up or {}) > 0 then
			local cards: { Element } = {}
			for _, item in home.next_up do
				table.insert(cards, wide(item))
			end
			table.insert(rows, row("Next Up", cards))
		end
		for _, latest in home.latest or {} do
			local cards: { Element } = {}
			for _, item in latest.items or {} do
				table.insert(cards, poster(item))
			end
			table.insert(rows, row(latest.name, cards))
		end
		table.insert(rows, ui.row { height = 40 })
		local kicker = if featured and featured.kind == "Episode"
			then `CONTINUE  ·  {featured.subtitle or ""}`
			elseif featured and featured.new then "NEW IN YOUR LIBRARY"
			else "CONTINUE WATCHING"
		local facts: { string } = {}
		if featured then
			for _, fact in { featured.year and tostring(featured.year), (featured.genres or {})[1], featured.duration and minutes(featured.duration) } do
				if fact then
					table.insert(facts, fact)
				end
			end
		end
		return ui.column {
			grow = true,
			scroll = true,
			gap = "none",
			style = { background = GROUND },
			scrim {
				src = featured and (featured.backdrop or featured.thumb),
				width = width,
				height = hero,
				fade = GROUND,
				from = 0.45,
				side = true,
				ui.column { float = { top = 0, left = 0, right = 0 }, top_nav { tabs = props.tabs, current = "home", dark = true } },
				featured and ui.column {
					float = { left = 56, top = 92 },
					width = math.min(520, width - 112),
					style = { gap = 12 },
					ui.text { kicker, size = "small", weight = "semibold", style = { color = "#f5c46b" } },
					ui.text { featured.title or "", size = "display", weight = "bold", style = { color = WHITE } },
					#facts > 0 and ui.text { table.concat(facts, "  ·  "), size = "small", style = { color = DIM } },
					featured.overview and ui.text { featured.overview, lines = 3, style = { color = "#ffffffd0" } },
					ui.row {
						align = "center",
						style = { gap = 10 },
						featured.play and ui.button {
							if (featured.progress or 0) > 0 then "Resume" else "Play",
							icon = "play",
							variant = "primary",
							msg = { play = featured.play },
						},
						ui.button { "Details", icon = "list", msg = { open = featured } },
					},
					(featured.progress or 0) > 0 and ui.row {
						align = "center",
						style = { gap = 10 },
						watch_bar { value = featured.progress, width = 180, light = true },
						ui.text { left(featured) or "", size = "small", style = { color = DIM } },
					},
				},
				#dots > 1 and ui.row { float = { right = 56, top = 96 }, style = { gap = 6 }, table.unpack(dots) },
				#continuing > 0 and ui.column {
					float = { left = 56, right = 0, bottom = 0 },
					style = { gap = 12 },
					ui.text { "Continue Watching", weight = "semibold", style = { color = WHITE } },
					ui.row { scroll = "x", style = { gap = 14, padding = { 0, 56, 6, 0 } }, table.unpack(continuing) },
				},
			},
			table.unpack(rows),
		}
	end,
}
