-- A library as a wall: every title at once in a dense grid, narrowed by
-- a search, chips (unwatched, in progress, new) and a letter rail, and
-- sorted by title, date added or year.
local chips = use "chips"
local search_field = use "search-field"
local segmented = use "segmented"
local top_nav = use "top-nav"
local watch_bar = use "watch-bar"

type Props = {
	shelf: any,
	tabs: { any },
	-- What narrows it: { query, chips = { id = true }, letter, sort, limit }.
	wall: any,
	width: number,
}

local TILE = 118
local GAP = 16
local LETTERS = { "#", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z" }

local function tile(item: any)
	local progress = item.progress or 0
	return ui.column {
		width = TILE,
		msg = { open = item },
		style = { gap = 5 },
		ui.column {
			width = TILE,
			height = math.floor(TILE * 1.5),
			gap = "none",
			if item.poster
				then ui.image { src = item.poster, width = TILE, height = math.floor(TILE * 1.5), fit = "cover", style = { radius = 6 } }
				else ui.column { width = TILE, height = math.floor(TILE * 1.5), style = { radius = 6, background = "muted" } },
			item.played and ui.row {
				float = { at = "top-right", inset = 6 },
				style = { background = "#000000b0", radius = 10, padding = 3 },
				ui.icon { name = "check", size = "small", style = { color = "#ffffff" } },
			},
			item.new and not item.played and ui.row {
				float = { at = "top-left", inset = 6 },
				style = { background = "accent", radius = 4, padding = { 1, 5 } },
				ui.text { "NEW", size = "small", weight = "bold", style = { color = "#ffffff" } },
			},
			progress > 0 and progress < 1 and ui.row {
				float = { at = "bottom", inset = 6 },
				watch_bar { value = progress, width = TILE - 12, light = true },
			},
		},
		ui.text { item.title or "", size = "small", weight = "medium", truncate = true },
		ui.text {
			table.concat({ item.year and tostring(item.year) or nil, if item.kind == "Series" then "Series" else nil } :: { string }, "  ·  "),
			size = "small",
			truncate = true,
			style = { color = "muted-foreground" },
		},
	}
end

return component {
	title = "Poster Wall",
	category = "Content",
	icon = "image",
	description = "Every title of a library in a dense grid, with a search, chips, sorting and a letter rail.",
	when = "Matinee's Films and Shows in the Wall style. For a few rows of titles use `media-row`.",
	props = {
		shelf = "the library's shelf: { name, items, loading? }",
		tabs = "the top nav's tabs",
		wall = "what narrows it: { query, chips = { unwatched?, progress?, new? }, letter?, sort ('title', 'added', 'year') }; changes send { wall_query }, { toggle }, { wall_letter }, { select }, and wall-previous / wall-next for the library's pages",
		width = "the window's width",
	},
	example = { shelf = { library = "films", name = "Films", items = { { id = "1", title = "Landman", subtitle = "S2:E3 · Sticks and Stones", kind = "Episode", progress = 0.3, duration = 3000, position = 900, year = 2024 } } }, tabs = { { id = "home", label = "Home" }, { id = "films", label = "Films" } }, wall = {}, width = 1280 },
	build = function(props: Props)
		local shelf: any = props.shelf or {}
		local wall: any = props.wall or {}
		-- The library narrowed and sorted it: a library can hold more
		-- titles than one publish may.
		local items: { any } = shelf.items or {}
		local sort = wall.sort or "title"
		local width = math.max(props.width or 1280, 700) - 140
		local per_line = math.max(1, math.floor((width + GAP) / (TILE + GAP)))
		local limit = #items
		local lines: { Element } = {}
		local line: { Element } = {}
		for index, item in items do
			if index > limit then
				break
			end
			table.insert(line, tile(item))
			if #line == per_line then
				table.insert(lines, ui.row { style = { gap = GAP }, table.unpack(line) })
				line = {}
			end
		end
		if #line > 0 then
			table.insert(lines, ui.row { style = { gap = GAP }, table.unpack(line) })
		end
		local matching = shelf.matching or #items
		local page, pages = (shelf.page or 0) + 1, shelf.pages or 1
		if pages > 1 then
			table.insert(lines, ui.row {
				align = "center",
				style = { gap = 10 },
				ui.button { icon = "chevron-left", msg = "wall-previous", variant = "ghost", disabled = page <= 1, tooltip = "Page before" },
				ui.text { `Page {page} of {pages}`, size = "small", style = { color = "muted-foreground" } },
				ui.button { icon = "chevron-right", msg = "wall-next", variant = "ghost", disabled = page >= pages, tooltip = "Page after" },
			})
		end
		local counts = shelf.counts or {}
		local selected: { string } = {}
		for id, on in wall.chips or {} do
			if on then
				table.insert(selected, id)
			end
		end
		local rail: { Element } = {}
		for _, mark in LETTERS do
			table.insert(rail, ui.row {
				msg = { wall_letter = mark },
				ui.text {
					mark,
					size = "small",
					weight = if mark == wall.letter then "bold" else "normal",
					style = { color = if mark == wall.letter then "accent" else "muted-foreground" },
				},
			})
		end
		return ui.column {
			grow = true,
			gap = "none",
			top_nav { tabs = props.tabs, current = shelf.library },
			ui.column {
				grow = true,
				style = { gap = 14, padding = { 6, 28, 0, 28 } },
				ui.row {
					align = "center",
					style = { gap = 14 },
					ui.text { shelf.name or "Library", size = "title", weight = "bold" },
					ui.text { `{matching} of {shelf.total or matching}`, size = "small", style = { color = "muted-foreground" } },
					ui.spacer(),
					search_field { placeholder = "Find a title", icon = true, value = wall.query or "", change = { wall_query = true }, width = 260 },
					segmented {
						small = true,
						options = { { id = "title", label = "A–Z" }, { id = "added", label = "Added" }, { id = "year", label = "Year" } },
						selected = sort,
					},
				},
				ui.row {
					align = "center",
					chips {
						wrap = false,
						chips = {
							{ id = "unwatched", label = "Unwatched", count = counts.unwatched },
							{ id = "progress", label = "In progress", icon = "circle-play", count = counts.progress },
							{ id = "new", label = "Added this week", count = counts.new },
						},
						selected = selected,
					},
					ui.spacer(),
					(wall.letter or wall.query or #selected > 0) and ui.button { "Clear", msg = "wall-clear", variant = "ghost" },
				},
				shelf.loading and ui.text { "Loading…", style = { color = "muted-foreground" } },
				ui.row {
					grow = true,
					style = { gap = 12 },
					ui.column {
						grow = true,
						scroll = true,
						style = { gap = 22, padding = { 0, 0, 24, 0 } },
						table.unpack(lines),
					},
					ui.column { align = "center", style = { gap = 2, padding = { 4, 0 } }, table.unpack(rail) },
				},
			},
		}
	end,
}
