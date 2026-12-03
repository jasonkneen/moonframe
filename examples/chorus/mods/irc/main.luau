-- IRC backend controls: the "Connect to IRC" dialog (drawn while the provider
-- reports `modal = "irc"`), and, mounted with `props = { part = "menu" }`,
-- the title bar popover shown while connected to an IRC network.

local dialog = use "dialog"
local switch = use "switch"

type Preset = { id: string, label: string, server: string, tls: boolean }

-- Public networks and the ports Chorus connects to by default. TLS only where
-- the certificate verifies; EFnet's TLS ports serve self-signed certificates.
local PRESETS: { Preset } = {
	{ id = "libera", label = "Libera.Chat", server = "irc.libera.chat:6697", tls = true },
	{ id = "ircnet", label = "IRCnet", server = "open.ircnet.net:6667", tls = false },
	{ id = "oftc", label = "OFTC", server = "irc.oftc.net:6697", tls = true },
	{ id = "efnet", label = "EFnet", server = "irc.efnet.org:6667", tls = false },
	{ id = "quakenet", label = "QuakeNet", server = "irc.quakenet.org:6667", tls = false },
	{ id = "undernet", label = "Undernet", server = "irc.undernet.org:6667", tls = false },
	{ id = "dalnet", label = "DALnet", server = "irc.dal.net:6667", tls = false },
	{ id = "rizon", label = "Rizon", server = "irc.rizon.net:6697", tls = true },
}

-- Form fields are nil until edited, so the saved network fills them in.
type State = {
	server: string?,
	tls: boolean?,
	nick: string?,
	channels: string?,
	use_account: boolean?,
	account: string?,
	password: string,
}

type Form = { server: string, tls: boolean, nick: string, channels: string, use_account: boolean, account: string }

local function send_provider(payload: any): { { to: string, msg: any } }
	return { { to = "provider:chorus", msg = payload } }
end

local function form(state: State, irc: any): Form
	local saved = irc or {}
	local default_server = ""
	if saved.server and saved.server ~= "" then
		default_server = `{saved.server}:{saved.port or 6697}`
	end
	local account = state.account or saved.account or ""
	return {
		server = state.server or default_server,
		tls = if state.tls ~= nil then state.tls else saved.tls ~= false,
		nick = state.nick or saved.nick or "",
		channels = state.channels or saved.channels or "",
		use_account = if state.use_account ~= nil then state.use_account else account ~= "",
		account = account,
	}
end

local function can_connect(f: Form, state: State): boolean
	local ok = string.match(f.server, "%S") ~= nil and string.match(f.nick, "^[^%s%d%-][^%s]*$") ~= nil
	if f.use_account then
		ok = ok and string.match(f.account, "%S") ~= nil and state.password ~= ""
	end
	return ok
end

-- Forget what was typed, so the next open starts from the provider's defaults
-- (the open network, or a blank form with your nick when adding another).
local function reset(state: State)
	state.server, state.tls, state.nick, state.channels = nil, nil, nil, nil
	state.use_account, state.account, state.password = nil, nil, ""
end

-- Fields left nil were never edited: the provider fills them from the saved network.
local function submit(state: State): (State, { { to: string, msg: any } }?)
	local payload = {
		cmd = "connect_irc",
		server = state.server,
		tls = state.tls,
		nick = state.nick,
		channels = state.channels,
		use_account = state.use_account,
		account = state.account,
		password = if state.use_account == false then "" else state.password,
	}
	reset(state)
	return state, send_provider(payload)
end

local FIELDS: { [string]: string } = {
	irc_account = "account",
	irc_channels = "channels",
	irc_nick = "nick",
	irc_password = "password",
	irc_server = "server",
}

local function field(label: string, input: Element): Element
	return ui.column { gap = "small", ui.text { label, class = "ch-field-label" }, input }
end

local function menu_action(icon: string, label: string, sub: string, msg: any): Element
	return ui.row {
		class = "ch-demo-action",
		align = "center",
		msg = msg,
		to = "provider:chorus",
		ui.icon { name = icon :: any, size = "small", tone = "accent" },
		ui.column {
			grow = true,
			gap = "none",
			ui.text { label, size = "small", weight = "medium" },
			ui.text { sub, size = "small", tone = "muted", truncate = true },
		},
	}
end

local function status_line(irc: any): string
	if irc.status == "online" then
		local how = if irc.tls then "TLS" else "plain text"
		local who = if irc.sasl then `{irc.nick} · signed in as {irc.account}` else irc.nick
		return `Online as {who} · {how}`
	elseif irc.status == "reconnecting" then
		return "Connection lost · reconnecting…"
	end
	return `Connecting to {irc.server}…`
end

local function menu(irc: any): Element
	return ui.column {
		width = 308,
		gap = "small",
		ui.row {
			align = "center",
			gap = "small",
			ui.icon { name = "hash", size = "small", tone = "accent" },
			ui.column {
				grow = true,
				gap = "none",
				ui.text { irc.network or "IRC", weight = "semibold", truncate = true },
				ui.text { status_line(irc), size = "small", tone = "muted", truncate = true },
			},
		},
		ui.divider(),
		ui.text { "IRC", class = "ch-demo-section" },
		menu_action("list", "Browse channels", "Fetches the network's channel list", { cmd = "refresh_irc" }),
		menu_action("plus", "Join a channel…", "Joins, or creates, a channel by name", { cmd = "open_modal", modal = "new-room" }),
		menu_action("plus", "Add another network…", "Stays connected to this one too", { cmd = "open_modal", modal = "irc", fresh = true }),
		menu_action("trash-2", "Forget this network", "Disconnects and drops its saved settings", { cmd = "forget_irc", network = irc.id }),
		ui.divider(),
		ui.row {
			align = "center",
			justify = "between",
			ui.button { "Switch to Demo", icon = "sparkles", msg = { cmd = "switch_backend", backend = "demo" }, to = "provider:chorus" },
			ui.button { "Disconnect", icon = "log-out", msg = { cmd = "disconnect_irc", network = irc.id }, to = "provider:chorus" },
		},
	}
