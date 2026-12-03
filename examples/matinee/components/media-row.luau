-- A named row of titles that scrolls sideways: Continue Watching, Next
-- Up, the latest of a library.
local poster_card = use "poster-card"

type Props = {
	title: string,
	items: { any },
	wide: boolean?,
	more: any,
}

return component {
	title = "Media Row",
	category = "Content",
	icon = "list",
	description = "A heading over a row of poster cards that scrolls sideways.",
	when = "The home rows of Matinee. For every title of a library at once use a wrapping grid of `poster-card`.",
	props = {
		title = "the row's heading",
		items = "the titles, as `poster-card` takes them; a click sends `{ open = item }`",
		wide = "wide stills rather than posters",
		more = "message the heading's See All sends, if any",
	},
	styles = {
		[".media-row"] = { gap = 8 },
		[".media-row-title"] = { weight = "semibold" },
		[".media-row-cards"] = { gap = 10, padding = { 0, 0, 6, 0 } },
	},
	example = { title = "Continue Watching", wide = true, items = { { title = "Bars and Tones", subtitle = "S1:E3", progress = 0.4 } } },
	build = function(props: Props)
		local cards: { Element } = {}
		for _, item in props.items or {} do
			table.insert(cards, poster_card { item = item, wide = props.wide, msg = { open = item } })
		end
		return ui.column {
			class = "media-row",
			ui.row {
				align = "center",
				ui.text { props.title, class = "media-row-title" },
				ui.spacer(),
				props.more and ui.button { "See All", msg = props.more, variant = "ghost" },
			},
			ui.row { class = "media-row-cards", scroll = "x", table.unpack(cards) },
		}
	end,
}
