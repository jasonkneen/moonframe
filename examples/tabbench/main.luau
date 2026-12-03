-- Tabbench's shell: the bench fills the window.
return mod {
	window = { size = { width = 1280, height = 820 } },

	about = {
		version = "0.1",
		description = "Times switching between tabs of live terminals.",
		website = "https://github.com/moonframehq/moonframe",
		copyright = "MIT licensed",
	},

	view = function()
		return ui.region "main"
	end,
}
