-- Whole-app variants side by side, as a browser shows all its tabs: each a
-- tile with its letter, name and a picture of the app as that variant draws
-- it; a click zooms one, with Try live and Pick. Stateless: the mod keeps
-- `zoomed` and `hidden`, and hears `{ grid = ... }` messages.
-- `moonframe variants open` writes a throwaway mod around it.

type Variant = {
	-- "A", "B", ...
	id: string,
	-- "a", "b", ...: what `moonframe variants try DIR <key>` takes.
	key: string,
	title: string,
	note: string?,
	-- The picture, in the image cache; nil when it could not be drawn.
	image: string?,
	-- The picture drawn dark, shown while the window is dark.
	image_dark: string?,
}

type Props = {
	ask: string?,
	-- The variants folder, quoted in what Pick copies.
	dir: string?,
	-- The window's size each variant was drawn at, for the tiles' shape.
	size: { number }?,
	variants: { Variant },
	-- The width to lay tiles out in: what `measure` last said.
	width: number?,
	-- Sent with the grid's `width` and `height` as it lays out and resizes:
	-- keep the width in state and pass it back as `width`.
	measure: any,
	-- The index of the variant shown big, if any.
	zoomed: number?,
	-- Ids of the variants the user closed.
	hidden: { [string]: boolean }?,
	-- Show each variant's dark picture where it has one: `app.dark`.
	dark: boolean?,
	to: string?,
}

-- What "Pick" copies: enough for the agent that made them to apply it.
local function pick_text(props: Props, variant: Variant): string
	local text = `Apply variant {variant.id} ("{variant.title}")`
	if props.ask then
		text ..= ` of "{props.ask}"`
	end
	if props.dir then
		text ..= `. The variants are in {props.dir}`
	end
	return text .. "."
end

local function more_text(props: Props, shown: { string }): string
	local text = "Make more variants"
	if props.ask then
		text ..= ` of "{props.ask}"`
	end
	text ..= ` like {table.concat(shown, ", ")}`
	if props.dir then
		text ..= `, in {props.dir}`
	end
	return text .. "."
end

-- The picture to show of `variant`: its dark one in a dark window.
local function picture(props: Props, variant: Variant): string?
	if props.dark and variant.image_dark then
		return variant.image_dark
	end
	return variant.image or variant.image_dark
end

-- The "large" gap, in pixels: tiles are sized to fit with it.
local GAP = 16
local PADDING = 20

