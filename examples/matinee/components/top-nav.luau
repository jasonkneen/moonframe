-- Matinee's navigation across the top: the name, Home and each library
-- as tabs, and Refresh and Open File at the end. Light over the page, or
-- white over a picture (`dark`).

type Props = {
	tabs: { any },
	current: string?,
	dark: boolean?,
	-- Room on the left for the window's buttons (pixels).
	inset: number?,
}

local WHITE = "#ffffff"
local DIM = "#ffffffa6"

return component {
	title = "Top Nav",
	category = "Navigation",
	icon = "house",
	description = "The app's name, Home and each library as tabs, Refresh and Open File.",
	when = "Across the top of Matinee's library screens. For a sidebar use `side-nav`.",
	props = {
		tabs = "{ { id, label } }: Home and the libraries; a click sends `{ go = id }`",
		current = "the tab shown",
		dark = "white text, over a picture",
		inset = "room on the left for the window's buttons (default 84)",
	},
	example = { tabs = { { id = "home", label = "Home" }, { id = "films", label = "Films" } }, current = "home" },
	build = function(props: Props)
		local tabs: { Element } = {}
		for _, tab in props.tabs or {} do
			local on = tab.id == props.current
			table.insert(tabs, ui.column {
				msg = { go = tab.id },
				align = "center",
				style = { gap = 4, padding = { 4, 2 } },
				ui.text {
					tab.label,
					weight = if on then "semibold" else "normal",
					style = { color = if props.dark then (if on then WHITE else DIM) else (if on then "foreground" else "muted-foreground") } :: any,
				},
				ui.row {
					width = 18,
					height = 2,
					style = { background = if on then (if props.dark then WHITE else "accent") else "#00000000", radius = 1 },
				},
			})
		end
		local tone: any = if props.dark then { color = WHITE } else nil
		return ui.row {
			height = 52,
			align = "center",
			drag = true,
			style = { gap = 22, padding = { 0, 20, 0, props.inset or 84 } },
			ui.text { "matinee", weight = "bold", size = "title", style = tone },
			ui.row { width = 8 },
			ui.row { style = { gap = 22 }, table.unpack(tabs) },
			ui.spacer(),
			ui.button { icon = "refresh-cw", msg = "refresh", variant = "ghost", tooltip = "Refresh (⌘R)", style = tone },
			ui.button { "Open File…", to = "player", msg = "open", variant = "ghost", style = tone },
		}
	end,
}
