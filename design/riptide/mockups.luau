-- Mockups for: Riptide, a BitTorrent client for private-tracker seeding,
-- bound to a VPN. Four screens, drawn with Moonframe's own components and
-- demo data (no provider yet).

local table_view = use "table"
local status_bar = use "status-bar"
local sidebar = use "sidebar"
local tabs = use "tabs"
local key_values = use "key-values"
local progress = use "progress"
local pill = use "pill"
local icon_button = use "icon-button"
local search = use "search-field"
local stat_tile = use "stat-tile"
local bar_chart = use "bar-chart"
local dashboard_card = use "dashboard-card"
local meter = use "meter"
local status_dot = use "status-dot"
local settings_page = use "settings-page"
local switch = use "switch"
local segmented = use "segmented"
local dropdown = use "dropdown"
local checks = use "checks"
local copy_field = use "copy-field"
local dialog = use "dialog"
local form_grid = use "form-grid"
local checkbox = use "checkbox"
local tree = use "tree"
local notice = use "notice"
local banner = use "banner"

-- Lists in a mockup mix optional fields; typed loosely for the checker.
local function loose(list: { any }): { any }
	return list
end

------------------------------------------------------------------------
-- Demo data

local TORRENTS = loose {
	{ id = "1", name = "debian-13.2.0-amd64-DVD-1.iso", size = "3.9 GiB", done = 1, state = "seeding",
		tracker = "Lumen", seeds = "41 (310)", peers = "3 (12)", down = "", up = "4.2 MiB/s", ratio = "3.42", eta = "∞" },
	{ id = "2", name = "Sprite Fright (2021) 2160p open movie", size = "18.4 GiB", done = 0.63, state = "downloading",
		tracker = "Archivo", seeds = "12 (40)", peers = "4 (9)", down = "11.8 MiB/s", up = "1.1 MiB/s", ratio = "0.18", eta = "9m" },
	{ id = "3", name = "archlinux-2026.12.01-x86_64.iso", size = "1.3 GiB", done = 1, state = "seeding",
		tracker = "DHT · public", seeds = "0 (802)", peers = "6 (64)", down = "", up = "2.6 MiB/s", ratio = "12.1", eta = "∞" },
	{ id = "4", name = "Prelinger Archives — 1950s collection", size = "214 GiB", done = 1, state = "seeding",
		tracker = "Archivo", seeds = "8 (8)", peers = "0 (2)", down = "", up = "0 B/s", ratio = "0.74", eta = "∞" },
	{ id = "5", name = "Blender 5.2 demo files", size = "6.1 GiB", done = 0.12, state = "stalled",
		tracker = "Orbit", seeds = "0 (0)", peers = "0 (1)", down = "0 B/s", up = "", ratio = "0.00", eta = "∞" },
	{ id = "6", name = "LibreOffice 26.2 all platforms", size = "2.2 GiB", done = 1, state = "error",
		tracker = "Orbit", seeds = "—", peers = "—", down = "", up = "", ratio = "1.02", eta = "" },
	{ id = "7", name = "Big Buck Bunny 4K 60fps", size = "9.8 GiB", done = 1, state = "paused",
		tracker = "Lumen", seeds = "—", peers = "—", down = "", up = "", ratio = "2.05", eta = "" },
	{ id = "8", name = "Fedora-Workstation-43-x86_64.iso", size = "2.4 GiB", done = 0.88, state = "downloading",
		tracker = "DHT · public", seeds = "64 (480)", peers = "9 (40)", down = "6.4 MiB/s", up = "380 KiB/s", ratio = "0.11", eta = "1m" },
	{ id = "9", name = "Internet Archive — Grateful Dead 1977-05-08", size = "1.1 GiB", done = 1, state = "seeding",
		tracker = "Lumen", seeds = "22 (90)", peers = "1 (3)", down = "", up = "640 KiB/s", ratio = "5.88", eta = "∞" },
	{ id = "10", name = "NASA Artemis II — raw imagery", size = "48.0 GiB", done = 1, state = "seeding",
		tracker = "Archivo", seeds = "5 (14)", peers = "2 (6)", down = "", up = "8.9 MiB/s", ratio = "1.37", eta = "∞" },
}

