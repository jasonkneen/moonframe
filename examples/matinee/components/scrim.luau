-- A picture that fades into a colour from part way down (and, with
-- `side`, from the left), with its children floated over it: a hero, a
-- still with its title on it.

type Props = {
	src: string?,
	width: number,
	height: number,
	-- The colour it fades into, such as "#050505".
	fade: string?,
	-- Where the fade starts, as a fraction of the height (default 0.4).
	from: number?,
	-- Also darken the left side, for text over the picture.
	side: boolean?,
	radius: number?,
	msg: any,
	[number]: any,
}

local function positional(props: any): { any }
	local keys = {}
	for key, child in props do
		if type(key) == "number" and child then
			table.insert(keys, key)
		end
	end
	table.sort(keys)
	local list = {}
	for _, key in keys do
		table.insert(list, props[key])
	end
	return list
end

return component {
	title = "Scrim",
	category = "Content",
	icon = "image",
	description = "A picture fading into a colour, with its children floated over it.",
	when = "Text over a backdrop or still in Matinee: a hero, a card with its title on the picture. For a picture alone use `ui.image`.",
	props = {
		src = "the picture: a local file",
		width = "pixels",
		height = "pixels",
		fade = "the colour it fades into (default black)",
		from = "where the fade starts, a fraction of the height (default 0.4)",
		side = "also darken the left, for text over the picture",
		radius = "corner radius",
		msg = "message a click sends",
		["[children]"] = "floated over the picture (give them `float`)",
	},
	example = { width = 320, height = 180, radius = 10, ui.column { float = { at = "bottom-left", inset = 12 }, ui.text { "Landman" } } },
	build = function(props: Props)
		local fade = props.fade or "#000000e6"
		local from = props.from or 0.4
		local radius = props.radius or 0
		local layers: { any } = {
			if props.src
				then ui.image { src = props.src, width = props.width, height = props.height, fit = "cover", style = { radius = radius } }
				else ui.column { width = props.width, height = props.height, style = { background = "#202020", radius = radius } },
			ui.column {
				area = { left = 0, top = from, width = 1, height = 1 - from },
				style = { gradient = `180deg, #00000000, {fade}` },
			},
		}
		if props.side then
			table.insert(layers, ui.column {
				area = { left = 0, top = 0, width = 0.62, height = 1 },
				style = { gradient = "90deg, #000000e6, #00000000" },
			})
		end
		for _, child in positional(props) do
			table.insert(layers, child)
		end
		return ui.column {
			width = props.width,
			height = props.height,
			gap = "none",
			msg = props.msg,
			style = { radius = radius, clip = true },
			table.unpack(layers),
		}
	end,
}
