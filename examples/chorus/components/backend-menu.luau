-- The plugged-in backends' part of Chorus's backend menu (BACKENDS.md): the
-- whole menu while one is active (`mode = "status"`), or the rows that
-- connect each one from Demo Mode (`mode = "connect"`). Rows talk to the
-- `backends` mod, or send the shell's own messages (`switch_backend`,
-- `demo_cmd`, `open_new_room`).

type Props = { mode: string, chorus: any? }

local function action(icon: string, label: string, sub: string, msg: any, to: string?): Element
	return ui.row {
		class = "ch-demo-action",
		align = "center",
		msg = msg,
		to = to,
		ui.icon { name = icon :: any, size = "small", tone = "accent" },
		ui.column {
			grow = true,
			gap = "none",
			ui.text { label, size = "small", weight = "medium", truncate = true },
			ui.text { sub, size = "small", tone = "muted", truncate = true },
		},
	}
end

local function status_menu(b: any, caps: any): Element
	local rows: { any } = {}
	local function add(el: Element?)
		if el then
			table.insert(rows, el)
		end
	end
	add(ui.row {
		align = "center",
		gap = "small",
		ui.icon { name = (b.icon or "server") :: any, size = "small", tone = "accent" },
		ui.column {
			grow = true,
			gap = "none",
			ui.text { if b.account ~= "" then b.account else b.title, weight = "semibold", truncate = true },
			ui.text {
				if b.live then `Live with {b.server_name}` else "Connecting…",
				size = "small",
				tone = "muted",
				truncate = true,
			},
		},
	})
	if b.detail and b.detail ~= "" then
		add(ui.text { b.detail, size = "small", tone = "muted" })
	end
	add(ui.divider())
	add(ui.text { string.upper(b.title), class = "ch-demo-section" })
	add(action("refresh-cw", "Reload current room", "Fetches its history and members again", { demo_cmd = "refresh_backend" }))
	if caps.create_channel then
		add(action("plus", `Create {b.title} room`, "A new channel on this server", { open_new_room = true }))
	end
	for _, a in b.actions or {} do
		add(action(a.icon or "sparkles", a.label or a.id, a.detail or "", { open = b.id, action = a.id }, "backends"))
	end
	add(ui.divider())
	add(ui.row {
		align = "center",
		justify = "between",
		ui.button { "Switch to Demo", icon = "sparkles", msg = { switch_backend = "demo" } },
		ui.button { "Sign Out", icon = "log-out", msg = { sign_out = b.id }, to = "backends" },
	})
	return ui.column { width = 308, gap = "small", table.unpack(rows) }
end

local function connect_rows(chorus: any?): Element
	local rows: { any } = {}
	for _, b in (chorus and chorus.backends) or {} do
		table.insert(rows, action(b.icon or "plug", `Connect to {b.title}…`, b.description or "", { open = b.id }, "backends"))
		if b.has_saved_session and not b.connected then
			table.insert(
				rows,
				action("wifi", `Reconnect to {b.title}`, `Resume the saved {b.title} session`, { switch_backend = b.id })
			)
		end
	end
	return ui.column { gap = "small", table.unpack(rows) }
end

return component {
	title = "Backend Menu",
	category = "Chorus",
	icon = "plug",
	description = "Chorus's plugged-in chat backends in the backend menu.",
	when = "Inside Chorus's backend popover: the full menu while a plugged-in backend is active, or the rows that connect each one.",
	props = {
		mode = "`status` for the active backend's menu, `connect` for the rows in Demo Mode's menu",
		chorus = "`app.chorus`",
	},
	example = {
		mode = "connect",
		chorus = {
			backends = {
				{ id = "matrix", title = "Matrix", icon = "messages-square", description = "Any homeserver", has_saved_session = true },
				{ id = "zulip", title = "Zulip", icon = "messages-square", description = "Streams and topics" },
			},
		},
	},
	build = function(props: Props)
		local chorus = props.chorus
		if props.mode == "status" and chorus then
			for _, b in chorus.backends or {} do
				if b.id == chorus.backend then
					return status_menu(b, chorus.capabilities or {})
				end
			end
		end
		return connect_rows(chorus)
	end,
}
