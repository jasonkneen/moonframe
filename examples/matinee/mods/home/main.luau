-- The library: sign in to a Jellyfin server, then Home and the libraries,
-- each drawn in the style the View menu picked (the shell hands it over):
--
-- - Home: Marquee (default), Tonight, Index, Week or Projection.
-- - Films and Shows: Wall (default), Index or Projection.
--
-- What shows comes from `app.library`. Opening a title asks the library
-- for its page and has the engine open it ahead; Play hands the item to
-- the engine and turns the window to the player. Update can't read
-- `app`, so the views put what a key does in the key's message.
local index_browser = use "index-browser"
local marquee_home = use "marquee-home"
local poster_wall = use "poster-wall"
local projection_view = use "projection-view"
local title_detail = use "title-detail"
local tonight_home = use "tonight-home"
local top_nav = use "top-nav"
local week_board = use "week-board"

type State = {
	address: string,
	user: string,
	home_style: string,
	library_style: string,
	-- Marquee: which title is up top.
	featured: number,
	-- Wall: what narrows it.
	wall: { [string]: any },
	-- Index: the chosen title.
	selected: string?,
	-- Projection: the section and the title in focus.
	section: number,
	focus: number,
	-- Week: weeks from this one, and which entries.
	week: number,
	week_show: string,
}

local function to_library(msg: any)
	return { { to = "provider:library", msg = msg } }
end

-- The Wall's narrowing goes to the library, which sends back one page.
local function wall_changed(state: any)
	return state, to_library({ wall = state.wall })
end

-- Opening a title: its page from the library, and the stream opened ahead
-- so Play starts at once (a far server takes seconds to seek).
local function open(item: any): { any }
	local sends: { any } = { { to = "provider:library", msg = { detail = item.id, server = item.server, kind = item.kind } } }
	if item.play then
		table.insert(sends, { to = "provider:engine", msg = { prepare = item.play } })
	elseif item.kind == "Series" then
		table.insert(sends, { to = "provider:engine", msg = { prepare_next = { server = item.server, series = item.id } } })
	end
	return sends
end

local function sign_in(state: State, library: any)
	local busy = library.sign_in and library.sign_in.busy
	local code = library.sign_in and library.sign_in.code
	local error = (library.sign_in and library.sign_in.error) or library.error
	return ui.column {
		class = "sign-in",
		ui.text { "Sign in to Jellyfin", class = "sign-in-title" },
		ui.text { "Your server's address, as its web page shows it. HTTPS is tried first.", class = "faint" },
		ui.input { value = state.address, placeholder = "192.168.1.20:8096", change = "address", submit = "connect" },
		ui.input { value = state.user, placeholder = "User", change = "user", submit = "connect" },
		-- The password never enters this mod's state, which is saved to
		-- disk: each edit goes straight to the library's memory.
		ui.input { id = "password", placeholder = "Password", secret = true, change = "password", submit = "connect" },
		string.sub(state.address, 1, 7) == "http://" and ui.text {
			"Plain HTTP: your password and token would cross the network unencrypted.",
			tone = "warning",
			size = "small",
		},
		library.sign_in and library.sign_in.insecure and ui.column {
			class = "quick-connect",
			ui.text {
				`{library.sign_in.insecure} answers only over plain HTTP, without HTTPS. Signing in there sends your password and then your token unencrypted: anyone on this network could read them.`,
				tone = "warning",
				wrap = true,
			},
			ui.row {
				gap = "small",
				ui.button { "Sign In over HTTP", msg = "allow-http", variant = "primary" },
				ui.button { "Cancel", msg = "cancel", variant = "ghost" },
			},
		},
		error and ui.text { error, tone = "danger" },
		ui.row {
			gap = "small",
			ui.button { if busy then "Signing in…" else "Sign In", variant = "primary", msg = "connect", disabled = busy },
			ui.button { "Use Quick Connect", msg = "quick-connect", disabled = state.address == "" or code ~= nil },
			ui.button { "Find Servers", msg = "discover", variant = "ghost" },
		},
		code and ui.column {
			class = "quick-connect",
			ui.text { `Enter this code in Jellyfin's Quick Connect, in a client where you are signed in to {library.sign_in.server or "the server"}:`, wrap = true },
			ui.text { code, class = "quick-connect-code" },
			ui.button { "Cancel", msg = "cancel", variant = "ghost" },
		},
		#(library.found or {}) > 0 and ui.column {
			gap = "small",
			ui.text { "On this network", class = "faint" },
			table.unpack((function()
				local found: { Element } = {}
				for _, server in library.found do
					table.insert(found, ui.button { `{server.name} · {server.address}`, msg = { use = server.address }, variant = "ghost" })
				end
				return found
			end)()),
		},
	}
end

-- Home and each library, as tabs.
local function tabs(library: any): { any }
	local list: { any } = { { id = "home", label = "Home" } }
	for _, view in library.libraries or {} do
		table.insert(list, { id = view.id, label = view.name })
	end
	return list
