-- The toolbar: Add, the actions on the selected torrent (start, stop,
-- reannounce, recheck, remove), the search, and which qBittorrent this is.
-- It owns the Add dialog (magnet links, .torrent files picked or dropped on
-- the list, category, tags, options) and the question before removing,
-- which warns when a private torrent could count as a hit and run. A
-- .torrent added shows what it holds, and when the same files are already
-- seeded under another tracker it offers to cross-seed them: added where
-- they are, each .torrent at its own match's folder, checked first and
-- started only when every piece is there, so nothing downloads over them.
-- It also owns the Create dialog (riptide-create).

local checkbox = use "checkbox"
local chips = use "chips"
local dialog = use "dialog"
local dropdown = use "dropdown"
local file_card = use "file-card"
local form_grid = use "form-grid"
local icon_button = use "icon-button"
local riptide_create = use "riptide-create"
local search = use "search-field"

type State = {
	query: string,
	adding: boolean,
	links: string,
	files: { string },
	category: string,
	tags: { string },
	start: boolean,
	sequential: boolean,
	skip_check: boolean,
	category_open: boolean,
	removing: boolean,
	delete_files: boolean,
	-- Cross-seeding: where each picked .torrent's content already is, by
	-- the .torrent's path.
	cross: { [string]: string },
	-- The Create dialog.
	creating: boolean,
	create: {
		source: string,
		trackers: string,
		private: boolean,
		tag: string,
		comment: string,
		seed: boolean,
		category: string,
		category_open: boolean,
	},
}

local function fresh_add(state: State)
	state.links = ""
	state.files = {}
	state.tags = {}
	state.start = true
	state.sequential = false
	state.skip_check = false
	state.category_open = false
	state.cross = {}
end

local function fresh_create(state: State)
	local keep = state.create
	state.create = {
		source = "",
		-- The trackers and tag are kept: one tends to create for the same one.
		trackers = keep and keep.trackers or "",
		private = true,
		tag = keep and keep.tag or "",
		comment = "",
		seed = true,
		category = keep and keep.category or "",
		category_open = false,
	}
end

local function base_name(path: string): string
	return string.match(path, "[^/\\]+$") or path
end

local function torrent(msg: any): any
	return { to = "provider:torrent", msg = msg }
end

-- What a picked .torrent holds, and the offer to cross-seed it.
local function preview(state: State, path: string, index: number, info: any)
	if not info or info.error then
		return file_card {
			name = base_name(path),
			detail = info and info.error or path,
			layout = "row",
			remove = { unpick = index },
		}
	end
	local words = { info.size }
	if info.private then
		table.insert(words, "private")
	end
	if #info.trackers > 0 then
		table.insert(words, info.trackers[1])
	end
	if info.source ~= "" then
		table.insert(words, `source {info.source}`)
	end
	local offers: { [any]: any } = { gap = "small" }
	table.insert(offers, file_card { name = info.name, detail = table.concat(words, " · "), layout = "row", remove = { unpick = index } })
	if info.already then
		table.insert(offers, ui.text { "Already in qBittorrent: adding it again does nothing.", tone = "warning", size = "small" })
	end
	for _, match in info.matches or {} do
		table.insert(offers, checkbox {
			label = `Cross-seed from {match.name}{match.tracker ~= "" and " on " .. match.tracker or ""}`,
			description = `Seed from {match.save_path}: its files are checked first, and nothing downloads`,
			checked = state.cross[path] == match.save_path,
			msg = { cross = match.save_path, path = path },
		})
	end
	return ui.column(offers)
end

