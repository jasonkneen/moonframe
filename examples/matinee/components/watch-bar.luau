-- How far into a film or episode: a thin bar.

type Props = {
	value: number?,
	width: number?,
	-- Over a picture: white on translucent white.
	light: boolean?,
}

return component {
	title = "Watch Bar",
	category = "Content",
	icon = "chevrons-right",
	description = "A thin bar for how much of a film or episode was watched.",
	when = "Progress on a card or hero in Matinee. For a bar the user drags use `scrubber`.",
	props = {
		value = "0 to 1",
		width = "pixels (default 120)",
		light = "white on translucent white, over a picture",
	},
	example = { value = 0.4, width = 160 },
	build = function(props: Props)
		local width = props.width or 120
		local value = math.clamp(props.value or 0, 0, 1)
		return ui.row {
			width = width,
			height = 3,
			gap = "none",
			style = { background = if props.light then "#ffffff40" else "muted-foreground/25", radius = 2 },
			ui.row {
				width = math.floor(width * value),
				height = 3,
				style = { background = if props.light then "#ffffff" else "accent", radius = 2 },
			},
		}
	end,
}
