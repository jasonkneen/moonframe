-- Relay's look: calm private-messenger palette with full light and dark parity.
-- App-local classes start with `rl-`.
return style {
	font_size = 14,
	radius = 8,

	colors = {
		rail = { light = "#e9ecf2", dark = "#111318" },
		sidebar = { light = "#f3f5f9", dark = "#15181f" },
		background = { light = "#ffffff", dark = "#1b1f28" },
		canvas = { light = "#f6f8fb", dark = "#13161d" },
		card = { light = "#f8f9fc", dark = "#212633" },
		drawer = { light = "#f6f7fa", dark = "#161921" },
		border = { light = "#e2e6ef", dark = "#2a303e" },
		accent = { light = "#2f6fed", dark = "#4f8cff" },
		["accent-foreground"] = { light = "#ffffff", dark = "#ffffff" },
		["list-hover"] = { light = "#0000000a", dark = "#ffffff0d" },
		["demo-bg"] = { light = "#2f6fed18", dark = "#4f8cff24" },
		["demo-border"] = { light = "#2f6fed55", dark = "#4f8cff66" },
	},

	rules = {
		pane = { transition = "slide-fade fast ease-out" },
		tooltip = {
			radius = 6,
			shadow = "0 6px 16px -4px #00000033, 0 1px 3px #0000001a",
			transition = "slide-fade fast ease-out 350ms",
		},
		popover = {
			background = "card",
			radius = 12,
			border = true,
			border_color = "border",
			padding = 12,
			shadow = "0 16px 36px -8px #0000004d, 0 2px 6px #0000001f",
			transition = "slide-fade fast ease-out",
		},
		overlay = {
			background = "card",
			radius = 14,
			border = true,
			border_color = "border",
			shadow = "0 24px 48px -12px #00000066, 0 2px 6px #00000024",
			transition = "slide-fade fast ease-out",
		},
		["overlay-backdrop"] = { background = "#000000/45" },

		-- Titlebar
		[".rl-titlebar"] = {
			background = "rail",
			border = "bottom",
			border_color = "border",
			padding = { 0, 12, 0, 0 },
		},
		[".rl-brand"] = { size = "small", weight = "semibold", color = "foreground" },
		[".rl-brand-sub"] = { size = "small", color = "muted-foreground" },
		[".rl-bar-btn"] = { padding = { 4, 8 }, radius = 7, color = "muted-foreground", gap = 5 },
		[".rl-bar-btn:hover"] = { background = "list-hover", color = "foreground" },
		[".rl-bar-btn:selected"] = { background = "accent/15", color = "accent" },
		[".rl-demo-pill"] = {
			background = "demo-bg",
			border = "all",
			border_color = "demo-border",
			radius = 999,
			padding = { 3, 10 },
			gap = 6,
			color = "accent",
		},
		[".rl-demo-pill:hover"] = { background = "accent/25" },
		[".rl-demo-dot"] = { width = 7, height = 7, radius = 999, background = "success" },
		[".rl-demo-action"] = {
			background = "background",
			border = "all",
			border_color = "border",
			radius = 8,
			padding = { 7, 10 },
			gap = 8,
		},
		[".rl-demo-action:hover"] = { border_color = "accent/60", background = "accent/10" },
		[".rl-demo-section"] = { size = "small", weight = "semibold", color = "muted-foreground", padding = { top = 6, bottom = 2 } },

		-- Layout surfaces
		[".rl-rail"] = { background = "rail", border = "right", border_color = "border", padding = { 10, 6 }, gap = 6 },
		[".rl-rail-item"] = { padding = { 7, 4 }, radius = 10, color = "muted-foreground", gap = 3 },
		[".rl-rail-item:hover"] = { background = "list-hover", color = "foreground" },
		[".rl-rail-item:selected"] = { background = "accent/15", color = "accent" },
		[".rl-sidebar"] = { background = "sidebar", border = "right", border_color = "border" },
		[".rl-sidebar-head"] = { padding = { 10, 12, 8, 12 }, border = "bottom", border_color = "border", gap = 8 },
		[".rl-section-label"] = { size = "small", weight = "semibold", color = "muted-foreground", padding = { 8, 10, 2, 10 } },
		[".rl-archived-bar"] = {
			margin = { 4, 8, 8, 8 },
			padding = { 8, 10 },
			radius = 9,
			background = "card",
			border = "all",
			border_color = "border",
			color = "muted-foreground",
			gap = 8,
		},
		[".rl-archived-bar:hover"] = { background = "list-hover", color = "foreground" },
		[".rl-main"] = { background = "canvas" },

		-- Composer dock & reply banner
		[".rl-composer-dock"] = { background = "background", border = "top", border_color = "border", padding = { 10, 14, 12, 14 }, gap = 8 },
		[".rl-reply-bar"] = {
			background = "card",
			border = "left",
			border_color = "accent",
			radius = 8,
			padding = { 6, 10 },
			gap = 8,
		},
	},
}
