-- The status bar: the VPN guard first (a click opens its settings), then
-- whether qBittorrent answers, its connection, DHT nodes, the speeds, free
-- space and a switch for the alternative speed limits. It also shows what
-- the last actions came to, as toasts, and owns the VPN sheet.

local riptide_vpn = use "riptide-vpn"
local sheet = use "sheet"
local status_bar = use "status-bar"
local toasts = use "toasts"

type State = { open: boolean, menu: boolean, port: string?, proxy: string? }

local CONNECTION = {
	connected = { icon = "wifi", text = "Connected", tone = "success" },
	firewalled = { icon = "shield", text = "Firewalled", tone = "warning" },
	disconnected = { icon = "wifi-off", text = "No connection", tone = "danger" },
}

-- The guard in a few words, for the bar.
local function guard_item(vpn: any): any
	local item: any = { icon = "shield", msg = "vpn-open", tooltip = "VPN & privacy" }
	local state = vpn and vpn.state or "off"
	if state == "protected" then
		item.text = `VPN · {vpn.interface} · {vpn.address}`
		item.tone = "success"
	elseif state == "binding" then
		item.text = `Binding to {vpn.interface}…`
		item.tone = "accent"
	elseif state == "blocked" then
		item.text = `VPN down · {vpn.stopped} stopped`
		item.tone = "danger"
	elseif state == "exposed" then
		item.icon = "triangle-alert"
		item.text = "VPN down · kill switch off"
		item.tone = "danger"
	elseif state == "leak" then
		item.icon = "triangle-alert"
		item.text = "Leak · torrents stopped"
		item.tone = "danger"
	else
		item.text = "VPN guard off"
		item.tone = "warning"
	end
	return item
end

return mod<<State>> {
	region = "status",
	title = "Status bar",

	init = function(previous)
		return { open = false, menu = false, port = nil }
	end,

	update = function(state, msg)
		if msg == "vpn-open" then
			state.open = true
		elseif msg == "vpn-close" then
			state.open = false
			state.menu = false
		elseif msg == "vpn-menu" then
			state.menu = not state.menu
		elseif msg == "vpn-menu-close" then
			state.menu = false
		elseif msg == "vpn-proxy-save" then
			local proxy = state.proxy
			state.proxy = nil
			if proxy then
				return state, { { to = "provider:torrent", msg = { vpn = { proxy = proxy } } } }
			end
		elseif msg == "vpn-port-save" then
			local port = state.port
			state.port = nil
			if port then
				return state, { { to = "provider:torrent", msg = { vpn = { port = port } } } }
			end
		elseif type(msg) == "table" then
			if msg.msg == "vpn-port" then
				state.port = msg.value
			elseif msg.msg == "vpn-proxy" then
				state.proxy = msg.value
			elseif msg.vpn_interface ~= nil then
				state.menu = false
				return state, { { to = "provider:torrent", msg = { vpn = { interface = msg.vpn_interface } } } }
			end
		end
		return state
	end,

	view = function(state, app)
		local torrent = app.torrent
		if not torrent then
			return status_bar { left = { { text = "Starting…", tone = "muted" } } }
		end
		local engine = torrent.engine
		local status = torrent.status
		local vpn = torrent.vpn
		local vpn_sheet = vpn and sheet {
			open = state.open,
			dismiss = "vpn-close",
			title = "VPN & privacy",
			subtitle = "Torrent traffic only leaves through the VPN",
			icon = "shield",
			width = 520,
			riptide_vpn { vpn = vpn, port = state.port, proxy = state.proxy, menu = state.menu, to = "statusbar" },
		} or nil
		if not engine.connected then
			return ui.row {
				grow = true,
				gap = "none",
				ui.column {
					grow = true,
					gap = "none",
					status_bar {
						separators = true,
						left = {
							guard_item(vpn),
							{ icon = "server", text = `{engine.name} not reachable at {engine.url}`, tone = "danger" },
						},
					},
				},
				vpn_sheet,
			}
		end
		local notices = {}
		for _, notice in torrent.notices or {} do
			table.insert(notices, {
				id = notice.id,
				level = notice.level,
				title = notice.title,
				body = notice.body ~= "" and notice.body or nil,
				source = "Riptide",
			})
		end
		local connection = CONNECTION[status.connection] or { icon = "wifi", text = status.connection, tone = "muted" }
		local left: { any } = { guard_item(vpn) }
		if vpn and vpn.state == "protected" and vpn.port then
			table.insert(left, { icon = "plug", text = `Port {vpn.port}`, tone = "success", mono = true, msg = "vpn-open" })
		end
		table.insert(left, connection)
		table.insert(left, { icon = "network", text = `DHT {status.dht} nodes`, tone = "muted" })
		table.insert(left, { icon = "server", text = `{engine.name} {engine.version}`, tone = "muted", tooltip = engine.url })
		local bar = status_bar {
			separators = true,
			left = left,
			right = {
				{ icon = "arrow-down", text = status.down, mono = true },
				{ icon = "arrow-up", text = status.up, mono = true },
				{ icon = "repeat", text = `Ratio {status.ratio}`, tone = "muted" },
				{ icon = "hard-drive", text = `{status.free} free` },
				{
					icon = "timer",
					text = status.alt_speeds and "Alt speeds on" or "Alt speeds",
					tone = status.alt_speeds and "warning" or "muted",
					tooltip = "Switch qBittorrent's alternative speed limits",
					msg = { alt_speeds = true },
					to = "provider:torrent",
				},
			},
		}
		return ui.row {
			grow = true,
			gap = "none",
			ui.column { grow = true, gap = "none", bar },
			#notices > 0 and toasts { items = notices, to = "provider:torrent" } or nil,
			vpn_sheet,
		}
	end,
}
