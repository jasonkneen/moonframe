-- A title on a shelf: its poster (or a wide still, for Continue Watching
-- and episodes), its name and a line under it, and how far it was watched.

type Props = {
	item: any,
	wide: boolean?,
	msg: any,
	to: string?,
}

local TALL = { width = 150, height = 225 }
local WIDE = { width = 260, height = 146 }

return component {
	title = "Poster Card",
	category = "Content",
	icon = "image",
	description = "A film or episode as a card: poster or still, title, a line under it, and a watched bar.",
	when = "Rows and shelves of titles in Matinee. For a file or attachment use `file-card`.",
	props = {
		item = "{ title, subtitle?, poster?, thumb?, progress? (0 to 1), played? }; pictures are local files",
		wide = "show the wide still (`thumb`) instead of the poster",
		msg = "message a click sends",
		to = "mod to send `msg` to, if not the drawing one",
	},
	styles = {
		[".poster-card"] = { gap = 6, radius = 10, padding = 4 },
		[".poster-card:hover"] = { background = "list-hover" },
		[".poster-card-picture"] = { radius = 8, background = "muted", clip = true },
		[".poster-card-blank"] = { radius = 8, background = "muted" },
		[".poster-card-title"] = { weight = "medium", size = "small" },
		[".poster-card-line"] = { size = "small", color = "muted-foreground" },
		[".poster-card-track"] = { height = 3, radius = 2, background = "muted-foreground/25" },
		[".poster-card-fill"] = { height = 3, radius = 2, background = "accent" },
	},
	example = { item = { title = "Bars and Tones", subtitle = "S1:E3 · Long Haul", progress = 0.35 }, wide = true },
	build = function(props: Props)
		local item: any = props.item or {}
		local size = if props.wide then WIDE else TALL
		local source: string? = if props.wide then (item.thumb or item.backdrop) else item.poster
		local picture: Element = if source
			then ui.image { src = source, width = size.width, height = size.height, fit = "cover", class = "poster-card-picture" }
			else ui.column {
				class = "poster-card-blank",
				align = "center",
				justify = "center",
				width = size.width,
				height = size.height,
				ui.icon { name = if item.kind == "Series" then "layers" else "image", size = "large" },
			}
		local progress = item.progress or 0
		return ui.column {
			class = "poster-card",
			width = size.width + 8,
			msg = props.msg,
			to = props.to,
			picture,
			progress > 0 and progress < 1 and ui.row {
				class = "poster-card-track",
				width = size.width,
				gap = "none",
				ui.row { class = "poster-card-fill", width = size.width * progress },
			},
			ui.text { item.title or "", class = "poster-card-title", truncate = true },
			ui.row {
				gap = "small",
				align = "center",
				ui.text { item.subtitle or "", class = "poster-card-line", truncate = true },
				item.played and ui.icon { name = "check", size = "small" },
			},
		}
	end,
}