local STATES = {
	seeding = { icon = "arrow-up", tone = "success", label = "Seeding" },
	downloading = { icon = "arrow-down", tone = "accent", label = "Downloading" },
	stalled = { icon = "clock", tone = "warning", label = "Stalled" },
	paused = { icon = "pause", tone = "muted", label = "Paused" },
	error = { icon = "triangle-alert", tone = "danger", label = "Tracker error" },
}

local function torrent_rows()
	local rows = {}
	for _, t in TORRENTS do
		local s = STATES[t.state]
		table.insert(rows, {
			id = t.id,
			name = ui.row {
				gap = "small", align = "center",
				ui.icon { s.icon, tone = s.tone },
				ui.text { t.name, truncate = true },
			},
			size = t.size,
			progress = progress { value = t.done, width = 90, height = 4,
				tone = (t.state == "seeding" and "success") or (t.state == "error" and "danger") or (t.state == "paused" and "muted") or "accent" },
			status = pill { label = s.label, tone = s.tone == "muted" and "neutral" or s.tone },
			tracker = t.tracker,
			seeds = t.seeds,
			peers = t.peers,
			down = t.down,
			up = t.up,
			ratio = t.ratio,
			eta = t.eta,
		})
	end
	return rows
end

------------------------------------------------------------------------
-- A: the main window

local function toolbar()
	return ui.row {
		gap = "small", align = "center", padding = "small",
		style = { padding = 8 },
		ui.button { "Add", icon = "plus", small = true, variant = "primary", msg = "add" },
		ui.button { "Magnet", icon = "link", small = true, variant = "outline", msg = "magnet" },
		ui.divider(),
		icon_button { icon = "play", tooltip = "Resume", size = "small", msg = "resume" },
		icon_button { icon = "pause", tooltip = "Pause", size = "small", msg = "pause" },
		icon_button { icon = "trash-2", tooltip = "Remove", size = "small", msg = "remove" },
		icon_button { icon = "refresh-cw", tooltip = "Force reannounce", size = "small", msg = "reannounce" },
		ui.spacer(),
		search { id = "mockup-search", placeholder = "Filter torrents…", icon = true, shortcut = "cmd-f", width = 260 },
		icon_button { icon = "sliders-horizontal", tooltip = "Columns", size = "small", msg = "columns" },
	}
end

local function filters()
	return sidebar {
		sections = loose {
			{ title = "Status", id = "status", count = 214,
				ui.item { "All", badge = "214" },
				ui.item { "Downloading", badge = "3" },
				ui.item { "Seeding", badge = "198", selected = true },
				ui.item { "Paused", badge = "6" },
				ui.item { "Stalled", badge = "5" },
				ui.item { "Errored", badge = "2" },
			},
			{ title = "Categories", id = "cats",
				ui.item { "Linux ISOs", badge = "41" },
				ui.item { "Open movies", badge = "62" },
				ui.item { "Archive", badge = "97" },
				ui.item { "Uncategorized", badge = "14" },
			},
			{ title = "Trackers", id = "trackers",
				ui.item { "Lumen", detail = "private", badge = "88" },
				ui.item { "Archivo", detail = "private", badge = "71" },
				ui.item { "Orbit", detail = "private · 1 error", badge = "25" },
				ui.item { "DHT · public", badge = "30" },
			},
			{ title = "Tags", id = "tags",
				ui.item { "cross-seed", badge = "33" },
				ui.item { "keep", badge = "120" },
			},
		},
	}
end

