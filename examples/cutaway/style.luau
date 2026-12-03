-- Cutaway's look: a dark-friendly editor. The frame is always dark, as a
-- picture is judged against black; the rest follows the theme.
return style {
	font_size = 14,
	radius = 8,

	colors = {
		frame = { light = "#101012", dark = "#050506" },
		["frame-ink"] = { light = "#e9e9ec", dark = "#e9e9ec" },
		["frame-quiet"] = { light = "#8b8b93", dark = "#8b8b93" },
	},

	rules = {
		[".titlebar"] = { padding = { 0, 12, 0, 84 }, border = "bottom", border_color = "border", background = "sidebar" },
		[".panel-left"] = { border = "right", border_color = "border" },
		[".panel-right"] = { border = "left", border_color = "border" },
		[".timeline-pane"] = { border = "top", border_color = "border" },
		[".timeline-toolbar"] = { padding = { 4, 8 }, border = "bottom", border_color = "border", background = "sidebar" },
		[".timecode"] = { font = "mono", color = "warning", size = "small" },
		[".frame"] = { background = "frame", radius = 6, clip = true },
		[".frame-icon"] = { color = "frame-quiet", size = "title" },
		[".frame-shot"] = { color = "frame-ink", size = "large", weight = "medium" },
		[".frame-detail"] = { color = "frame-quiet", font = "mono", size = "small" },
		[".frame-title"] = { background = "#00000088", radius = 6, padding = { 6, 14 } },
		[".frame-title-text"] = { color = "#ffffff", size = "headline", weight = "bold" },
		[".frame-caption"] = { background = "#000000cc", radius = 4, padding = { 3, 8 } },
		[".frame-caption-text"] = { color = "#ffffff", size = "normal" },
		[".shot"] = { padding = 4, radius = 8, border = true, border_color = "border/0" },
		[".shot:hover"] = { background = "accent/8" },
		[".shot-current"] = { border_color = "accent" },
		[".shot-frame"] = { background = "frame", radius = 5 },
		[".bin-row"] = { padding = { 6, 6 }, radius = 6 },
		[".bin-row:hover"] = { background = "accent/8" },
	},
}
