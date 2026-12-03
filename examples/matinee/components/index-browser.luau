-- A keyboard-first split: titles in groups down the left, the chosen one
-- whole on the right (picture, facts, Resume, seasons and episodes).
-- ↑ and ↓ move through the list, Enter plays.
local key_hints = use "key-hints"
local pager_row = use "pager-row"
local scrim = use "scrim"
local segmented = use "segmented"
local watch_bar = use "watch-bar"

type Props = {
	groups: { any },
	selected: string?,
	detail: any,
	width: number,
	-- What the top shows: Home and the libraries, as the top nav does.
	tabs: { any },
	current: string?,
	-- A library sent a page at a time: { page (from 0), pages }.
	paging: any,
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

local function sub(item: any): string
	-- A show's run time and progress say nothing: its unwatched episodes do.
	if item.kind == "Series" then
		local unplayed = item.unplayed or 0
		return table.concat({ item.year and tostring(item.year) or nil, if unplayed > 0 then `{unplayed} unwatched` else nil } :: { string }, " · ")
	end
	if (item.progress or 0) > 0 and item.duration then
		return `{if item.kind == "Episode" then (item.subtitle or "") .. " · " else ""}{minutes(item.duration - (item.position or 0))} left`
	end
	if item.kind == "Episode" then
		return item.subtitle or ""
	end
	return table.concat({ item.year and tostring(item.year) or nil, item.duration and minutes(item.duration) or nil } :: { string }, " · ")
end

local function row(item: any, chosen: boolean)
	local progress = item.progress or 0
	return ui.row {
		align = "center",
		msg = { pick = item },
		style = { gap = 10, padding = { 5, 10 }, radius = 8, margin = { left = 8, right = 8 }, background = if chosen then "accent/15" else nil },
		if item.poster
			then ui.image { src = item.poster, width = 30, height = 45, fit = "cover", style = { radius = 4 } }
			else ui.column { width = 30, height = 45, style = { radius = 4, background = "muted" } },
		ui.column {
			grow = true,
			style = { gap = 1 },
			ui.text { item.title or "", weight = if chosen then "semibold" else "medium", truncate = true, style = { color = if chosen then "accent" else nil } },
			ui.text { sub(item), size = "small", truncate = true, style = { color = "muted-foreground" } },
		},
		item.played and ui.icon { name = "check", size = "small", style = { color = "muted-foreground" } },
		item.kind ~= "Series" and progress > 0 and progress < 1 and ui.text { `{math.floor(progress * 100)}%`, size = "small", style = { color = "accent" } },
	}
end

local function episode(item: any, next_id: string?)
	local next = item.id == next_id
	return ui.row {
		align = "center",
		msg = if item.play then { play = item.play } else nil,
		style = { gap = 14, padding = { 7, 10 }, radius = 8, background = if next then "muted-foreground/8" else nil },
		ui.row { width = 22, ui.text { string.format("%02d", item.episode or 0), style = { color = "muted-foreground", font = "mono" } } },
		ui.row { grow = true, ui.text { item.name or "", weight = if next then "semibold" else "normal", truncate = true } },
		next and ui.badge "Up next",
		ui.text { if item.duration then minutes(item.duration) else "", size = "small", style = { color = "muted-foreground" } },
		ui.icon {
			name = if item.played then "check" else "circle",
			size = "small",
			style = { color = if item.played then "accent" else "muted-foreground/50" },
		},
	}
end

return component {
	title = "Index Browser",
	category = "Content",
	icon = "list",
	description = "Titles in groups on the left, the chosen title whole on the right, made for the keyboard.",
	when = "Matinee's Home or a library in the Index style. For posters at a glance use `poster-wall`.",
	props = {
		groups = "{ { label, items } } down the left; a click sends { pick = item }",
		selected = "the chosen item's id",
		detail = "the library's page for it: { item, seasons, episodes, season, next }",
		width = "the window's width",
		tabs = "Home and the libraries, as tabs over the list; a click sends { go = id }",
		current = "the tab shown",
		paging = "a library's { page (from 0), pages }: arrows under the list send wall-previous and wall-next",
	},
	example = { groups = { { label = "In progress", items = { { id = "1", title = "Landman", subtitle = "S2:E3 · Sticks and Stones", kind = "Episode", progress = 0.3, duration = 3000, position = 900, year = 2024 } } } }, selected = "1", detail = { item = { id = "1", title = "Landman", subtitle = "S2:E3 · Sticks and Stones", kind = "Episode", progress = 0.3, duration = 3000, position = 900, year = 2024 } }, width = 1280, tabs = { { id = "home", label = "Home" }, { id = "films", label = "Films" } }, current = "home" },
	build = function(props: Props)
		local list: { Element } = {}
		for _, group in props.groups or {} do
			if #(group.items or {}) > 0 then
				table.insert(list, ui.row {
					style = { padding = { 10, 18, 4, 18 } },
					ui.text { group.label, size = "small", weight = "semibold", style = { color = "muted-foreground", case = "upper" } },
					ui.spacer(),
					ui.text { tostring(#group.items), size = "small", style = { color = "muted-foreground" } },
				})
				for _, item in group.items do
					table.insert(list, row(item, item.id == props.selected))
				end
			end
		end
		local tabs: { any } = {}
		for _, tab in props.tabs or {} do
			table.insert(tabs, { id = tab.id, label = tab.label })
		end
		local detail: any = props.detail or {}
		local item: any = detail.item
		local playing: any = if item and item.play then item else detail.next
		local resuming = playing and (playing.progress or 0) > 0
		local width = math.max((props.width or 1280) - 360 - 64, 400)
		local seasons: { any } = {}
		for _, season in detail.seasons or {} do
			table.insert(seasons, { id = season.id, label = season.name or "Season", msg = { season = season.id, series = item and item.id } })
		end
		local episodes: { Element } = {}
		for _, entry in detail.episodes or {} do
			table.insert(episodes, episode(entry, detail.next and detail.next.id))
		end
		local facts: { string } = {}
		if item then
			for _, fact in { item.year and tostring(item.year), table.concat(item.genres or {}, ", "), item.duration and minutes(item.duration) } do
				if fact and fact ~= "" then
					table.insert(facts, fact)
				end
			end
		end
		return ui.row {
			grow = true,
			gap = "none",
			ui.column {
				width = 360,
				gap = "none",
				style = { background = "sidebar", border = "right", border_color = "border" },
				ui.row { height = 44, drag = true },
				ui.row {
					style = { padding = { 0, 14, 6, 14 } },
					segmented { small = true, grow = true, options = tabs, selected = props.current, event = "go" },
				},
				ui.column { grow = true, scroll = true, style = { gap = 2, padding = { 0, 0, 12, 0 } }, table.unpack(list) },
				props.paging and ui.row {
					style = { padding = { 4, 14 } },
					pager_row { page = (props.paging.page or 0) + 1, pages = props.paging.pages or 1, previous = "wall-previous", next = "wall-next" },
				},
			},
			ui.column {
				grow = true,
				style = { gap = 14, padding = { 44, 32, 0, 32 } },
				not item and ui.text { "Choose a title on the left.", style = { color = "muted-foreground" } },
				item and scrim {
					src = item.backdrop or item.thumb,
					width = width,
					height = math.floor(width * 0.35),
					radius = 14,
					ui.row {
						float = { left = 24, bottom = 20, right = 24 },
						align = "end",
						style = { gap = 16 },
						item.poster and ui.image { src = item.poster :: string, width = 96, height = 144, fit = "cover", style = { radius = 8 } },
						ui.column {
							style = { gap = 6 },
							ui.text { item.title or "", size = "headline", weight = "bold", style = { color = WHITE } },
							#facts > 0 and ui.text { table.concat(facts, "  ·  "), size = "small", style = { color = DIM } },
						},
					},
				},
				playing and playing.play and ui.row {
					align = "center",
					style = { gap = 10 },
					ui.button {
						if resuming then `Resume {if playing ~= item then playing.subtitle or "" else ""}` else (if playing ~= item then `Play {playing.subtitle or ""}` else "Play"),
						icon = "play",
						variant = "primary",
						msg = { play = playing.play },
					},
					resuming and ui.button { "Start Over", msg = { play = playing.play, over = true } },
					resuming and watch_bar { value = playing.progress, width = 140 },
				},
				item and item.overview and ui.text { item.overview, lines = 3 },
				#seasons > 1 and segmented { small = true, options = seasons, selected = detail.season },
				#episodes > 0 and ui.column { grow = true, scroll = true, gap = "none", table.unpack(episodes) },
				(detail.episode_pages or 1) > 1 and pager_row {
					label = "Episodes, page",
					page = (detail.episode_page or 0) + 1,
					pages = detail.episode_pages,
					previous = { episodes_page = (detail.episode_page or 0) - 1, series = item and item.id, season = detail.season },
					next = { episodes_page = (detail.episode_page or 0) + 1, series = item and item.id, season = detail.season },
				},
				#episodes == 0 and ui.spacer(),
				ui.row {
					style = { border = "top", border_color = "border", padding = { 10, 0 } },
					key_hints { hints = { { keys = "up down", label = "move" }, { keys = "enter", label = "play" }, { keys = "cmd-[", label = "back" } } },
				},
			},
		}
	end,
}
