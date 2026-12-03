-- Full-pane exploration views: Activity Inbox (`activity-feed`), Global Search
-- (`search-results`), and Channel Browser (`channel-browser`).

local activity_feed = use "activity-feed"
local channel_browser = use "channel-browser"
local search_results = use "search-results"

type State = {
	activity_filter: string,
	browser_query: string,
	browser_filter: string,
	browser_layout: string,
	sort_open: boolean,
	filter_menu_open: boolean,
}

local function send_provider(payload: any): { { to: string, msg: any } }
	return { { to = "provider:chorus", msg = payload } }
end

local FILTER_OPTIONS = {
	{ id = "in-launch", label = "in:#product-launch", icon = "hash" },
	{ id = "in-design", label = "in:#design-systems", icon = "hash" },
	{ id = "from-maya", label = "from:@maya", icon = "user" },
	{ id = "has-file", label = "has:file", icon = "paperclip" },
}

local TOKEN_BY_ID: { [string]: { id: string, key: string, value: string, label: string, icon: string } } = {
	["in-launch"] = { id = "in-launch", key = "in", value = "#product-launch", label = "in:#product-launch", icon = "hash" },
	["in-design"] = { id = "in-design", key = "in", value = "#design-systems", label = "in:#design-systems", icon = "hash" },
	["from-maya"] = { id = "from-maya", key = "from", value = "@maya", label = "from:@maya", icon = "user" },
	["has-file"] = { id = "has-file", key = "has", value = "file", label = "has:file", icon = "paperclip" },
}

