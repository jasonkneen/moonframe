-- A player's bar: a thin track that thickens under the pointer, filled up
-- to where it is. Dragging or clicking sends the new value; the host turns
-- the pointer into it (`range`). The time is shown beside it, not on it.

type Props = {
	value: number?,
	max: number?,
	width: number?,
	change: any,
	disabled: boolean?,
}

local TRACK = 4
local AREA = 18

return component {
	title = "Scrubber",
	category = "Forms",
	icon = "chevrons-right",
	description = "A player's position or volume bar, filled up to its value, with no number on it.",
	when = "The timeline and volume of a player in Matinee. For a labelled setting use `slider`; for progress the user can't change use `progress`.",
	props = {
		value = "the current value",
		max = "the right end (the left is 0)",
		width = "the bar's width in pixels",
		change = "message a drag sends, with `value` and `phase` (down, move, up) added",
		disabled = "greyed out, not draggable",
	},
	styles = {
		[".scrubber-track"] = { background = "muted-foreground/25", radius = 999 },
		[".scrubber-fill"] = { background = "foreground", radius = 999 },
		[".scrubber-knob"] = { background = "foreground", radius = 999 },
		[".scrubber-disabled"] = { opacity = 0.4 },
	},
	example = { value = 1830, max = 5400, width = 320 },
	build = function(props: Props)
		local max = math.max(props.max or 1, 0.001)
		local width = props.width or 240
		local fraction = math.clamp((props.value or 0) / max, 0, 1)
		local live = not props.disabled and props.change ~= nil
		return ui.row {
			class = if live then nil else "scrubber-disabled",
			width = width,
			height = AREA,
			pointer = if live then props.change else nil,
			range = if live then { min = 0, max = max, value = props.value or 0 } else nil,
			cursor = if live then "pointer" else nil,
			ui.row {
				class = "scrubber-track",
				width = width,
				height = TRACK,
				gap = "none",
				style = { clip = true },
				float = { top = (AREA - TRACK) / 2, left = 0 },
				ui.row { class = "scrubber-fill", width = fraction * width, height = TRACK },
			},
			ui.row {
				class = "scrubber-knob",
				width = 10,
				height = 10,
				float = { top = (AREA - 10) / 2, left = fraction * width - 5 },
			},
		}
	end,
}
