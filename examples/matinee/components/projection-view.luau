-- A dark room: one big picture in focus with its neighbours dimmed, its
-- name large under it, the section's titles in a strip below. ← and →
-- move, ↑ and ↓ change section, Enter plays.

local pager_row = use "pager-row"

type Props = {
	-- A library sent a page at a time: { page (from 0), pages }.
	paging: any,
	sections: { any },
	section: number?,
	focus: number?,
	width: number,
	height: number,
}

local WHITE = "#ffffff"

local function minutes(seconds: number): string
	local total = math.max(1, math.floor(seconds / 60 + 0.5))
	if total >= 60 then
		return `{total // 60} h {string.format("%02d", total % 60)}`
	end
	return `{total} min`
end

local function picture(item: any, width: number, height: number, radius: number)
	local src: string? = item and (item.backdrop or item.thumb or item.poster)
	return if src
		then ui.image { src = src, width = width, height = height, fit = "cover", style = { radius = radius } }
		else ui.column { width = width, height = height, style = { radius = radius, background = "#181818" } }
end

return component {
	title = "Projection View",
	category = "Content",
	icon = "image",
	description = "One big picture in focus on black, neighbours dimmed, sections as big words, a strip of posters.",
	when = "Matinee in the Projection style: from the couch, with the keyboard. For many titles at once use `poster-wall`.",
	props = {
		sections = "{ { id, label, items } }: big words across the top; a click sends { section = n }",
		section = "the section shown (1-based)",
		paging = "a library's { page (from 0), pages }: arrows by the strip send wall-previous and wall-next",
		focus = "the title in focus (1-based); a click elsewhere sends { focus = n }",
		width = "the window's width",
		height = "the window's height",
	},
	example = { sections = { { id = "now", label = "Watching", items = { { id = "1", title = "Landman", subtitle = "S2:E3 · Sticks and Stones", kind = "Episode", progress = 0.3, duration = 3000, position = 900, year = 2024 } } } }, section = 1, focus = 1, width = 1280, height = 800 },
	build = function(props: Props)
		local sections = props.sections or {}
		local index = math.clamp(props.section or 1, 1, math.max(#sections, 1))
		local section: any = sections[index] or { items = {} }
		local items: { any } = section.items or {}
		local focus = math.clamp(props.focus or 1, 1, math.max(#items, 1))
		local item: any = items[focus]
		local width = math.max(props.width or 1280, 900)
		local big = math.floor(math.min(720, width * 0.5))
		local words: { Element } = {}
		for n, entry in sections do
			table.insert(words, ui.row {
				msg = { section = n },
				ui.text {
					entry.label,
					size = "headline",
					weight = if n == index then "bold" else "normal",
					style = { color = if n == index then WHITE else "#ffffff40" },
				},
			})
		end
		local strip: { Element } = {}
		local first = math.max(1, focus - 3)
		for n = first, math.min(#items, first + 9) do
			local entry = items[n]
			table.insert(strip, ui.column {
				msg = { focus = n },
				style = { opacity = if n == focus then 1 else 0.45 },
				if entry.poster
					then ui.image { src = entry.poster, width = 104, height = 156, fit = "cover", style = { radius = 8 } }
					else ui.column { width = 104, height = 156, style = { radius = 8, background = "#181818" } },
			})
		end
		local facts: { string } = {}
		if item then
			for _, fact in {
				if item.kind == "Episode" then item.subtitle else nil,
				item.year and tostring(item.year),
				(item.genres or {})[1],
				item.duration and minutes(item.duration),
			} do
				if fact then
					table.insert(facts, fact)
				end
			end
		end
		local progress = item and item.progress or 0
		return ui.column {
			grow = true,
			align = "center",
			style = { background = "#000000", gap = 16 },
			ui.row {
				width = width,
				height = 52,
				align = "center",
				drag = true,
				style = { padding = { 0, 32, 0, 96 }, gap = 28 },
				ui.text { "MATINEE", size = "small", weight = "bold", style = { color = "#ffffff59" } },
				ui.spacer(),
				ui.row { style = { gap = 28 }, table.unpack(words) },
				ui.spacer(),
				ui.button { icon = "refresh-cw", msg = "refresh", variant = "ghost", style = { color = "#ffffff80" } },
			},
			item and ui.row {
				align = "center",
				style = { gap = 22 },
				ui.column {
					msg = { focus = math.max(1, focus - 1) },
					style = { opacity = 0.35 },
					picture(items[focus - 1], math.floor(big * 0.36), math.floor(big * 0.42), 14),
				},
				ui.column {
					msg = { open = item },
					style = { border = "all", border_color = "#ffffffcc", radius = 18, padding = 3 },
					picture(item, big, math.floor(big * 9 / 16), 15),
				},
				ui.column {
					msg = { focus = math.min(#items, focus + 1) },
					style = { opacity = 0.35 },
					picture(items[focus + 1], math.floor(big * 0.36), math.floor(big * 0.42), 14),
				},
			},
			item and ui.column {
				align = "center",
				style = { gap = 6 },
				ui.text { item.title or "", size = "display", weight = "bold", style = { color = WHITE } },
				#facts > 0 and ui.text { table.concat(facts, "  ·  "), style = { color = "#ffffff80" } },
				ui.row {
					align = "center",
					style = { gap = 10, padding = { 6, 0, 0, 0 } },
					item.play and ui.button {
						if progress > 0 then `Resume · {minutes((item.duration or 0) - (item.position or 0))} left` else "Play",
						icon = "play",
						variant = "primary",
						msg = { play = item.play },
					},
					ui.button { "Details", msg = { open = item }, style = { color = WHITE } },
				},
			},
			not item and ui.text { "Nothing here yet.", style = { color = "#ffffff80" } },
			ui.spacer(),
			ui.column {
				width = width,
				style = { gap = 12, padding = { 6, 56, 24, 56 } },
				ui.row {
					align = "center",
					ui.text { string.upper(section.label or ""), size = "small", weight = "bold", style = { color = "#ffffff66" } },
					ui.spacer(),
					props.paging and pager_row {
						page = (props.paging.page or 0) + 1,
						pages = props.paging.pages or 1,
						previous = "wall-previous",
						next = "wall-next",
						dark = true,
					},
				},
				ui.row { style = { gap = 18 }, table.unpack(strip) },
			},
		}
	end,
}