return mod<<State>> {
	init = function(previous)
		return previous
			or {
				activity_filter = "all",
				browser_query = "",
				browser_filter = "all",
				browser_layout = "grid",
				sort_open = false,
				filter_menu_open = false,
			}
	end,

	update = function(state, msg)
		-- A field's `change = "name"` arrives as { msg = "name", value = ..., caret = ... };
		-- the handlers below read it as { name = value }.
		if type(msg) == "table" and type(msg.msg) == "string" and msg.value ~= nil then
			if msg.msg == "select" then
				msg = { select = { value = msg.value, caret = msg.caret } }
			else
				msg = { [msg.msg] = msg.value, caret = msg.caret }
			end
		end
		if msg == "close-explore" then
			return state, send_provider({ cmd = "set_view", view = "feed" })
		elseif msg == "clear-browser-query" then
			state.browser_query = ""
		elseif msg == "toggle-browser-layout" then
			state.browser_layout = if state.browser_layout == "grid" then "list" else "grid"
		elseif msg == "clear-search" then
			return state, send_provider({ cmd = "search_update", clear = true })
		elseif msg == "toggle-sort" then
			state.sort_open = not state.sort_open
		elseif msg == "dismiss-sort" then
			state.sort_open = false
		elseif msg == "toggle-filter-menu" then
			state.filter_menu_open = not state.filter_menu_open
		elseif msg == "dismiss-filter-menu" then
			state.filter_menu_open = false
		elseif msg == "read-all-activity" then
			return state, send_provider({ cmd = "activity_read_all" })
		elseif type(msg) == "table" then
			if msg.act_filter then
				state.activity_filter = tostring(msg.act_filter)
			elseif msg.act_jump then
				return state, send_provider({ cmd = "activity_jump", id = msg.act_jump })
			elseif msg.act_read then
				return state, send_provider({ cmd = "activity_read", id = msg.act_read })
			elseif msg.act_dismiss then
				return state, send_provider({ cmd = "activity_dismiss", id = msg.act_dismiss })
			elseif msg.browser_query ~= nil then
				state.browser_query = tostring(msg.browser_query)
			elseif msg.browser_filter then
				state.browser_filter = tostring(msg.browser_filter)
			elseif msg.browser_open then
				return state, send_provider({ cmd = "open_channel", channel_id = msg.browser_open })
			elseif msg.browser_join then
				return state, send_provider({ cmd = "join_channel", channel_id = msg.browser_join })
			elseif msg.browser_leave then
				return state, send_provider({ cmd = "leave_channel", channel_id = msg.browser_leave })
			elseif msg.search_query ~= nil then
				return state, send_provider({ cmd = "search_update", query = tostring(msg.search_query) })
			elseif msg.search_sort then
				state.sort_open = false
				return state, send_provider({ cmd = "search_update", sort = tostring(msg.search_sort) })
			elseif msg.search_add_filter then
				state.filter_menu_open = false
				local fid = tostring(msg.search_add_filter)
				local tok: any = TOKEN_BY_ID[fid]
				if not tok then
					if string.sub(fid, 1, 3) == "in:" then
						local ch_name = string.sub(fid, 4)
						tok = { id = fid, key = "in", value = `#{ch_name}`, label = `in:#{ch_name}`, icon = "hash" }
					elseif string.sub(fid, 1, 5) == "from:" then
						local handle = string.sub(fid, 6)
						tok = { id = fid, key = "from", value = `@{handle}`, label = `from:@{handle}`, icon = "user" }
					end
				end
				if tok then
					return state, send_provider({ cmd = "search_add_token", token = tok })
				end
			elseif msg.search_remove_token then
				return state, send_provider({ cmd = "search_remove_token", id = tostring(msg.search_remove_token) })
			elseif msg.search_jump then
				return state, send_provider({ cmd = "search_jump", id = msg.search_jump })
			elseif msg.cmd then
				return state, send_provider(msg)
			end
		end
	end,

	view = function(state, app)
		local chorus = app.chorus
		if not chorus then
			return ui.column { class = "ch-main", grow = true }
		end

		local view = chorus.view or "activity"

		if view == "activity" then
			return ui.column {
				class = "ch-main",
				grow = true,
				padding = "normal",
				activity_feed {
					title = "Activity Inbox",
					items = chorus.activity or {},
					filter = state.activity_filter,
					event = "act_filter",
					jump = "act_jump",
					mark_read = "read-all-activity",
					read = "act_read",
					dismiss = "act_dismiss",
					close = "close-explore",
					empty_title = "All caught up",
					empty_message = "Trigger a demo @mention or incoming message from the Demo Mode menu.",
					empty_action = "Trigger @mention",
					empty_msg = { cmd = "sim_mention" },
					grow = true,
				},
			}
		end

		if view == "browser" then
			return ui.column {
				class = "ch-main",
				grow = true,
				padding = "normal",
				gap = "small",
				ui.row {
					align = "center",
					justify = "between",
					shrink = false,
					ui.row {
						gap = "small",
						align = "center",
						ui.button { "Back to Feed", icon = "arrow-left", msg = "close-explore" },
					},
					ui.button {
						if state.browser_layout == "grid" then "List Layout" else "Grid Layout",
						icon = if state.browser_layout == "grid" then "list" else "layout-grid",
						msg = "toggle-browser-layout",
					},
				},
				channel_browser {
					title = "Browse Channels",
					subtitle = `Discover and join channels in {if chorus.workspace then chorus.workspace.name else "Moonframe HQ"}`,
					channels = chorus.browser_channels or {},
					query = state.browser_query,
					query_id = "chorus-channel-browser-query",
					search = "browser_query",
					cancel_search = "clear-browser-query",
					filter = state.browser_filter,
					filter_event = "browser_filter",
					layout = state.browser_layout,
					open_event = "browser_open",
					join_event = "browser_join",
					leave_event = "browser_leave",
					fill = true,
				},
			}
		end

		-- Global Search view
		local s = chorus.search or { query = "", tokens = {}, sort = "newest", results = {}, total = 0 }
		-- Live backends (Campfire, IRC, plugged-in servers) filter by their real
		-- channels instead of the demo's.
		local is_campfire = chorus.backend ~= "demo"
		local active_tokens: { [string]: boolean } = {}
		for _, tok in s.tokens or {} do
			if tok.id then
				active_tokens[tok.id] = true
			end
		end

		local filter_options: { any } = FILTER_OPTIONS
		local quick_filters: { any } = {
			{
				id = "in-launch",
				label = "#product-launch",
				icon = "hash",
				active = active_tokens["in-launch"] == true,
				msg = if active_tokens["in-launch"]
					then { search_remove_token = "in-launch" }
					else { search_add_filter = "in-launch" },
			},
			{
				id = "from-maya",
				label = "From Maya",
				icon = "user",
				active = active_tokens["from-maya"] == true,
				msg = if active_tokens["from-maya"]
					then { search_remove_token = "from-maya" }
					else { search_add_filter = "from-maya" },
			},
			{
				id = "has-file",
				label = "Has attachment",
				icon = "paperclip",
				active = active_tokens["has-file"] == true,
				msg = if active_tokens["has-file"]
					then { search_remove_token = "has-file" }
					else { search_add_filter = "has-file" },
			},
		}
		if is_campfire then
			filter_options = {}
			quick_filters = {}
			local ch_count = 0
			for _, ch in chorus.channels or {} do
				if ch.name and ch.name ~= "" and ch_count < 3 then
					local fid = `in:{ch.name}`
					table.insert(filter_options, { id = fid, label = `in:#{ch.name}`, icon = "hash" })
					if ch_count == 0 then
						table.insert(quick_filters, {
							id = fid,
							label = `#{ch.name}`,
							icon = "hash",
							active = active_tokens[fid] == true,
							msg = if active_tokens[fid]
								then { search_remove_token = fid }
								else { search_add_filter = fid },
						})
					end
					ch_count += 1
				end
			end
			local m_count = 0
			for _, m in chorus.members or {} do
				if m.handle and m.handle ~= "" and m_count < 3 then
					local fid = `from:{m.handle}`
					table.insert(filter_options, { id = fid, label = `from:@{m.handle}`, icon = "user" })
					if m_count == 0 then
						table.insert(quick_filters, {
							id = fid,
							label = `From {m.name or m.handle}`,
							icon = "user",
							active = active_tokens[fid] == true,
							msg = if active_tokens[fid]
								then { search_remove_token = fid }
								else { search_add_filter = fid },
						})
					end
					m_count += 1
				end
			end
			table.insert(filter_options, { id = "has-file", label = "has:file", icon = "paperclip" })
			table.insert(quick_filters, {
				id = "has-file",
				label = "Has attachment",
				icon = "paperclip",
				active = active_tokens["has-file"] == true,
				msg = if active_tokens["has-file"]
					then { search_remove_token = "has-file" }
					else { search_add_filter = "has-file" },
			})
		end

		return ui.column {
			class = "ch-main",
			grow = true,
			padding = "normal",
			search_results {
				id = "chorus-global-search",
				title = "Search Workspace",
				query = s.query,
				placeholder = "Search messages, channels, embeds, or authors…",
				tokens = s.tokens,
				quick_filters = quick_filters,
				filter_menu_open = state.filter_menu_open,
				filter_menu_toggle = "toggle-filter-menu",
				filter_menu_dismiss = "dismiss-filter-menu",
				filter_options = filter_options,
				results = s.results,
				total = s.total,
				sort = s.sort,
				sort_open = state.sort_open,
				sort_toggle = "toggle-sort",
				sort_dismiss = "dismiss-sort",
				change = "search_query",
				clear = "clear-search",
				remove_token = "search_remove_token",
				add_filter = "search_add_filter",
				sort_event = "search_sort",
				jump = "search_jump",
				close = "close-explore",
				focus = true,
				grow = true,
			},
		}
	end,
}
