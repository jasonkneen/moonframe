-- "‹ Page 2 of 7 ›": a list the library sends a page at a time.

type Props = {
	-- 1-based.
	page: number,
	pages: number,
	previous: any,
	next: any,
	label: string?,
	-- White, over a dark page.
	dark: boolean?,
}

return component {
	title = "Pager Row",
	category = "Navigation",
	icon = "chevrons-right",
	description = "Previous and next around \"Page n of m\", for a list sent a page at a time.",
	when = "Under a list of titles or episodes in Matinee that comes in pages. For numbered pages use `pagination`.",
	props = {
		page = "the page shown, from 1",
		pages = "how many there are",
		previous = "message the left arrow sends",
		next = "message the right arrow sends",
		label = "what the pages are of, before the count (default \"Page\")",
		dark = "white text, over a dark page",
	},
	example = { page = 2, pages = 7, previous = "previous", next = "next" },
	build = function(props: Props)
		if (props.pages or 1) <= 1 then
			return ui.row {}
		end
		local tone: any = if props.dark then { color = "#ffffffb0" } else { color = "muted-foreground" }
		return ui.row {
			align = "center",
			style = { gap = 10 },
			ui.button { icon = "chevron-left", msg = props.previous, variant = "ghost", disabled = props.page <= 1, tooltip = "Page before" },
			ui.text { `{props.label or "Page"} {props.page} of {props.pages}`, size = "small", style = tone },
			ui.button { icon = "chevron-right", msg = props.next, variant = "ghost", disabled = props.page >= props.pages, tooltip = "Page after" },
		}
	end,
}
