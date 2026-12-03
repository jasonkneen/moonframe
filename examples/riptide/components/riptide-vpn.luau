-- Riptide's VPN & privacy settings, for the sheet the status bar opens:
-- where the guard stands, the interface qBittorrent is bound to, the kill
-- switch, the forwarded port, and the leak check. Built from `app.torrent.vpn`
-- (crates/moonframe-torrent/src/vpn.rs). Its switches send straight to the
-- torrent provider; the interface menu and the port field go through the
-- mod drawing it (`to`), which keeps what is being typed.

local checks = use "checks"
local dropdown = use "dropdown"
local pill = use "pill"
local section = use "section"
local segmented = use "segmented"
local settings_row = use "settings-row"
local switch = use "switch"

type Props = {
	vpn: any,
	-- The port and the proxy being typed, kept by the drawing mod.
	port: string?,
	proxy: string?,
	-- The interface menu is open.
	menu: boolean?,
	to: string?,
}

local PROVIDER = "provider:torrent"

-- How each state reads, in the sheet and the status bar.
local STATES = {
	off = { icon = "shield", tone = "warning", title = "The guard is off", text = "qBittorrent uses whatever connection this computer has." },
	protected = { icon = "shield", tone = "success", title = "Protected", text = "Every torrent goes through the VPN." },
	binding = { icon = "loader-circle", tone = "accent", title = "Binding qBittorrent", text = "Telling qBittorrent to use the VPN only." },
	blocked = { icon = "shield", tone = "danger", title = "VPN down: torrents stopped", text = "They start again on their own when it is back." },
	exposed = { icon = "triangle-alert", tone = "danger", title = "VPN down, kill switch off", text = "qBittorrent stays bound to the VPN's interface, but torrents keep trying." },
	leak = { icon = "triangle-alert", tone = "danger", title = "Leak: torrents stopped", text = "Trackers saw this computer's own address." },
}

local function leak_checks(vpn: any): { any }
	local leak = vpn.leak or {}
	local verdict = leak.verdict
	local list: { any } = {}
	if not verdict then
		table.insert(list, { name = "Not checked yet", state = "pending", detail = "Runs once the VPN is up" })
		return list
	end
	local trackers = leak.trackers_see ~= "" and leak.trackers_see or "no tracker has answered yet"
	local own = leak.own ~= "" and leak.own or (leak.error or "unknown")
	table.insert(list, {
		name = `Trackers see {trackers}`,
		state = verdict == "leak" and "failed" or (verdict == "unknown" and "pending" or "passed"),
		detail = "what qBittorrent's announces come from",
	})
	table.insert(list, {
		name = `This computer shows {own}`,
		state = leak.own ~= "" and "passed" or "skipped",
		detail = leak.default and `its default route leaves by {leak.default}` or "its default route",
	})
	local word: { [string]: { string } } = {
		safe = { "Different addresses: no leak", "passed" },
		["full-tunnel"] = { "The VPN carries everything here", "passed" },
		leak = { "The same address: the VPN is bypassed", "failed" },
		unknown = { "Not known yet", "pending" },
	}
	local said = word[verdict :: string] or word.unknown
	table.insert(list, { name = said[1], state = said[2], detail = leak.checked })
	return list
end

