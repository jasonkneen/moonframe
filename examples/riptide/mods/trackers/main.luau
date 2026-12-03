-- The Trackers page: what each tracker's torrents uploaded and their share
-- ratio, tracker errors, and the private torrents that could count as a
-- hit and run if removed now, with how far they are toward a full share or
-- 72 hours of seeding. Figures come from the torrent provider, which works
-- them out only while this page shows.

local dashboard_card = use "dashboard-card"
local empty_state = use "empty-state"
local loading = use "loading"
local meter = use "meter"
local pill = use "pill"
local stat_tile = use "stat-tile"
local status_dot = use "status-dot"
local table_view = use "table"

local function tracker_rows(list: { any }): { any }
	local rows: { any } = {}
	for _, tracker in list do
		local announces = if tracker.errors > 0
			then pill { label = `{tracker.errors} with errors`, tone = "danger" }
			else pill { label = "All working", tone = "success" }
		table.insert(rows, {
			id = tracker.id,
			tracker = ui.row {
				gap = "small",
				align = "center",
				status_dot { status = tracker.errors > 0 and "dnd" or "online" },
				ui.text { tracker.label },
				tracker.private and ui.icon { "lock", tone = "muted", tooltip = "Private" } or nil,
			},
			announces = announces,
			torrents = tostring(tracker.torrents),
			seeding = tostring(tracker.seeding),
			uploaded = tracker.uploaded,
			ratio = tracker.ratio,
		})
	end
	return rows
end

local function at_risk(list: { any })
	if #list == 0 then
		return empty_state { icon = "circle-check", title = "Nothing at risk", message = "Every private torrent has a full share or three days of seeding." }
	end
	local items: { [any]: any } = { gap = "normal" }
	for _, torrent in list do
		table.insert(items, ui.row {
			gap = "normal",
			align = "center",
			msg = { select = torrent.id },
			to = "provider:torrent",
			ui.column {
				grow = true,
				gap = "none",
				ui.text { torrent.name, weight = "medium", truncate = true },
				ui.text { `{torrent.tracker} · {torrent.detail}`, size = "small", tone = "muted" },
			},
			meter { value = torrent.progress, width = 120 },
		})
	end
	return ui.column(items)
end

return mod {
	region = "trackers",
	title = "Trackers",

	view = function(_state, app)
		local torrent = app.torrent
		local page = torrent and torrent.trackers
		if not page then
			return loading { block = true, text = "Counting…" }
		end
		local ratio = torrent.status and torrent.status.ratio or "—"
		return ui.column {
			grow = true,
			gap = "large",
			scroll = true,
			style = { padding = 24 },
			ui.row {
				align = "center",
				gap = "normal",
				ui.text { "Trackers", size = "large", weight = "bold" },
				ui.spacer(),
				ui.button { "Announce all again", icon = "refresh-cw", small = true, variant = "outline", msg = { reannounce = "all" }, to = "provider:torrent" },
			},
			ui.row {
				gap = "normal",
				ui.column { grow = true, stat_tile { label = "Overall ratio", value = ratio, icon = "repeat", detail = "as qBittorrent counts it" } },
				ui.column { grow = true, stat_tile { label = "Uploaded", value = page.uploaded, icon = "arrow-up", detail = "by the torrents here" } },
				ui.column { grow = true, stat_tile { label = "Seeding", value = tostring(page.seeding), icon = "upload", detail = `of {page.total} torrents` } },
				ui.column {
					grow = true,
					stat_tile { label = "Hit-and-run risk", value = tostring(#page.at_risk), icon = "triangle-alert", detail = "private, under a share and 72h" },
				},
			},
			table_view {
				bordered = true,
				sortable = false,
				columns = {
					{ key = "tracker", title = "Tracker" },
					{ key = "announces", title = "Announces", width = 150 },
					{ key = "torrents", title = "Torrents", width = 80, align = "right", mono = true },
					{ key = "seeding", title = "Seeding", width = 80, align = "right", mono = true },
					{ key = "uploaded", title = "Uploaded", width = 100, align = "right", mono = true },
					{ key = "ratio", title = "Ratio", width = 70, align = "right", mono = true },
				},
				rows = tracker_rows(page.trackers),
				empty = "No trackers yet",
			},
			dashboard_card { title = "Needs seeding", icon = "clock", meta = ui.badge(tostring(#page.at_risk)), at_risk(page.at_risk) },
		}
	end,
}
