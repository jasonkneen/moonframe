-- The torrents: one row each, sortable by any column. A click selects one
-- (its details show below); the torrent provider keeps the sort and the
-- selection. Until qBittorrent answers, it says why and offers to retry.
-- .torrent files dropped on it open the toolbar's Add dialog. A red strip
-- across the top says so while the VPN guard holds the torrents.

local banner = use "banner"
local empty_state = use "empty-state"
local error_state = use "error-state"
local loading = use "loading"
local pill = use "pill"
local progress = use "progress"
local table_view = use "table"

local COLUMNS = {
	{ key = "name", title = "Name" },
	{ key = "size", title = "Size", width = 76, align = "right", mono = true },
	{ key = "progress", title = "Progress", width = 104 },
	{ key = "status", title = "Status", width = 124 },
	{ key = "tracker", title = "Tracker", width = 128, muted = true },
	{ key = "seeds", title = "Seeds", width = 76, align = "right", mono = true },
	{ key = "peers", title = "Peers", width = 76, align = "right", mono = true },
	{ key = "down", title = "Down", width = 84, align = "right", mono = true },
	{ key = "up", title = "Up", width = 84, align = "right", mono = true },
	{ key = "ratio", title = "Ratio", width = 56, align = "right", mono = true },
	{ key = "eta", title = "ETA", width = 56, align = "right", muted = true },
}

-- The strip shown while the guard holds or warns, by its state.
local GUARD = {
	blocked = "The VPN is down: every torrent is stopped, and nothing goes out another way. They start again when it is back.",
	leak = "Trackers saw this computer's own address, so every torrent is stopped. Check the VPN, then run the leak check again.",
	exposed = "The VPN is down and the kill switch is off: torrents are still trying.",
}

local BAR = { success = "success", danger = "danger", muted = "muted", warning = "warning" }

local function cells(row: any): any
	return {
		id = row.id,
		name = ui.row {
			gap = "small",
			align = "center",
			ui.icon { row.icon, tone = row.tone },
			ui.text { row.name, truncate = true },
			row.private and ui.icon { "lock", tone = "muted", tooltip = "Private torrent" },
		},
		size = row.size,
		progress = progress { value = row.progress, detail = row.percent, width = 90, height = 4, tone = BAR[row.tone] or "accent" },
		status = pill { label = row.status, tone = row.tone == "muted" and "neutral" or row.tone },
		tracker = row.tracker,
		seeds = row.seeds,
		peers = row.peers,
		down = row.down,
		up = row.up,
		ratio = row.ratio,
		eta = row.eta,
	}
end

return mod {
	region = "main",
	title = "Torrents",

	update = function(state, msg)
		if type(msg) == "table" and msg.paths then
			return state, { { to = "toolbar", msg = { files = msg.paths } } }
		end
		return state
	end,

	view = function(_state, app)
		local torrent = app.torrent
		if not torrent then
			return loading { block = true, text = "Starting…" }
		end
		local engine = torrent.engine
		if not engine.connected then
			if engine.error then
				return error_state {
					block = true,
					title = "Can't reach qBittorrent",
					message = `Riptide reads the torrents of a qBittorrent you run, at {engine.url}. Turn on its Web UI (Options > Web UI), and set the user name in providers/torrent/provider.toml and the password in RIPTIDE_QBITTORRENT_PASSWORD.`,
					details = engine.error,
					retry = { reconnect = true },
					to = "provider:torrent",
				}
			end
			return loading { block = true, text = "Connecting to qBittorrent…", detail = engine.url }
		end
		if torrent.total == 0 then
			-- Still a drop target: the first torrent can be dropped here.
			return ui.column {
				grow = true,
				gap = "none",
				drop = "dropped",
				empty_state {
					icon = "inbox",
					title = "No torrents yet",
					message = "Drop .torrent files here, or choose Add.",
				},
			}
		end
		local rows: { any } = {}
		for _, row in torrent.rows do
			table.insert(rows, cells(row))
		end
		local choice = torrent.choice
		local vpn = torrent.vpn
		local warning: string? = if vpn then GUARD[vpn.state] else nil
		return ui.column {
			grow = true,
			gap = "none",
			drop = "dropped",
			warning and banner {
				text = warning :: string,
				icon = "shield",
				tone = "danger",
				solid = true,
				action = { label = "VPN settings", msg = "vpn-open", to = "statusbar" },
			} or nil,
			table_view {
				grow = true,
				zebra = true,
				columns = COLUMNS,
				rows = rows,
				selected = choice.selected,
				sort = choice.sort,
				descending = choice.descending,
				empty = "No torrent matches this filter",
				to = "provider:torrent",
			},
		}
	end,
}