local function details()
	local trackers = table_view {
		columns = loose {
			{ key = "url", title = "Tracker", mono = true },
			{ key = "status", title = "Status", width = 90 },
			{ key = "seeds", title = "Seeds", width = 56, align = "right" },
			{ key = "leech", title = "Leech", width = 56, align = "right" },
			{ key = "next", title = "Next", width = 60, align = "right", muted = true },
			{ key = "message", title = "Message", muted = true },
		},
		rows = loose {
			{ id = "t1", url = "https://lumen.example/announce/••••••", status = pill { label = "Working", tone = "success" },
				seeds = "41", leech = "3", next = "28m", message = "" },
			{ id = "t2", url = "** [DHT] **", status = pill { label = "Off", tone = "neutral" },
				seeds = "", leech = "", next = "", message = "private torrent" },
			{ id = "t3", url = "** [PeX] **", status = pill { label = "Off", tone = "neutral" },
				seeds = "", leech = "", next = "", message = "private torrent" },
			{ id = "t4", url = "** [LSD] **", status = pill { label = "Off", tone = "neutral" },
				seeds = "", leech = "", next = "", message = "private torrent" },
		},
	}
	return ui.column {
		grow = true, gap = "none",
		tabs { variant = "underline", selected = "trackers", tabs = loose {
			{ id = "general", label = "General", icon = "info" },
			{ id = "trackers", label = "Trackers", icon = "network", badge = 1 },
			{ id = "peers", label = "Peers", icon = "users", badge = 44 },
			{ id = "files", label = "Files", icon = "folder" },
			{ id = "speed", label = "Speed", icon = "chart-line" },
		} },
		ui.row {
			grow = true, gap = "large", padding = "normal",
			ui.column {
				width = 300, gap = "small",
				ui.text { "debian-13.2.0-amd64-DVD-1.iso", weight = "semibold", truncate = true },
				key_values { width = 110, rows = loose {
					{ "Ratio", "3.42 · 13.3 GiB up" },
					{ "Seed time", "41d 6h  (rule: ≥ 7d)" },
					{ "Private", "yes · DHT, PeX, LSD off" },
					{ "Save path", "/Volumes/Seed/linux" },
					{ "Info hash", "v1 + v2 (hybrid)" },
				} },
			},
			ui.column { grow = true, trackers },
		},
	}
end

local function vpn_status_bar()
	return status_bar {
		separators = true,
		left = loose {
			{ icon = "shield", text = "VPN · utun4 · 10.2.0.2", tone = "success", tooltip = "All torrent traffic is bound to utun4" },
			{ icon = "plug", text = "Port 41722 · NAT-PMP", tone = "success", mono = true },
			{ icon = "network", text = "DHT 412 nodes (public only)", tone = "muted" },
			{ icon = "server", text = "Engine: qBittorrent 5.3.1 · localhost:8080", tone = "muted" },
		},
		right = loose {
			{ icon = "arrow-down", text = "18.2 MiB/s", mono = true },
			{ icon = "arrow-up", text = "27.4 MiB/s", mono = true },
			{ icon = "hard-drive", text = "1.82 TiB free" },
			{ icon = "timer", text = "Alt speeds", msg = "alt", tone = "muted" },
		},
	}
end

local function main_window()
	return ui.column {
		grow = true, gap = "none",
		toolbar(),
		ui.divider(),
		ui.hsplit {
			id = "mockup-body",
			ui.pane { size = 230, surface = "sidebar", filters() },
			ui.pane {
				ui.vsplit {
					id = "mockup-main",
					ui.pane {
						table_view {
							grow = true, zebra = true, selected = "1", sort = "up", descending = true,
							columns = loose {
								{ key = "name", title = "Name" },
								{ key = "size", title = "Size", width = 76, align = "right", mono = true },
								{ key = "progress", title = "Progress", width = 104 },
								{ key = "status", title = "Status", width = 112 },
								{ key = "tracker", title = "Tracker", width = 104, muted = true },
								{ key = "seeds", title = "Seeds", width = 72, align = "right", mono = true },
								{ key = "peers", title = "Peers", width = 64, align = "right", mono = true },
								{ key = "down", title = "Down", width = 84, align = "right", mono = true },
								{ key = "up", title = "Up", width = 84, align = "right", mono = true },
								{ key = "ratio", title = "Ratio", width = 56, align = "right", mono = true },
							},
							rows = torrent_rows(),
						},
					},
					ui.pane { size = 250, details() },
				},
			},
		},
		vpn_status_bar(),
	}
end

------------------------------------------------------------------------
-- B: private trackers at a glance