-- The Add dialog's body.
local function add_body(state: State, filters: any, inspected: any)
	local categories = { { id = "", label = "None" } }
	for _, item in filters.categories or {} do
		if item.id ~= "" then
			table.insert(categories, { id = item.id, label = item.label })
		end
	end
	local tags = {}
	for _, item in filters.tags or {} do
		if item.id ~= "" then
			table.insert(tags, { id = item.id, label = item.label })
		end
	end
	local by_path = {}
	for _, info in inspected or {} do
		by_path[info.path] = info
	end
	local files: { [any]: any } = { gap = "normal" }
	for index, path in state.files do
		table.insert(files, preview(state, path, index, by_path[path]))
	end
	return ui.column {
		gap = "large",
		ui.input {
			id = "riptide-add-links",
			value = state.links,
			multiline = true,
			rows = 3,
			max_rows = 8,
			mono = true,
			focus = true,
			placeholder = "Magnet links or .torrent URLs, one a line",
			change = "links",
		},
		ui.row {
			gap = "small",
			align = "center",
			ui.button { "Choose .torrent files…", icon = "file", small = true, variant = "outline", msg = "pick" },
			ui.text { "or drop them on the list", tone = "muted", size = "small" },
		},
		#files > 0 and ui.column(files) or nil,
		form_grid {
			label_width = 100,
			rows = {
				{
					label = "Category",
					control = dropdown {
						icon = "folder",
						options = categories,
						selected = state.category,
						value = state.category == "" and "None" or state.category,
						open = state.category_open,
						toggle = "category-menu",
						dismiss = "category-close",
						event = "category",
						trigger_width = 220,
					},
					hint = "Its save path comes from the category in qBittorrent",
				},
				#tags > 0 and {
					label = "Tags",
					control = chips { chips = tags, selected = state.tags, event = "tag" },
				} or nil,
				{
					label = "Options",
					control = ui.column {
						gap = "small",
						checkbox { label = "Start now", checked = state.start, msg = "toggle-start" },
						checkbox { label = "Download in order (to play while it comes)", checked = state.sequential, msg = "toggle-sequential" },
						checkbox {
							label = "Skip hash check",
							description = "The files are already there, as when cross-seeding",
							checked = state.skip_check,
							msg = "toggle-skip",
						},
					},
				},
			},
		},
	}
end

-- What removing the selected torrent asks.
local function remove_question(state: State, selected: any)
	local message = "Its files stay where they are unless you tick below."
	if selected.hit_and_run then
		message = `This private torrent has a ratio of {selected.ratio} after {selected.seeded} of seeding. Most private trackers ask for a full share or about 72 hours: removing it now may count as a hit and run.`
	end
	return dialog {
		open = state.removing,
		dismiss = "remove-cancel",
		title = `Remove {selected.name}?`,
		icon = selected.hit_and_run and "triangle-alert" or "trash-2",
		tone = selected.hit_and_run and "warning" or "danger",
		size = "small",
		plain = true,
		submit = "remove-confirm",
		buttons = {
			{ label = "Cancel", msg = "remove-cancel", variant = "ghost" },
			{ label = state.delete_files and "Remove with files" or "Remove", msg = "remove-confirm", variant = "danger" },
		},
		ui.column {
			gap = "normal",
			ui.text { message, tone = if selected.hit_and_run then nil else "muted" },
			checkbox { label = "Also delete its files", checked = state.delete_files, msg = "toggle-delete" },
		},
	}
end

-- The Create dialog around riptide-create, its buttons following the job.
local function create_dialog(state: State, torrent_data: any)
	local creating = torrent_data.creating
	local running = creating ~= nil and not creating.finished
	local done = creating ~= nil and creating.finished
	local buttons
	if running then
		buttons = { { label = "Cancel", msg = "create-cancel", variant = "ghost" } }
	elseif done then
		buttons = { { label = "Done", msg = "close-create", variant = "primary" } }
	else
		buttons = {
			{ label = "Cancel", msg = "close-create", variant = "ghost" },
			{ label = "Create", msg = "create", variant = "primary", disabled = state.create.source == "" },
		}
	end
	local create = state.create
	return dialog {
		open = state.creating,
		dismiss = "close-create",
		title = "Create a torrent",
		icon = "square-pen",
		size = "large",
		buttons = buttons,
		riptide_create {
			source = create.source,
			trackers = create.trackers,
			private = create.private,
			tag = create.tag,
			comment = create.comment,
			seed = create.seed,
			category = create.category,
			category_open = create.category_open,
			categories = (torrent_data.filters and torrent_data.filters.categories) or {},
			creating = creating,
			to = "toolbar",
		},
	}