end

-- Home's titles in groups, for Index.
local function home_groups(library: any): { any }
	local home = library.home or {}
	local groups: { any } = {
		{ label = "In progress", items = home.continue or {} },
		{ label = "Next up", items = home.next_up or {} },
	}
	for _, latest in home.latest or {} do
		table.insert(groups, { label = latest.name, items = latest.items or {} })
	end
	return groups
end

-- Home's titles as Projection's sections.
local function home_sections(library: any): { any }
	local home = library.home or {}
	local sections: { any } = {}
	local now: { any } = {}
	for _, list in { home.continue or {}, home.next_up or {} } do
		for _, item in list do
			table.insert(now, item)
		end
	end
	if #now > 0 then
		table.insert(sections, { id = "now", label = "Watching", items = now })
	end
	for _, latest in home.latest or {} do
		table.insert(sections, { id = latest.library, label = string.gsub(latest.name, "^Latest in ", ""), items = latest.items or {} })
	end
	return sections
end

-- The items of `groups` in order, and the one after and before `id`.
local function around(groups: { any }, id: string?): (any, any, any)
	local flat: { any } = {}
	for _, group in groups do
		for _, item in group.items or {} do
			table.insert(flat, item)
		end
	end
	for n, item in flat do
		if item.id == id then
			return item, flat[n + 1], flat[n - 1]
		end
	end
	return nil, flat[1], nil
end

local function index_view(state: State, library: any, groups: { any }, current: string, width: number, paging: any)
	local chosen, after, before = around(groups, state.selected)
	local detail = library.detail
	if not (detail and detail.item and chosen and detail.item.id == chosen.id) then
		detail = if chosen then { item = chosen, loading = true } else nil
	end
	local playing: any = detail and (if detail.item and detail.item.play then detail.item else detail.next)
	local keys: { [string]: any } = {}
	if after then
		keys.down = { pick = after }
	end
	if before then
		keys.up = { pick = before }
	end
	if playing and playing.play then
		keys.enter = { play = playing.play }
	end
	return ui.column {
		grow = true,
		gap = "none",
		keys = keys,
		index_browser {
			groups = groups,
			selected = state.selected,
			detail = detail,
			width = width,
			tabs = tabs(library),
			current = current,
			paging = paging,
		},
	}
end