local function trackers_view()
	local per_tracker = table_view {
		bordered = true,
		columns = loose {
			{ key = "tracker", title = "Tracker" },
			{ key = "announce", title = "Announces", width = 120 },
			{ key = "torrents", title = "Seeding", width = 70, align = "right", mono = true },
			{ key = "up", title = "Up · 30d", width = 90, align = "right", mono = true },
			{ key = "ratio", title = "Ratio", width = 60, align = "right", mono = true },
			{ key = "rules", title = "Rules", width = 170, muted = true },
		},
		rows = loose {
			{ id = "lumen", tracker = ui.row { gap = "small", align = "center", status_dot { status = "online" }, ui.text "Lumen" },
				announce = pill { label = "All working", tone = "success" }, torrents = "88", up = "1.9 TiB", ratio = "6.10",
				rules = "seed ≥ 7d or ratio ≥ 1" },
			{ id = "archivo", tracker = ui.row { gap = "small", align = "center", status_dot { status = "online" }, ui.text "Archivo" },
				announce = pill { label = "All working", tone = "success" }, torrents = "71", up = "1.1 TiB", ratio = "2.44",
				rules = "seed ≥ 72h" },
			{ id = "orbit", tracker = ui.row { gap = "small", align = "center", status_dot { status = "dnd" }, ui.text "Orbit" },
				announce = pill { label = "1 unregistered", tone = "danger" }, torrents = "25", up = "210 GiB", ratio = "1.31",
				rules = "seed ≥ 14d · H&R tracked" },
		},
	}

	local at_risk = ui.column {
		gap = "normal",
		ui.row { gap = "normal", align = "center",
			ui.column { grow = true, gap = "none",
				ui.text { "Blender 5.2 demo files", weight = "medium" },
				ui.text { "Orbit · 12% · stalled, no seeds for 3d", size = "small", tone = "muted" } },
			meter { value = 0.12, width = 120, warn = 0.0 } },
		ui.row { gap = "normal", align = "center",
			ui.column { grow = true, gap = "none",
				ui.text { "Sprite Fright 2160p", weight = "medium" },
				ui.text { "Archivo · seeded 0h of 72h", size = "small", tone = "muted" } },
			meter { value = 0.02, width = 120 } },
		ui.row { gap = "normal", align = "center",
			ui.column { grow = true, gap = "none",
				ui.text { "Prelinger Archives — 1950s", weight = "medium" },
				ui.text { "Archivo · ratio 0.74, 61h of 72h", size = "small", tone = "muted" } },
			meter { value = 0.85, width = 120 } },
	}

	return ui.column {
		grow = true, gap = "large", padding = "large", scroll = true,
		ui.row { align = "center", gap = "normal",
			ui.text { "Trackers", size = "large", weight = "bold" },
			ui.spacer(),
			ui.button { "Reannounce all", icon = "refresh-cw", small = true, variant = "outline", msg = "reannounce" },
		},
		ui.row { gap = "normal",
			ui.column { grow = true, stat_tile { label = "Overall ratio", value = "4.81", delta = "+0.12", detail = "vs last week", icon = "repeat" } },
			ui.column { grow = true, stat_tile { label = "Uploaded · 30 days", value = "3.2", unit = "TiB", delta = "+18%", icon = "arrow-up" } },
			ui.column { grow = true, stat_tile { label = "Seeding", value = "198", detail = "of 214 torrents", icon = "upload" } },
			ui.column { grow = true, stat_tile { label = "Hit-and-run risk", value = "2", delta = "+1", good = "down", detail = "below the tracker's rule", icon = "triangle-alert" } },
		},
		per_tracker,
		ui.row { gap = "large",
			dashboard_card { title = "Needs seeding", icon = "clock", meta = ui.badge "3", grow = true, at_risk },
			dashboard_card { title = "Upload by day", icon = "chart-column", grow = true,
				bar_chart { height = 110, axis = true, unit = "G", legend = true, grow = true,
					series = loose { { name = "Lumen", tone = "c1" }, { name = "Archivo", tone = "c4" }, { name = "Orbit", tone = "c2" } },
					buckets = loose {
						{ label = "Mon", values = { 62, 30, 6 } }, { label = "Tue", values = { 71, 41, 8 } },
						{ label = "Wed", values = { 55, 38, 9 } }, { label = "Thu", values = { 90, 52, 4 } },
						{ label = "Fri", values = { 84, 33, 12 } }, { label = "Sat", values = { 102, 60, 7 } },
						{ label = "Sun", values = { 77, 44, 5 }, dim = true },
					} } },
		},
	}