end

return mod<<State>> {
	region = "top",
	title = "Toolbar",

	init = function(previous)
		local state = previous or {} :: any
		state.query = state.query or ""
		state.category = state.category or ""
		state.adding = false
		state.removing = false
		state.delete_files = false
		state.creating = false
		fresh_add(state)
		fresh_create(state)
		return state
	end,

	update = function(state, msg)
		if type(msg) == "table" then
			if msg.msg == "query" then
				state.query = msg.value or ""
				return state, { torrent { query = state.query } }
			elseif msg.msg == "links" then
				state.links = msg.value or ""
			elseif msg.reply == "picked" or msg.files then
				-- Picked in the system's panel, or dropped on the list.
				for _, path in msg.paths or msg.files or {} do
					if string.lower(string.sub(path, -8)) == ".torrent" and not table.find(state.files, path) then
						table.insert(state.files, path)
					end
				end
				state.adding = state.adding or #state.files > 0
				return state, { torrent { inspect = state.files } }
			elseif msg.unpick then
				local path = state.files[msg.unpick]
				if path then
					state.cross[path] = nil
				end
				table.remove(state.files, msg.unpick)
				return state, { torrent { inspect = state.files } }
			elseif msg.cross and msg.path then
				state.cross[msg.path] = if state.cross[msg.path] == msg.cross then nil else msg.cross
			elseif msg.reply == "create-source" and msg.paths and msg.paths[1] then
				state.create.source = msg.paths[1]
			elseif msg.msg == "create-trackers" then
				state.create.trackers = msg.value or ""
			elseif msg.msg == "create-tag" then
				state.create.tag = msg.value or ""
			elseif msg.msg == "create-comment" then
				state.create.comment = msg.value or ""
			elseif msg.create_category ~= nil then
				state.create.category = msg.create_category
				state.create.category_open = false
			elseif msg.category ~= nil then
				state.category = msg.category
				state.category_open = false
			elseif msg.tag then
				local at = table.find(state.tags, msg.tag)
				if at then
					table.remove(state.tags, at)
				else
					table.insert(state.tags, msg.tag)
				end
			end
			return state
		end
		if msg == "clear" then
			state.query = ""
			return state, { torrent { query = "" } }
		elseif msg == "open-add" then
			fresh_add(state)
			state.adding = true
		elseif msg == "close-add" then
			state.adding = false
		elseif msg == "pick" then
			return state, { { to = "app:pick", msg = { kind = "open", types = { "torrent" }, multiple = true, reply = "picked" } } }
		elseif msg == "category-menu" then
			state.category_open = not state.category_open
		elseif msg == "category-close" then
			state.category_open = false
		elseif msg == "toggle-start" then
			state.start = not state.start
		elseif msg == "toggle-sequential" then
			state.sequential = not state.sequential
		elseif msg == "toggle-skip" then
			state.skip_check = not state.skip_check
		elseif msg == "open-create" then
			fresh_create(state)
			state.creating = true
			return state, { torrent { forget_created = true } }
		elseif msg == "close-create" then
			state.creating = false
			return state, { torrent { forget_created = true } }
		elseif msg == "create-pick-file" then
			return state, { { to = "app:pick", msg = { kind = "open", reply = "create-source" } } }
		elseif msg == "create-pick-folder" then
			return state, { { to = "app:pick", msg = { kind = "folder", reply = "create-source" } } }
		elseif msg == "create-private" then
			state.create.private = not state.create.private
		elseif msg == "create-seed" then
			state.create.seed = not state.create.seed
		elseif msg == "create-category-menu" then
			state.create.category_open = not state.create.category_open
		elseif msg == "create-category-close" then
			state.create.category_open = false
		elseif msg == "create" then
			local create = state.create
			return state,
				{
					torrent {
						create = {
							source = create.source,
							trackers = create.trackers,
							private = create.private,
							tag = create.tag,
							comment = create.comment,
							seed = create.seed,
							category = create.category,
						},
					},
				}
		elseif msg == "create-cancel" then
			return state, { torrent { cancel_create = true } }
		elseif msg == "add" then
			state.adding = false
			-- Each cross-seed on its own, at its own match's folder; the rest
			-- together.
			local plain = {}
			local effects = {}
			for _, path in state.files do
				local folder = state.cross[path]
				if folder then
					table.insert(effects, torrent {
						add = {
							files = { path },
							category = state.category,
							tags = state.tags,
							save_path = folder,
							cross_seed = true,
						},
					})
				else
					table.insert(plain, path)
				end
			end
			if #plain > 0 or string.find(state.links, "%S") then
				table.insert(effects, 1, torrent {
					add = {
						links = state.links,
						files = plain,
						category = state.category,
						tags = state.tags,
						stopped = not state.start,
						skip_check = state.skip_check,
						sequential = state.sequential,
					},
				})
			end
			return state, effects
		elseif msg == "remove" then
			state.removing = true
			state.delete_files = false
		elseif msg == "remove-cancel" then
			state.removing = false
		elseif msg == "toggle-delete" then
			state.delete_files = not state.delete_files
		elseif msg == "remove-confirm" then
			state.removing = false
			return state, { torrent { remove = { files = state.delete_files } } }
		end
		return state
	end,

	view = function(state, app)
		local torrent_data = app.torrent
		local engine = torrent_data and torrent_data.engine
		local selected = torrent_data and torrent_data.selected
		local label = engine and engine.name or "qBittorrent"
		if engine and engine.version ~= "" then
			label = `{engine.name} {engine.version}`
		end
		local connected = engine ~= nil and engine.connected
		local none = selected == nil
		local can_add = state.links ~= "" or #state.files > 0
		return ui.row {
			grow = true,
			gap = "small",
			align = "center",
			style = { padding = { 8, 12 } },
			ui.icon { "share", tone = "accent" },
			ui.text { "Riptide", weight = "semibold" },
			ui.text { "·", tone = "muted" },
			ui.text { label, tone = "muted", size = "small" },
			ui.divider(),
			ui.button { "Add", icon = "plus", small = true, variant = "primary", msg = "open-add", disabled = not connected },
			icon_button { icon = "square-pen", tooltip = "Create a torrent", size = "small", msg = "open-create" },
			icon_button { icon = "play", tooltip = "Start", size = "small", disabled = none, msg = { start = true }, to = "provider:torrent" },
			icon_button { icon = "pause", tooltip = "Stop", size = "small", disabled = none, msg = { stop = true }, to = "provider:torrent" },
			icon_button { icon = "refresh-cw", tooltip = "Announce again to its trackers", size = "small", disabled = none, msg = { reannounce = true }, to = "provider:torrent" },
			icon_button { icon = "list-checks", tooltip = "Check its files again", size = "small", disabled = none, msg = { recheck = true }, to = "provider:torrent" },
			icon_button { icon = "trash-2", tooltip = "Remove", size = "small", tone = "danger", disabled = none, msg = "remove" },
			ui.spacer(),
			search {
				id = "riptide-search",
				value = state.query,
				placeholder = "Filter torrents…",
				icon = true,
				width = 280,
				change = "query",
				cancel = "clear",
			},
			icon_button {
				icon = "rotate-ccw",
				tooltip = "Reconnect to qBittorrent",
				size = "small",
				msg = { reconnect = true },
				to = "provider:torrent",
			},
			torrent_data and dialog {
				open = state.adding,
				dismiss = "close-add",
				title = "Add torrents",
				icon = "plus",
				size = "large",
				submit = can_add and "add" or nil,
				buttons = {
					{ label = "Cancel", msg = "close-add", variant = "ghost" },
					{ label = "Add", msg = "add", variant = "primary", disabled = not can_add },
				},
				add_body(state, torrent_data.filters or {}, torrent_data.inspected),
			} or nil,
			torrent_data and create_dialog(state, torrent_data) or nil,
			selected and remove_question(state, selected) or nil,
		}
	end,
}
