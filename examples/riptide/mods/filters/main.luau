-- The filters: status, categories, tags and trackers, each with its count.
-- A click sends the filter to the torrent provider, which keeps it.

local sidebar = use "sidebar"

type State = { folded: { [string]: boolean } }

local GROUPS = {
	{ key = "status", kind = "status", title = "Status" },
	{ key = "categories", kind = "category", title = "Categories" },
	{ key = "tags", kind = "tag", title = "Tags" },
	{ key = "trackers", kind = "tracker", title = "Trackers" },
}

local function detail(kind: string, item: any): string?
	if kind ~= "tracker" then
		return nil
	end
	local words = {}
	if item.private then
		table.insert(words, "private")
	end
	if (item.errors or 0) > 0 then
		table.insert(words, `{item.errors} error{item.errors == 1 and "" or "s"}`)
	end
	return #words > 0 and table.concat(words, " · ") or nil
end

return mod<<State>> {
	region = "left",
	title = "Filters",

	init = function(previous)
		return previous or { folded = {} }
	end,

	update = function(state, msg)
		if type(msg) == "table" and msg.toggle then
			state.folded[msg.toggle] = not state.folded[msg.toggle]
		end
		return state
	end,

	view = function(state, app)
		local torrent = app.torrent
		local filters = torrent and torrent.filters
		if not filters then
			return ui.column { grow = true }
		end
		local chosen = torrent.choice.filter
		local sections = {}
		for _, group in GROUPS do
			local section: { [any]: any } = {
				title = group.title,
				id = group.key,
				collapsed = state.folded[group.key],
				-- Status counts torrents; the others how many they list.
				count = group.kind == "status" and torrent.total or nil,
			}
			for _, item in filters[group.key] or {} do
				-- "Uncategorized" and the like only while they hold something.
				if item.id == "" and item.count == 0 then
					continue
				end
				local selected = chosen.kind == group.kind and chosen.id == item.id
				table.insert(section, ui.item {
					item.label,
					detail = detail(group.kind, item),
					badge = tostring(item.count),
					selected = selected,
					msg = { filter = { kind = group.kind, id = item.id } },
					to = "provider:torrent",
				})
			end
			-- Status always shows; the others only once they hold something.
			if group.kind == "status" or #section > 0 then
				table.insert(sections, section)
			end
		end
		return sidebar { sections = sections }
	end,
}