end

------------------------------------------------------------------------
-- C: VPN and privacy settings

local function vpn_settings()
	return settings_page {
		nav = { title = "Riptide", subtitle = "Settings", selected = "vpn", groups = loose {
			{ title = "General", items = loose {
				{ id = "general", label = "General", icon = "settings" },
				{ id = "downloads", label = "Downloads", icon = "download" },
				{ id = "categories", label = "Categories", icon = "folder" },
			} },
			{ title = "Network", items = loose {
				{ id = "vpn", label = "VPN & privacy", icon = "shield", dot = "success" },
				{ id = "connection", label = "Connection", icon = "network" },
				{ id = "speed", label = "Speed", icon = "timer" },
				{ id = "bittorrent", label = "BitTorrent", icon = "share" },
			} },
			{ title = "Automation", items = loose {
				{ id = "rss", label = "RSS", icon = "inbox" },
				{ id = "api", label = "Web API", icon = "globe" },
			} },
		} },
		title = "VPN & privacy",
		subtitle = "Torrent traffic only ever leaves through the interface below.",
		sections = loose {
			{ title = "Bind", rows = loose {
				{ title = "Route torrents through", description = "A VPN the system runs, or a WireGuard tunnel Riptide runs itself for torrents only.",
					control = segmented { selected = "system", small = true, options = loose {
						{ id = "system", label = "System VPN" }, { id = "wireguard", label = "Built-in WireGuard" },
						{ id = "socks", label = "SOCKS5" }, { id = "off", label = "Off" } } } },
				{ title = "Network interface", description = "A utun with an address in 10.2.0.0/16. Each socket is pinned to it (IP_BOUND_IF); DNS goes through it too.",
					control = dropdown { value = "utun4 · WireGuard (ProtonVPN)", icon = "shield", trigger_width = 270, options = loose { { id = "utun4", label = "utun4" } } } },
				{ title = "Kill switch", description = "When utun4 goes down or loses its address, every torrent stops. Riptide never falls back to Wi-Fi or Ethernet.",
					control = switch { on = true } },
				{ title = "Address", description = "IPv4 10.2.0.2 · IPv6 off (the VPN gives none)",
					control = pill { label = "Up · 3h 12m", tone = "success", icon = "circle-check" } },
			} },
			{ title = "Port forwarding", rows = loose {
				{ title = "Method", description = "NAT-PMP asks the VPN gateway (10.2.0.1) for a port and renews it every 45 s.",
					control = segmented { selected = "natpmp", options = loose {
						{ id = "natpmp", label = "NAT-PMP" }, { id = "manual", label = "Manual" }, { id = "off", label = "Off" } } } },
				{ title = "Listening port", description = "Set from the gateway's answer; trackers learn it on the next announce.",
					control = copy_field { text = "41722" } },
				{ title = "UPnP on the local router", description = "Off while bound to a VPN: it would open a port on your real address.",
					disabled = true, reason = "Locked by the kill switch", control = switch { on = false, disabled = true } },
			} },
			{ title = "Leak check", description = "Run on start and every 30 minutes, through utun4 only.", content = loose {
				checks { title = "Last run 4 min ago", checks = loose {
					{ name = "Peers see 185.159.157.12", state = "passed", detail = "the VPN's exit, via a tracker echo" },
					{ name = "Trackers see 185.159.157.12", state = "passed", detail = "HTTP and UDP announces" },
					{ name = "DNS resolved through utun4", state = "passed", detail = "10.2.0.1" },
					{ name = "No torrent packet on en0", state = "passed", detail = "since launch" },
				} },
			} },
		},
		buttons = loose { { label = "Run leak check", msg = "leak", variant = "outline" } },
	}
end

------------------------------------------------------------------------
-- D: adding a torrent