end

local function preset_chips(current: string): Element
	local chips: { Element } = {}
	for _, p in PRESETS do
		table.insert(
			chips,
			ui.row {
				class = if current == p.server then "ch-irc-preset-active" else "ch-irc-preset",
				msg = { preset = p.id },
				ui.text { p.label, size = "small" },
			}
		)
	end
	local row: { [any]: any } = { wrap = true, gap = "small" }
	for i, chip in chips do
		row[i] = chip
	end
	return ui.row(row :: any)
end

return mod<<State>> {
	init = function(previous)
		local fresh: State = { password = "" }
		local state: State = previous or fresh
		state.password = state.password or ""
		return state
	end,

	update = function(state, msg)
		if msg == "close" then
			reset(state)
			return state, send_provider({ cmd = "close_modal" })
		elseif msg == "submit" then
			return submit(state)
		elseif type(msg) == "table" then
			if msg.preset then
				for _, p in PRESETS do
					if p.id == msg.preset then
						state.server = p.server
						state.tls = p.tls
					end
				end
			elseif msg.toggle_tls ~= nil then
				state.tls = msg.toggle_tls == true
			elseif msg.toggle_account ~= nil then
				state.use_account = msg.toggle_account == true
				if not state.use_account then
					state.password = ""
				end
			elseif type(msg.msg) == "string" then
				-- Inputs send `{ msg = change, value }`; Enter sends `submit:<change>`.
				local name = msg.msg
				local submitting = string.sub(name, 1, 7) == "submit:"
				if submitting then
					name = string.sub(name, 8)
				end
				local key = FIELDS[name]
				if key and type(msg.value) == "string" then
					(state :: any)[key] = msg.value
				end
				if submitting then
					return submit(state)
				end
			end
		end
	end,

	view = function(state, app, props)
		local chorus = app.chorus
		local irc = if chorus then chorus.irc else nil
		if props and props.part == "menu" then
			return menu(irc or {})
		end
		if not chorus or chorus.modal ~= "irc" then
			return ui.row { width = 0, height = 0 }
		end
		-- The dialog is about the attempt in hand: the open network, or a new,
		-- failed, or saved one (`irc_form`), never silently the one on screen.
		irc = chorus.irc_form or irc

		local f = form(state, irc)
		local function input(id: string, value: string, placeholder: string, change: string, extra: { [string]: any }?): Element
			local props_: { [string]: any } = { id = id, value = value, placeholder = placeholder, change = change, submit = `submit:{change}` }
			for k, v in extra or {} do
				props_[k] = v
			end
			return ui.input(props_ :: any)
		end

		return dialog {
			open = true,
			dismiss = "close",
			title = "Connect to IRC",
			subtitle = "Any IRC network: IRCnet, Libera.Chat, OFTC, EFnet, QuakeNet, Undernet, DALnet, Rizon…",
			icon = "hash",
			size = "medium",
			buttons = {
				{ label = "Cancel", msg = "close" },
				{ label = "Connect", msg = "submit", variant = "primary", disabled = not can_connect(f, state) },
			},
			ui.column {
				gap = "normal",
				if irc and irc.error and irc.error ~= ""
					then ui.row { class = "ch-cf-error", align = "center", ui.text { irc.error, size = "small" } }
					else nil,
				preset_chips(f.server),
				ui.row {
					gap = "normal",
					align = "end",
					ui.column {
						grow = true,
						field("Server", input("chorus-irc-server", f.server, "irc.libera.chat:6697", "irc_server", { focus = f.server == "" })),
					},
					ui.row {
						align = "center",
						gap = "small",
						ui.text { "TLS", size = "small", tone = "muted" },
						switch { on = f.tls, msg = { toggle_tls = not f.tls } },
					},
				},
				ui.row {
					gap = "normal",
					ui.column { grow = true, field("Nickname", input("chorus-irc-nick", f.nick, "e.g. fabien", "irc_nick", { focus = f.server ~= "" and f.nick == "" })) },
					ui.column { grow = true, field("Channels", input("chorus-irc-channels", f.channels, "#moonframe, #chorus", "irc_channels")) },
				},
				ui.row {
					align = "center",
					justify = "between",
					ui.column {
						gap = "none",
						ui.text { "Sign in to an account", size = "small", weight = "medium" },
						ui.text { "With SASL over TLS; the password is never sent otherwise", size = "small", tone = "muted" },
					},
					switch { on = f.use_account, msg = { toggle_account = not f.use_account } },
				},
				if f.use_account
					then ui.row {
						gap = "normal",
						ui.column { grow = true, field("Account", input("chorus-irc-account", f.account, "Registered nick or account", "irc_account")) },
						ui.column {
							grow = true,
							field("Password", input("chorus-irc-password", state.password, "Account password", "irc_password", { secret = true })),
						},
					}
					else nil,
				ui.text {
					"The password is never written to disk; the network, nickname, account name, and channels are saved locally (mode 0600).",
					size = "small",
					tone = "muted",
				},
			},
		}
	end,
}
