-- The Inbox, drawn in the sidebar's place while the rail's Inbox tile is on:
-- direct messages and channels that mention you, from every open connection
-- (Demo, each IRC network, Campfire), unread first. The network sits in each
-- row's muted time label ("Libera.Chat · 10:44 AM").

local dm_row = use "dm-row"

type State = {}

local function section(label: string): Element
	return ui.row {
		class = "ch-sidebar-section",
		align = "center",
		ui.text { label, size = "small", weight = "semibold" },
	}
end

local function row(item: any): Element
	return dm_row {
		name = item.name,
		color = item.color,
		presence = item.presence,
		preview = if item.preview ~= "" then item.preview else nil,
		time = if item.time ~= "" then `{item.network} · {item.time}` else item.network,
		unread = item.unread == true,
		mentions = if item.mentions and item.mentions > 0 then item.mentions else nil,
		selected = item.selected == true,
		tooltip = `{item.name} on {item.network}`,
		msg = { cmd = "inbox_open", connection = item.connection, channel_id = item.channel_id },
		to = "provider:chorus",
	}
end

return mod<<State>> {
	init = function()
		return {}
	end,

	view = function(_, app)
		local chorus = app.chorus
		local rows: { any } = if chorus then chorus.inbox or {} else {}
		local unread = 0
		for _, item in rows do
			if item.unread then
				unread += 1
			end
		end

		local list: { Element } = {}
		local earlier = false
		if #rows == 0 then
			table.insert(list, ui.column {
				align = "center",
				padding = "large",
				gap = "small",
				ui.icon { name = "inbox", size = "title", tone = "muted" },
				ui.text { "Nothing waiting", weight = "medium" },
				ui.text { "Direct messages and mentions from every network land here.", size = "small", tone = "muted", wrap = true },
			})
		else
			if unread > 0 then
				table.insert(list, section("UNREAD"))
			end
			for _, item in rows do
				if not item.unread and not earlier then
					earlier = true
					table.insert(list, section("EARLIER"))
				end
				table.insert(list, row(item))
			end
		end

		local scroll: { [any]: any } = { grow = true, scroll = true, style = { padding = { 6, 4 } }, gap = "none" }
		for i, el in list do
			scroll[i] = el
		end

		return ui.column {
			class = "ch-sidebar",
			grow = true,
			gap = "none",
			ui.row {
				class = "ch-sidebar-head",
				align = "center",
				shrink = false,
				ui.column {
					gap = "none",
					grow = true,
					ui.text { "Inbox", weight = "semibold" },
					ui.text {
						if unread > 0 then `{unread} unread · every network` else "DMs and mentions, every network",
						size = "small",
						tone = "muted",
						truncate = true,
					},
				},
			},
			ui.column(scroll :: any),
		}
	end,
}
