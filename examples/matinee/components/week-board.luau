-- A week of episodes by day: what was watched, what arrived in the
-- library, and what airs, Monday to Sunday, today highlighted.
local segmented = use "segmented"
local top_nav = use "top-nav"

type Props = {
	week: any,
	tabs: { any },
	width: number,
	-- Which entries: "all", "watched", "new" (added) or "airing".
	show: string?,
}

local function entry(item: any, width: number)
	local watched = item.state == "watched"
	return ui.column {
		msg = { open = item },
		style = { gap = 5, opacity = if watched then 0.55 else 1 },
		ui.column {
			width = width,
			height = math.floor(width * 9 / 16),
			gap = "none",
			if item.thumb or item.backdrop
				then ui.image { src = item.thumb or item.backdrop, width = width, height = math.floor(width * 9 / 16), fit = "cover", style = { radius = 6 } }
				else ui.column { width = width, height = math.floor(width * 9 / 16), style = { radius = 6, background = "muted" } },
			watched and ui.row {
				float = { at = "top-right", inset = 5 },
				style = { background = "#000000b0", radius = 10, padding = 3 },
				ui.icon { name = "check", size = "small", style = { color = "#ffffff" } },
			},
			item.state == "new" and ui.row {
				float = { at = "top-left", inset = 5 },
				style = { background = "accent", radius = 4, padding = { 1, 5 } },
				ui.text { "NEW", size = "small", weight = "bold", style = { color = "#ffffff" } },
			},
		},
		ui.text { item.title or "", size = "small", weight = "semibold", truncate = true },
		ui.text { if item.kind == "Episode" then (item.subtitle or "") else "Film", size = "small", truncate = true, style = { color = "muted-foreground" } },
		ui.text { item.when or "", size = "small", style = { color = if item.state == "airing" then "accent" else "muted-foreground" } },
	}
end

return component {
	title = "Week Board",
	category = "Content",
	icon = "layers",
	description = "A week of episodes, a column per day: watched, arrived, airing.",
	when = "Matinee's Home in the Week style, for following shows. For films use `poster-wall`.",
	props = {
		week = "the library's week: { offset, title, days = { { name, number, today, items } } }; the arrows send { week = offset }",
		show = "which entries: all (default), watched, new or airing; the switch sends { select = id }",
		tabs = "the top nav's tabs",
		width = "the window's width",
	},
	example = { week = { offset = 0, title = "30 Nov – 6 Dec", days = { { name = "Wed", number = 2, today = true, items = { { id = "1", title = "Landman", subtitle = "S2:E3 · Sticks and Stones", kind = "Episode", progress = 0.3, duration = 3000, position = 900, year = 2024 } } } } }, tabs = { { id = "home", label = "Home" }, { id = "films", label = "Films" } }, width = 1280 },
	build = function(props: Props)
		local week = props.week
		local width = math.max(props.width or 1280, 900)
		local column = math.floor((width - 48 - 6 * 4) / 7)
		local days: { Element } = {}
		local show = props.show or "all"
		local watched_films, watched_episodes = 0, 0
		for _, day in (week and week.days) or {} do
			local items: { Element } = {}
			for _, item in day.items or {} do
				if item.state == "watched" then
					if item.kind == "Movie" then
						watched_films += 1
					else
						watched_episodes += 1
					end
				end
				if show == "all" or item.state == show then
					table.insert(items, entry(item, column - 8))
				end
			end
			table.insert(days, ui.column {
				width = column,
				style = { gap = 12, padding = { 10, 4, 12, 4 }, radius = 12, background = if day.today then "accent/10" else nil },
				ui.row {
					align = "end",
					style = { gap = 6, padding = { 0, 4 } },
					ui.text { tostring(day.number), size = "title", weight = "bold", style = { color = if day.today then "accent" else nil } },
					ui.text { day.name, size = "small", style = { color = if day.today then "accent" else "muted-foreground" } },
					day.today and ui.spacer(),
					day.today and ui.badge "Today",
				},
				table.unpack(items),
			})
		end
		local offset = (week and week.offset) or 0
		return ui.column {
			grow = true,
			gap = "none",
			top_nav { tabs = props.tabs, current = "home" },
			ui.column {
				grow = true,
				style = { gap = 16, padding = { 4, 24, 0, 24 } },
				ui.row {
					align = "center",
					style = { gap = 8 },
					ui.button { icon = "chevron-left", msg = { week = offset - 1 }, variant = "ghost", tooltip = "The week before" },
					ui.text { (week and week.title) or "This week", size = "title", weight = "bold" },
					ui.button { icon = "chevron-right", msg = { week = offset + 1 }, variant = "ghost", tooltip = "The week after" },
					offset ~= 0 and ui.button { "This Week", msg = { week = 0 }, variant = "ghost" },
					ui.spacer(),
					ui.text {
						`Watched {watched_films} {if watched_films == 1 then "film" else "films"} and {watched_episodes} {if watched_episodes == 1 then "episode" else "episodes"}`,
						size = "small",
						style = { color = "muted-foreground" },
					},
					segmented {
						small = true,
						options = {
							{ id = "all", label = "All" },
							{ id = "watched", label = "Watched" },
							{ id = "new", label = "Added" },
							{ id = "airing", label = "Airing" },
						},
						selected = show,
					},
				},
				not week and ui.text { "Loading the week…", style = { color = "muted-foreground" } },
				-- A busy day runs long: the board scrolls, nothing is squeezed.
				ui.column {
					grow = true,
					scroll = true,
					ui.row { align = "start", style = { gap = 4, padding = { 0, 0, 24, 0 } }, table.unpack(days) },
				},
			},
		}
	end,
}
