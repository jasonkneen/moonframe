-- Matinee's shell: the library, or the player filling the window. The
-- home mod turns it to the player when something plays; the player's Back
-- turns it home again.
--
-- The View menu picks how Home and the libraries look. The shell keeps
-- the choice (for the menu's ticks) and hands it to the home mod, which
-- draws it.

-- How Home can look, and the libraries (Films, Shows): each with its
-- menu label and shortcut. Some suit one better than the other.
local HOME_STYLES = {
	{ id = "marquee", label = "Marquee", key = "1" },
	{ id = "tonight", label = "Tonight", key = "2" },
	{ id = "index", label = "Index", key = "3" },
	{ id = "week", label = "Week", key = "4" },
	{ id = "projection", label = "Projection", key = "5" },
}
local LIBRARY_STYLES = {
	{ id = "wall", label = "Wall", key = "1" },
	{ id = "index", label = "Index", key = "2" },
	{ id = "projection", label = "Projection", key = "3" },
}

local function style_items(): { any }
	local items: { any } = {}
	for _, style in HOME_STYLES do
		table.insert(items, {
			label = `Home as {style.label}`,
			msg = { home_style = style.id },
			shortcut = `secondary-{style.key}`,
			checked = { home_style = style.id },
		})
	end
	table.insert(items, "-")
	for _, style in LIBRARY_STYLES do
		table.insert(items, {
			label = `Films and Shows as {style.label}`,
			msg = { library_style = style.id },
			shortcut = `alt-secondary-{style.key}`,
			checked = { library_style = style.id },
		})
	end
	return items
end

return mod {
	window = { size = { width = 1280, height = 800 } },

	about = {
		version = "0.1",
		description = "Films and shows from Jellyfin and network shares.",
		website = "https://github.com/moonframehq/moonframe",
		copyright = "MIT licensed",
	},

	menus = {
		{
			title = "Go",
			items = {
				{ label = "Home", msg = { go = "home" }, to = "home", shortcut = "secondary-0" },
				{ label = "Films", msg = { go = "movies" }, to = "home", shortcut = "secondary-shift-f" },
				{ label = "Shows", msg = { go = "tvshows" }, to = "home", shortcut = "secondary-shift-s" },
				{ label = "Back", msg = "back", to = "home", shortcut = "secondary-[" },
				"-",
				{ label = "Open File…", msg = "open", to = "player", shortcut = "secondary-o" },
				{ label = "Refresh", msg = "refresh", to = "home", shortcut = "secondary-r" },
				"-",
				{ label = "Sign Out", msg = "sign-out", to = "home" },
			},
		},
		{ title = "View", items = style_items() },
	} :: { { title: string, items: { any } } },

	init = function(previous)
		local state: any = previous or {}
		state.screen = state.screen or "home"
		state.home_style = state.home_style or "marquee"
		state.library_style = state.library_style or "wall"
		-- The home mod hears the styles kept from last time.
		return state, { to = "home", msg = { styles = { home = state.home_style, library = state.library_style } } }
	end,

	update = function(state, msg)
		if typeof(msg) ~= "table" then
			return
		end
		if msg.screen == "home" or msg.screen == "player" then
			state.screen = msg.screen
			return state
		end
		if msg.home_style or msg.library_style then
			state.home_style = msg.home_style or state.home_style
			state.library_style = msg.library_style or state.library_style
			state.screen = "home"
			local sends: { any } = {
				{ to = "home", msg = { styles = { home = state.home_style, library = state.library_style } } },
			}
			-- A style shows where it applies: Home's on Home.
			if msg.home_style then
				table.insert(sends, { to = "home", msg = { go = "home" } })
			end
			return state, sends
		end
	end,

	view = function(state)
		return ui.region(if state.screen == "player" then "player" else "home")
	end,
}