return component {
	title = "Riptide VPN",
	category = "Riptide",
	icon = "shield",
	description = "Riptide's VPN guard: interface, kill switch, forwarded port and leak check.",
	styles = {
		[".riptide-vpn"] = { gap = 18 },
		[".riptide-vpn-state"] = { padding = { 14, 16 }, radius = 12, gap = 12, border = "all", border_color = "border" },
	},
	example = {
		vpn = {
			enabled = true,
			state = "protected",
			since = "3h 12m",
			interface = "utun4",
			automatic = true,
			address = "10.2.0.2",
			kill_switch = true,
			port_method = "static",
			port = 41722,
			static_port = 41722,
			port_note = "Port 41722, reserved at the VPN",
			stopped = 0,
			same_machine = true,
			interfaces = {
				{ id = "en0", name = "en0", address = "192.168.1.4", vpn = false },
				{ id = "utun4", name = "utun4", address = "10.2.0.2", vpn = true },
			},
			leak = { verdict = "safe", trackers_see = "198.51.100.24", own = "82.66.4.9", default = "en0", checked = "4m ago" },
		},
	},

	build = function(props: Props)
		local vpn = props.vpn or {}
		local to = props.to
		local look = STATES[vpn.state or "off"] or STATES.off
		local where = vpn.interface ~= "" and vpn.interface or "no VPN interface found"
		if vpn.address and vpn.address ~= "" then
			where = `{where} · {vpn.address}`
		end

		local options: { any } = { { id = "", label = "Automatic", detail = "the first VPN" } }
		for _, interface in vpn.interfaces or {} do
			table.insert(options, {
				id = interface.id,
				label = interface.name,
				detail = interface.address ~= "" and interface.address or nil,
				icon = interface.vpn and "shield" or nil,
			})
		end
		local chosen = vpn.automatic and "Automatic" or vpn.interface

		return ui.column {
			class = "riptide-vpn",
			ui.row {
				class = "riptide-vpn-state",
				align = "center",
				ui.icon { look.icon, tone = look.tone, size = "large" },
				ui.column {
					grow = true,
					gap = "none",
					ui.text { look.title, weight = "semibold" },
					ui.text { `{look.text} {vpn.enabled and where or ""}`, tone = "muted", size = "small" },
				},
				vpn.enabled and pill { label = `for {vpn.since}`, tone = "neutral" } or nil,
			},
			section {
				title = "Bind",
				settings_row {
					title = "VPN guard",
					description = "Bind qBittorrent to the VPN, keep UPnP and local discovery off, and watch the interface.",
					switch { on = vpn.enabled, msg = { vpn = { enabled = not vpn.enabled } }, to = PROVIDER },
				},
				settings_row {
					title = "Route",
					description = "A VPN's interface, or a SOCKS5 proxy: a WireGuard tunnel in user space (wireproxy with your VPN's WireGuard file: no system VPN, no root, torrents only), or a VPN's own proxy.",
					disabled = not vpn.enabled,
					segmented {
						small = true,
						selected = vpn.route or "interface",
						options = {
							{ id = "interface", label = "VPN interface", msg = { vpn = { route = "interface" } } },
							{ id = "socks", label = "SOCKS5 proxy", msg = { vpn = { route = "socks" } } },
						},
						to = PROVIDER,
					},
				},
				vpn.route == "socks" and settings_row {
					title = "Proxy",
					description = "host:port. Peers, trackers and DHT all go through it, and stop when it stops answering.",
					disabled = not vpn.enabled,
					ui.row {
						gap = "small",
						align = "center",
						ui.input {
							id = "riptide-vpn-proxy",
							value = props.proxy or vpn.proxy or "",
							placeholder = "127.0.0.1:25344",
							width = 180,
							mono = true,
							change = "vpn-proxy",
							submit = "vpn-proxy-save",
							to = to,
						},
						ui.button { "Save", small = true, variant = "outline", msg = "vpn-proxy-save", to = to },
					},
				} or nil,
				vpn.route ~= "socks" and settings_row {
					title = "Network interface",
					description = "Automatic takes the first utun, wg or tun with a routable IPv4 address, as qBittorrent lists them.",
					disabled = not vpn.enabled,
					dropdown {
						icon = "shield",
						options = options,
						selected = vpn.automatic and "" or vpn.interface,
						value = chosen ~= "" and chosen or "Automatic",
						open = props.menu,
						toggle = "vpn-menu",
						dismiss = "vpn-menu-close",
						event = "vpn_interface",
						trigger_width = 220,
						-- A disabled dropdown sends nothing: no `to` without a message.
						to = if vpn.enabled then to else nil,
						disabled = not vpn.enabled,
					},
				} or nil,
				settings_row {
					title = "Kill switch",
					description = "While the VPN is down or leaking, stop every torrent, and start the same ones when it is back.",
					disabled = not vpn.enabled,
					switch { on = vpn.kill_switch, msg = { vpn = { kill_switch = not vpn.kill_switch } }, to = PROVIDER },
				},
				settings_row {
					title = "UPnP and local discovery",
					description = "Off while the guard is on: UPnP would open a port on your home router, at your own address.",
					disabled = true,
					reason = "Kept off by the guard",
					switch { on = false, disabled = true },
				},
			},
			section {
				title = "Port forwarding",
				settings_row {
					title = "Method",
					description = vpn.port_note or "",
					segmented {
						small = true,
						selected = vpn.port_method,
						options = {
							{ id = "static", label = "Static", msg = { vpn = { port_method = "static" } } },
							{ id = "natpmp", label = "NAT-PMP", msg = { vpn = { port_method = "natpmp" } } },
							{ id = "none", label = "None", msg = { vpn = { port_method = "none" } } },
						},
						to = PROVIDER,
					},
				},
				vpn.port_method == "static" and settings_row {
					title = "Forwarded port",
					description = "The port your VPN reserved for you (AirVPN: Client Area > Ports). qBittorrent listens on it.",
					ui.row {
						gap = "small",
						align = "center",
						ui.input {
							id = "riptide-vpn-port",
							value = props.port or tostring(vpn.static_port or ""),
							placeholder = "41722",
							width = 90,
							mono = true,
							change = "vpn-port",
							submit = "vpn-port-save",
							to = to,
						},
						ui.button { "Save", small = true, variant = "outline", msg = "vpn-port-save", to = to },
					},
				} or nil,
			},
			section {
				title = "Leak check",
				checks { title = "Where your traffic shows", checks = leak_checks(vpn) },
				ui.row {
					gap = "small",
					align = "center",
					ui.button { "Run leak check", icon = "refresh-cw", small = true, variant = "outline", msg = { leak_check = true }, to = PROVIDER },
					not vpn.same_machine and ui.text { "qBittorrent runs on another machine: only what trackers see is known.", tone = "muted", size = "small" } or nil,
				},
			},
		}
	end,
}