return component {
	title = "Variant grid",
	category = "Layout",
	icon = "layout-grid",
	description = "Whole-app variants as a grid of tiles, each a picture of the app with its letter and name; a click zooms one with Try live and Pick.",
	when = "Showing the user several versions of a whole app or screen at once so they can pick one: `moonframe variants open` builds a throwaway mod around it. For small ideas drawn live from components use `mockups`; for choices inside the app use `choice-cards`.",
	props = {
		["ask"] = "what the user asked for, shown on top and quoted in Pick",
		["dir"] = "the variants folder, quoted in Pick",
		["size"] = "{ width, height } each variant was drawn at; default { 1280, 800 }",
		["variants"] = "list of { id, key, title, note?, image?, image_dark? }",
		["width"] = "the width to lay the tiles out in (what `measure` said); default 1200",
		["measure"] = "msg sent with the grid's `width` and `height` as it lays out and resizes",
		["zoomed"] = "index of the variant shown big, or nil",
		["hidden"] = "set of variant ids the user closed",
		["dark"] = "show the dark pictures where there are: pass `app.dark`",
		["to"] = "mod the `{ grid = ... }` messages go to: `zoom` (with `index`), `close`, `step` (with `by`), `hide` (with `id`), `show-all`, `try` (with `key`)",
	},
	styles = {
		[".variant-grid-tile"] = {
			background = "card",
			border = "all",
			border_color = "border",
			radius = 10,
			padding = 0,
			shadow = "small",
		},
		[".variant-grid-tile:hover"] = { border_color = "accent/60" },
		[".variant-grid-head"] = { padding = { 6, 10 }, gap = 8 },
		[".variant-grid-letter"] = { background = "accent/15", color = "accent", radius = 5, padding = { 0, 6 }, size = "small" },
		[".variant-grid-close"] = { padding = 2, radius = 5, color = "muted-foreground" },
		[".variant-grid-close:hover"] = { background = "list-hover", color = "foreground" },
		[".variant-grid-shot"] = { background = "muted/40" },
		[".variant-grid-note"] = { padding = { 6, 10, 8, 10 }, size = "small", color = "muted-foreground" },
		[".variant-grid-more"] = { background = "muted/60", radius = 10, color = "muted-foreground" },
		[".variant-grid-more:hover"] = { background = "muted", color = "foreground" },
		-- Inside the overlay's own card: spacing only.
		[".variant-grid-zoom"] = { padding = 4, gap = 10 },
	},
	usage = [[local grid = use "variant-grid"

grid { ask = "a busier status bar", dir = "/repo/design/status.variants", size = { 1280, 800 },
	width = state.width, measure = "measured", zoomed = state.zoomed, hidden = state.hidden,
	variants = {
		{ id = "A", key = "a", title = "Now", note = "Today's app.", image = "~/.cache/moonframe/images/variants/x/a.png" },
		{ id = "B", key = "b", title = "Pills", note = "Each value in a pill." },
	} }]],
	example = {
		ask = "a busier status bar",
		width = 720,
		size = { 1280, 800 },
		variants = {
			{ id = "A", key = "a", title = "Now", note = "The app as it is." },
			{ id = "B", key = "b", title = "Pills", note = "Each value in a pill." },
			{ id = "C", key = "c", title = "Meters", note = "CPU and memory as bars." },
		},
	},

	build = function(props: Props)
		local size = props.size or { 1280, 800 }
		local ratio = (size[2] or 800) / math.max(size[1] or 1280, 1)
		local width = props.width or 1200
		local hidden = props.hidden or {}
		local columns = math.clamp(math.floor((width - 2 * PADDING + GAP) / (300 + GAP)), 1, 6)
		local tile_width = math.floor((width - 2 * PADDING - (columns - 1) * GAP) / columns)
		local shot_height = math.floor(tile_width * ratio)
		local to = props.to

		local tiles: { Element } = {}
		local shown: { string } = {}
		for index, variant in props.variants do
			if hidden[variant.id] then
				continue
			end
			table.insert(shown, variant.id)
			tiles[#tiles + 1] = ui.column {
				class = "variant-grid-tile",
				key = variant.id,
				width = tile_width,
				gap = "none",
				msg = { grid = "zoom", index = index },
				to = to,
				cursor = "pointer",
				ui.row {
					class = "variant-grid-head",
					align = "center",
					ui.row {
						class = "variant-grid-close",
						msg = { grid = "hide", id = variant.id },
						to = to,
						tooltip = "Hide this one",
						ui.icon { name = "close", size = "small" },
					},
					ui.text { variant.id, class = "variant-grid-letter", weight = "medium" },
					ui.row { grow = true, ui.text { variant.title, weight = "medium", truncate = true } },
				},
				if picture(props, variant)
					then ui.image {
						src = picture(props, variant),
						class = "variant-grid-shot",
						width = tile_width,
						height = shot_height,
						fit = "cover",
					}
					else ui.column {
						class = "variant-grid-shot",
						width = tile_width,
						height = shot_height,
						align = "center",
						justify = "center",
						ui.text { "Not drawn", tone = "muted", size = "small" },
					},
				variant.note and ui.text { variant.note, class = "variant-grid-note", truncate = true },
			}
		end
		tiles[#tiles + 1] = ui.column {
			class = "variant-grid-more",
			key = "more",
			width = tile_width,
			height = shot_height + 34,
			align = "center",
			justify = "center",
			copy = more_text(props, shown),
			tooltip = "Copies a request for more like these, for your agent",
			ui.icon { name = "plus", size = "large" },
		}

		-- Rows of `columns`: a wrapping row in a scrolling column is measured
		-- as one line, so what passes it could not be scrolled to.
		local rows: { Element } = {}
		for first = 1, #tiles, columns do
			local row: { Element } = {}
			for at = first, math.min(first + columns - 1, #tiles) do
				table.insert(row, tiles[at])
			end
			rows[#rows + 1] = ui.row { gap = "large", align = "start", shrink = false, table.unpack(row) }
		end

		local hidden_count = #props.variants - #shown
		local header = ui.row {
			align = "center",
			gap = "small",
			shrink = false,
			ui.text { props.ask or "Variants", weight = "semibold", size = "large", truncate = true },
			ui.text { `{#shown} of {#props.variants}`, tone = "muted" },
			ui.spacer(),
			hidden_count > 0 and ui.button {
				"Show all",
				small = true,
				variant = "ghost",
				msg = { grid = "show-all" },
				to = to,
			},
		}

		local zoomed = props.zoomed and props.variants[props.zoomed]
		local zoom: any = false
		if zoomed then
			local big_width = math.max(width - 120, 320)
			zoom = ui.overlay {
				open = true,
				dismiss = { grid = "close" },
				to = to,
				place = "center",
				backdrop = true,
				width = big_width,
				keys = { left = { grid = "step", by = -1 }, right = { grid = "step", by = 1 } },
				content = ui.column {
					class = "variant-grid-zoom",
					ui.row {
						align = "center",
						gap = "small",
						ui.text { zoomed.id, class = "variant-grid-letter", weight = "medium" },
						ui.row { grow = true, ui.text { zoomed.title, weight = "semibold", truncate = true } },
						ui.button { icon = "chevron-left", small = true, variant = "ghost", msg = { grid = "step", by = -1 }, to = to, tooltip = "Previous (←)" },
						ui.button { icon = "chevron-right", small = true, variant = "ghost", msg = { grid = "step", by = 1 }, to = to, tooltip = "Next (→)" },
						ui.button { "Try live", icon = "play", small = true, variant = "outline", msg = { grid = "try", key = zoomed.key }, to = to, tooltip = "Opens this variant in a window of its own" },
						ui.button { "Pick", icon = "copy", small = true, variant = "primary", copy = pick_text(props, zoomed), tooltip = "Copies which one to apply, for your agent" },
						ui.button { "Done", small = true, variant = "ghost", msg = { grid = "close" }, to = to },
					},
					if picture(props, zoomed)
						then ui.image { src = picture(props, zoomed), width = big_width - 28, height = math.floor((big_width - 28) * ratio), fit = "contain" }
						else ui.text { "This variant was not drawn: see the agent's output.", tone = "muted" },
					zoomed.note and ui.text { zoomed.note, tone = "muted", wrap = true },
				},
			}
		end

		return ui.column {
			grow = true,
			scroll = true,
			measure = props.measure,
			to = to,
			gap = "large",
			style = { padding = PADDING },
			header,
			ui.column { gap = "large", shrink = false, align = "start", table.unpack(rows) },
			zoom,
		}
	end,
}