local function add_torrent()
	local files = tree {
		guides = true, selected = "iso",
		nodes = loose {
			{ id = "root", label = "Sprite Fright (2021) 2160p", expanded = true, trailing = { ui.text { "18.4 GiB", tone = "muted", size = "small" } },
				children = loose {
					{ id = "iso", label = "Sprite.Fright.2160p.mkv", icon = "file", trailing = { ui.badge "High", ui.text { "18.3 GiB", tone = "muted", size = "small" } } },
					{ id = "nfo", label = "README.txt", icon = "file-text", trailing = { ui.badge "Normal", ui.text { "4 KiB", tone = "muted", size = "small" } } },
					{ id = "sub", label = "Subtitles", expanded = false, trailing = { ui.badge "Skip", ui.text { "1.2 MiB", tone = "muted", size = "small" } } },
				} },
		},
	}
	return dialog {
		open = true, title = "Add torrent", subtitle = "Sprite Fright (2021) 2160p · 18.4 GiB · 4,712 pieces",
		icon = "plus", size = "large",
		buttons = loose {
			{ label = "Cancel", msg = "cancel", variant = "ghost" },
			{ label = "Add paused", msg = "paused", variant = "outline" },
			{ label = "Add", msg = "add", variant = "primary" },
		},
		note = "Matches 2 torrents you seed on Lumen: cross-seed?",
		ui.column { gap = "large",
			notice { tone = "info", title = "Private torrent · Archivo",
				text = "DHT, PeX and local discovery stay off for it. Announces go only to its tracker, through utun4." },
			form_grid { label_width = 110, rows = loose {
				{ label = "Category", control = dropdown { value = "Open movies", icon = "folder", trigger_width = 220, options = loose { { id = "movies", label = "Open movies" } } },
					hint = "Saves to /Volumes/Seed/movies" },
				{ label = "Tags", control = ui.row { gap = "small", pill { label = "keep" }, pill { label = "4k" }, ui.button { icon = "plus", small = true, variant = "ghost" } } },
				{ label = "Options", control = ui.column { gap = "small",
					checkbox { label = "Start now", checked = true },
					checkbox { label = "Download in order (stream while it comes)", checked = false },
					checkbox { label = "Skip hash check (I already have these files)", checked = false },
				} },
			} },
			files,
		},
	}
end

------------------------------------------------------------------------
-- E: the VPN dropped

local function vpn_down()
	return ui.column {
		grow = true, gap = "none",
		banner { text = "VPN down: utun4 has no address. 214 torrents stopped, nothing left through Wi-Fi.",
			icon = "shield", tone = "danger", solid = true,
			action = { label = "Open VPN settings", msg = "settings" } },
		toolbar(),
		ui.divider(),
		ui.column { grow = true, padding = "large", gap = "normal", justify = "center", align = "center",
			ui.icon { "shield", size = "large", tone = "danger" },
			ui.text { "Waiting for utun4", size = "large", weight = "bold" },
			ui.text { "Torrents resume on their own when it comes back with an address. The forwarded port is asked for again first.", tone = "muted" },
			ui.row { gap = "small",
				ui.button { "Resume without VPN…", variant = "ghost", small = true, msg = "unsafe" },
				ui.button { "Open VPN settings", variant = "outline", small = true, msg = "settings" } },
		},
		status_bar {
			separators = true,
			left = loose {
				{ icon = "shield", text = "Kill switch · utun4 down for 12s", tone = "danger" },
				{ icon = "plug", text = "Port —", tone = "muted", mono = true },
			},
			right = loose {
				{ icon = "arrow-down", text = "0 B/s", mono = true },
				{ icon = "arrow-up", text = "0 B/s", mono = true },
			},
		},
	}
end

return {
	ask = "Riptide: a BitTorrent client bound to a VPN, for private-tracker seeding",
	width = 1280,
	variants = {
		{ name = "Main window", note = "qBittorrent's layout, VPN state always in the status bar.", width = 1440, height = 800, body = main_window },
		{ name = "Trackers", note = "Ratio, announces and hit-and-run risk per private tracker.", width = 1100, height = 650, body = trackers_view },
		{ name = "VPN & privacy", note = "Bind by interface, kill switch, NAT-PMP port, leak check.", width = 1040, height = 1080, body = vpn_settings },
		{ name = "Add torrent", note = "Private flag, category path, cross-seed hint, file priorities.", width = 760, height = 720, body = add_torrent },
		{ name = "VPN down", note = "What the kill switch looks like when the tunnel drops.", width = 1040, height = 420, body = vpn_down },
	},
}
