-- Left conversation sidebar: `search-field`, `pill-tabs` filter strip,
-- Moonframe's built-in `conversation-list` grouped into Pinned & Recent,
-- and a collapsible Archived Chats section.

local conversation_list = use "conversation-list"
local pill_tabs = use "pill-tabs"
local search_field = use "search-field"

type State = {}

local function matches(conv: any, query: string, filter: string): boolean
	if conv.archived then
		return false
	end
	if filter == "unread" and (conv.unread or 0) <= 0 then
		return false
	elseif filter == "pinned" and not conv.pinned then
		return false
	elseif filter == "requests" and not conv.is_request then
		return false
	end
	if query ~= "" then
		local q = string.lower(query)
		local name = string.lower(conv.name or "")
		local preview = string.lower(conv.preview or "")
		if not string.find(name, q, 1, true) and not string.find(preview, q, 1, true) then
			return false
		end
	end
	return true
end

local function to_row(conv: any): any
	local preview = conv.preview or ""
	if conv.is_request then
		preview = `[Request] {preview}`
	elseif conv.muted and preview ~= "" then
		preview = `[Muted] {preview}`
	end
	return {
		id = conv.id,
		name = conv.name,
		preview = preview,
		time = conv.time,
		unread = conv.unread,
		online = conv.online,
		color = conv.color,
		mine = conv.mine,
		verified = conv.verified,
	}
end

return mod<<State>> {
	init = function(previous)
		return previous or {}
	end,

	update = function(state, msg)
		if type(msg) == "table" then
			if msg.select then
				return state, { { to = "provider:relay", msg = { cmd = "select_chat", id = msg.select } } }
			elseif msg.filter then
				return state, { { to = "provider:relay", msg = { cmd = "set_filter", filter = msg.filter } } }
			elseif msg.search ~= nil then
				return state, { { to = "provider:relay", msg = { cmd = "set_search", query = msg.value or "" } } }
			end
		elseif msg == "clear-search" then
			return state, { { to = "provider:relay", msg = { cmd = "set_search", query = "" } } }
		end
	end,

	view = function(_state, app)
		local relay = app.relay
		local all = if relay and relay.conversations then relay.conversations else {}
		local selected = if relay then relay.selected else nil
		local query = if relay and relay.search then relay.search else ""
		local filter = if relay and relay.filter then relay.filter else "all"
		local unread_total = if relay and relay.unread_total then relay.unread_total else 0
		local req_count = if relay and relay.request_count then relay.request_count else 0
		local archived_count = if relay and relay.archived_count then relay.archived_count else 0
		local archived_open = if relay then relay.archived_open == true else false

		local pinned: { any } = {}
		local recent: { any } = {}
		local archived: { any } = {}

		for _, conv in all do
			if conv.archived then
				table.insert(archived, to_row(conv))
			elseif matches(conv, query, filter) then
				if conv.pinned and filter == "all" and query == "" then
					table.insert(pinned, to_row(conv))
				else
					table.insert(recent, to_row(conv))
				end
			end
		end

		return ui.column {
			class = "rl-sidebar",
			grow = true,
			gap = "none",
			ui.column {
				class = "rl-sidebar-head",
				shrink = false,
				ui.row {
					align = "center",
					ui.text { "Chats", weight = "semibold" },
					ui.spacer(),
					ui.button {
						icon = "user-plus",
						variant = "ghost",
						small = true,
						tooltip = "Invite a contact",
						msg = { cmd = "open_modal", modal = "invite" },
						to = "provider:relay",
					},
				},
				search_field {
					id = "relay-search",
					value = query,
					placeholder = "Search people or messages…",
					change = { search = true },
					cancel = "clear-search",
				},
				pill_tabs {
					selected = filter,
					event = "filter",
					items = {
						{ id = "all", icon = "message-square", label = "All" },
						{ id = "unread", icon = "bell", label = "Unread", count = if unread_total > 0 then unread_total else nil },
						{ id = "pinned", icon = "pin", label = "Pinned" },
						{ id = "requests", icon = "shield", label = "Requests", count = if req_count > 0 then req_count else nil },
					},
				},
			},
			ui.column {
				scroll = true,
				grow = true,
				gap = "none",
				style = { padding = { 4, 6 } },
				#pinned > 0 and ui.text { "PINNED", class = "rl-section-label" },
				#pinned > 0 and conversation_list {
					conversations = pinned,
					selected = selected,
				},
				#pinned > 0 and #recent > 0 and ui.text { "RECENT", class = "rl-section-label" },
				(#recent > 0 or #pinned == 0) and conversation_list {
					conversations = recent,
					selected = selected,
					empty = if query ~= "" then `No chats matching "{query}"` else "No conversations in this filter",
				},
			},
			archived_count > 0 and ui.column {
				gap = "none",
				shrink = false,
				ui.row {
					class = "rl-archived-bar",
					align = "center",
					msg = { cmd = "toggle_archived" },
					to = "provider:relay",
					ui.icon { name = "archive", size = "small" },
					ui.text { "Archived Chats", size = "small", weight = "medium" },
					ui.spacer(),
					ui.badge { tostring(archived_count) },
				},
				archived_open and ui.column {
					style = { padding = { 0, 6, 8, 6 } },
					conversation_list {
						conversations = archived,
						selected = selected,
					},
				},
			},
		}
	end,
}