local function projection(state: State, library: any, sections: { any }, width: number, height: number, paging: any)
	local section = math.clamp(state.section, 1, math.max(#sections, 1))
	local items: { any } = (sections[section] or {}).items or {}
	local focus = math.clamp(state.focus, 1, math.max(#items, 1))
	local item: any = items[focus]
	local keys: { [string]: any } = {
		left = { focus = math.max(1, focus - 1) },
		right = { focus = math.min(#items, focus + 1) },
		up = { section = math.max(1, section - 1) },
		down = { section = math.min(#sections, section + 1) },
	}
	if item then
		keys.enter = if item.play then { play = item.play } else { open = item }
	end
	return ui.column {
		grow = true,
		gap = "none",
		keys = keys,
		projection_view { sections = sections, section = section, focus = focus, width = width, height = height, paging = paging },
	}
end

local function page(content: Element, library: any, current: string)
	return ui.column {
		grow = true,
		gap = "none",
		top_nav { tabs = tabs(library), current = current },
		ui.row {
			style = { padding = { 0, 24 } },
			ui.button { "Back", icon = "chevron-left", msg = "back", variant = "ghost" },
		},
		ui.column { class = "page", grow = true, scroll = true, content },
	}
end

return mod<<State>> {
	region = "home",

	init = function(previous)
		local state = previous or {} :: any
		state.address = state.address or ""
		state.user = state.user or ""
		-- A password an older version kept here goes.
		(state :: any).password = nil
		state.home_style = state.home_style or "marquee"
		state.library_style = state.library_style or "wall"
		state.featured = state.featured or 1
		state.wall = state.wall or {}
		state.section = state.section or 1
		state.focus = state.focus or 1
		state.week = state.week or 0
		state.week_show = state.week_show or "all"
		return state
	end,

	update = function(state, msg)
		if msg == "connect" then
			-- The library has the password, from each edit.
			return state, to_library({ connect = { address = state.address, user = state.user } })
		elseif msg == "quick-connect" then
			return state, to_library({ quick_connect = state.address })
		elseif msg == "discover" or msg == "cancel" or msg == "back" or msg == "refresh" then
			return state, to_library(msg)
		elseif msg == "allow-http" then
			return state, to_library({ allow_http = true })
		elseif msg == "sign-out" then
			return state, to_library("sign-out")
		elseif msg == "wall-next" or msg == "wall-previous" then
			state.wall.page = math.max(0, (state.wall.page or 0) + (if msg == "wall-next" then 1 else -1))
			state.focus, state.selected = 1, nil
			return wall_changed(state)
		elseif msg == "wall-clear" then
			state.wall = { sort = state.wall.sort }
			return wall_changed(state)
		end
		if typeof(msg) ~= "table" then
			return
		end
		if msg.msg == "password" then
			return state, to_library({ draft = { password = msg.value or "" } })
		end
		if msg.msg == "address" or msg.msg == "user" then
			(state :: any)[msg.msg] = msg.value or ""
			return state
		elseif msg.use then
			-- A found server's address came from the network, not the
			-- user: without its scheme, HTTPS is tried first and plain
			-- HTTP still asks.
			state.address = (string.gsub(msg.use, "^%a+://", ""))
			return state
		elseif msg.styles then
			state.home_style = msg.styles.home or state.home_style
			state.library_style = msg.styles.library or state.library_style
			if state.home_style == "week" then
				return state, to_library({ week = state.week, show = state.week_show })
			end
			return state
		elseif msg.go then
			state.focus, state.section, state.selected = 1, 1, nil
			if msg.go == "home" then
				local sends = to_library("home")
				if state.home_style == "week" then
					table.insert(sends, { to = "provider:library", msg = { week = state.week, show = state.week_show } })
				end
				return state, sends
			end
			-- "movies" and "tvshows" (the Go menu) name a kind of library.
			state.wall = { sort = state.wall.sort }
			return state, to_library({ shelf = msg.go, wall = state.wall })
		elseif msg.week then
			state.week = msg.week
			return state, to_library({ week = msg.week, show = state.week_show })
		elseif msg.feature then
			state.featured = msg.feature
			return state
		elseif msg.focus then
			state.focus = msg.focus
			return state
		elseif msg.section then
			if typeof(msg.section) == "number" then
				state.section, state.focus = msg.section, 1
				return state
			end
		elseif msg.wall_query then
			state.wall.query = msg.value or ""
			state.wall.page = nil
			return wall_changed(state)
		elseif msg.toggle then
			state.wall.chips = state.wall.chips or {}
			state.wall.chips[msg.toggle] = not state.wall.chips[msg.toggle]
			state.wall.page = nil
			return wall_changed(state)
		elseif msg.wall_letter then
			state.wall.letter = if state.wall.letter == msg.wall_letter then nil else msg.wall_letter
			state.wall.page = nil
			return wall_changed(state)
		elseif msg.select and (msg.select == "all" or msg.select == "watched" or msg.select == "new" or msg.select == "airing") then
			state.week_show = msg.select
			return state, to_library({ week = state.week, show = state.week_show })
		elseif msg.select then
			state.wall.sort = msg.select
			state.wall.page = nil
			return wall_changed(state)
		elseif msg.pick then
			state.selected = msg.pick.id
			return state, open(msg.pick)
		elseif msg.forget then
			return state, to_library(msg)
		elseif msg.open then
			return state, open(msg.open)
		elseif msg.play then
			local play = table.clone(msg.play)
			if msg.over then
				play.start = 0
			end
			return state,
				{
					{ to = "provider:engine", msg = { play = play } },
					{ to = "shell", msg = { screen = "player" } },
				}
		end
		if msg.episodes_page then
			return state, to_library({ detail = msg.series, season = msg.season, kind = "Series", page = math.max(0, msg.episodes_page) })
		end
		if msg.season then
			return state, to_library({ detail = msg.series, season = msg.season, kind = "Series" })
		end
	end,

	view = function(state, app)
		local library: any = (app :: any).library or {}
		local window: any = app.window
		local width, height = window.width or 1280, window.height or 800
		if library.state == "signed-out" or (library.servers and #library.servers == 0 and library.state ~= "starting") then
			return ui.column { grow = true, class = "page", ui.row { drag = true, class = "drag-strip" }, sign_in(state, library) }
		end
		local shelf = library.shelf
		local current = if shelf then shelf.library else "home"
		local style = if shelf then state.library_style else state.home_style
		-- Index shows a title's page in its own right half.
		if style == "index" then
			local groups = if shelf then { { label = shelf.name, items = shelf.items or {} } } else home_groups(library)
			return index_view(state, library, groups, current, width, if shelf then { page = shelf.page, pages = shelf.pages } else nil)
		end
		if library.detail and library.detail.item then
			return page(title_detail { detail = library.detail, width = width - 48 }, library, current)
		end
		if shelf then
			if style == "projection" then
				return projection(
					state,
					library,
					{ { id = shelf.library, label = shelf.name, items = shelf.items or {} } },
					width,
					height,
					{ page = shelf.page, pages = shelf.pages }
				)
			end
			return poster_wall { shelf = shelf, tabs = tabs(library), wall = state.wall, width = width }
		end
		if style == "tonight" then
			return tonight_home { home = library.home, tabs = tabs(library), width = width, clock = library.clock }
		elseif style == "week" then
			return week_board { week = library.week, tabs = tabs(library), width = width, show = state.week_show }
		elseif style == "projection" then
			return projection(state, library, home_sections(library), width, height, nil)
		end
		return marquee_home { home = library.home, tabs = tabs(library), featured = state.featured, width = width, height = height }
	end,
}
