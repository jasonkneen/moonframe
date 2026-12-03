-- Chat backends plugged into Chorus (BACKENDS.md): every `chorus-<id>`
-- provider. This mod is the only one they listen to. It relays their events
-- to `provider:chorus`, sends them the commands Chorus queues in its
-- `outbox`, and draws their dialogs from what their `hello` says: a chooser,
-- each one's sign-in form, and each of its actions. Sign-ins go straight to
-- the backend, so passwords never pass through Chorus's published state.
-- The shell mounts it; it draws nothing while no dialog is open.
--
-- Any mod can send this one a message, so the dialog trusts none it did not
-- draw itself: what is typed and the sign-in carry a token made when the
-- dialog opens, which no other mod can know, and which fields go where comes
-- only from `provider/chorus` (published by the provider, never by a mod).

local dialog = use "dialog"

type State = {
	-- Chorus's outbox epoch and the last command sent from it.
	epoch: string,
	sent: number,
	-- Backends heard from, and those asked to say hello in this epoch.
	seen: { [string]: boolean },
	asked: { [string]: string },
	-- The dialog: "choose", a backend's sign-in, or one of its actions.
	open: string?,
	action: string?,
	values: { [string]: string },
	-- The open dialog's token, and each backend's fields and actions as
	-- `provider/chorus` last said.
	token: string,
	specs: { [string]: any },
	-- The dialog asks to confirm signing out (and forgetting the session).
	confirm: boolean?,
	-- Which secret fields hold something; their text is in `secrets`.
	typed: { [string]: boolean },
}

-- What is typed into secret fields (passwords, API and recovery keys). It
-- lives in this module's memory, never in its state, which Moonframe saves
-- to disk on every change: a password typed and never sent is not written
-- anywhere, and is gone when the dialog closes or the app quits.
local secrets: { [string]: string } = {}

local PREFIX = "provider/chorus-"

local function chorus_send(msg: any): { to: string, msg: any }
	return { to = "provider:chorus", msg = msg }
end

local function backend_send(id: string, msg: any): { to: string, msg: any }
	return { to = "provider:chorus-" .. id, msg = msg }
end

local function find(chorus: any, id: string?): any
	for _, b in (chorus and chorus.backends) or {} do
		if b.id == id then
			return b
		end
	end
	return nil
end

local function form_fields(backend: any, action: string?): { any }
	if action then
		for _, a in backend.actions or {} do
			if a.id == action then
				return a.fields or {}
			end
		end
		return {}
	end
	return backend.fields or {}
end

-- What a field holds: what was typed, else its default.
local function value_of(f: any, values: { [string]: string }): string
	if f.secret then
		return secrets[f.id] or ""
	end
	local typed = values[f.id]
	if typed ~= nil then
		return typed
	end
	return if type(f.default) == "string" then f.default else ""
end

local function filled(fields: { any }, state: State): boolean
	for _, f in fields do
		local has = if f.secret then state.typed[f.id] == true else string.match(value_of(f, state.values), "%S") ~= nil
		if not f.optional and not has then
			return false
		end
	end
	return true
end

-- Commands Chorus queued since the last relay, and the acknowledgement.
local function relay_outbox(state: State, outbox: any, backends: { any }): { any }
	local sends = {}
	if type(outbox) ~= "table" or type(outbox.items) ~= "table" then
		return sends
	end
	if outbox.epoch ~= state.epoch then
		state.epoch = outbox.epoch
		state.sent = 0
		state.asked = {}
	end
	local last = state.sent
	for _, item in outbox.items do
		if item.seq > state.sent then
			table.insert(sends, backend_send(item.backend, item.msg))
			last = math.max(last, item.seq)
		end
	end
	if last > state.sent then
		state.sent = last
		table.insert(sends, chorus_send({ cmd = "outbox_ack", epoch = outbox.epoch, seq = last }))
	end
	-- A backend whose hello Chorus missed (it started first) says it again.
	local known: { [string]: boolean } = {}
	for _, b in backends do
		known[b.id] = true
	end
	for id in state.seen do
		if not known[id] and state.asked[id] ~= state.epoch then
			state.asked[id] = state.epoch
			table.insert(sends, backend_send(id, { op = "hello" }))
		end
	end
	return sends
end

local function close(state: State)
	state.open = nil
	state.action = nil
	state.values = {}
	state.token = ""
	state.confirm = nil
	state.typed = {}
	secrets = {}
end

-- A token for the dialog now opening; Luau seeds each state's generator
-- apart, so another mod can't guess it.
local function new_token(): string
	return string.format("%08x%08x%08x", math.random(0, 0x7fffffff), math.random(0, 0x7fffffff), math.random(0, 0x7fffffff))
end

local function from_dialog(state: State, msg: any): boolean
	return state.token ~= "" and msg.token == state.token
end

-- A sign-in or an action from the open dialog. Its fields come from the
-- backend's spec, never from the message.
local function submit(state: State, msg: any): (State, { any }?)
	local id = state.open
	if not id or not from_dialog(state, msg) then
		return state, nil
	end
	local spec = state.specs[id]
	if not spec then
		return state, nil
	end
	local fields = form_fields(spec, state.action)
	if not filled(fields, state) then
		return state, nil
	end
	local values: { [string]: string } = {}
	for _, f in fields do
		values[f.id] = value_of(f, state.values)
	end
	if state.action then
		local action = state.action
		close(state)
		return state, { backend_send(id, { op = "action", action = action, fields = values }) }
	end
	-- Secrets leave with the sign-in. A new token gives the dialog new
	-- fields, so a failed sign-in shows the secret ones empty, as they are.
	secrets = {}
	state.typed = {}
	state.token = new_token()
	return state,
		{
			chorus_send({ cmd = "backend_signing_in", backend = id }),
			backend_send(id, { op = "login", fields = values }),
		}
end

local function field_input(f: any, index: number, value: string, first: boolean, form: any, token: string): Element
	return ui.column {
		gap = "small",
		ui.text { f.label or f.id, class = "ch-field-label" },
		ui.input {
			-- A dialog's own fields: the host never brings back what was typed
			-- into an earlier one.
			id = `backend-field-{index}-{string.sub(token, 1, 12)}`,
			value = if f.secret then "" else value,
			placeholder = f.placeholder or "",
			change = { field = f.id, token = token, secret = f.secret == true },
			submit = form,
			secret = f.secret == true,
			focus = first,
		},
	}
end

local function status_line(backend: any): Element?
	local s = backend.state
	if s == "building" or s == "connecting" or s == "syncing" then
		local text = if s == "building"
			then `Building the {backend.title} backend (first time only, a few minutes)…`
			elseif s == "syncing" then "Signed in · loading your rooms…"
			else "Signing in…"
		return ui.row {
			class = "bk-note",
			align = "center",
			gap = "small",
			ui.icon { name = "loader", spin = true, size = "small" },
			ui.text { text, size = "small" },
		}
	elseif backend.error and backend.error ~= "" then
		return ui.row { class = "ch-cf-error", align = "center", gap = "small", ui.text { backend.error, size = "small" } }
	end
	return nil
end

local function chooser(chorus: any): Element
	local rows: { any } = {}
	for _, b in (chorus and chorus.backends) or {} do
		table.insert(
			rows,
			ui.row {
				class = "ch-demo-action",
				align = "center",
				msg = { open = b.id },
				ui.icon { name = (b.icon or "plug") :: any, tone = "accent" },
				ui.column {
					grow = true,
					gap = "none",
					ui.text { b.title, weight = "medium" },
					ui.text { tostring(b.description or ""), size = "small", tone = "muted", truncate = true },
				},
			}
		)
	end
	table.insert(
		rows,
		ui.row {
			class = "ch-demo-action",
			align = "center",
			msg = { campfire = true },
			ui.icon { name = "plug", tone = "accent" },
			ui.column {
				grow = true,
				gap = "none",
				ui.text { "ONCE Campfire", weight = "medium" },
				ui.text { "Any self-hosted basecamp/once-campfire server", size = "small", tone = "muted" },
			},
		}
	)
	return dialog {
		open = true,
		dismiss = "close",
		title = "Connect a Chat Server",
		subtitle = "Backends are providers named chorus-<id>: add your own (BACKENDS.md)",
		icon = "plug",
		size = "medium",
		buttons = { { label = "Cancel", msg = "close" } },
		ui.column { gap = "small", table.unpack(rows) },
	}
end

return mod<<State>> {
	subscribe = { "provider/chorus", "provider/chorus-*" },

	styles = {
		[".bk-note"] = { background = "accent/8", border = "all", border_color = "accent/30", radius = 8, padding = { 8, 10 } },
	},

	init = function(previous)
		local state: State = if type(previous) == "table" then previous :: any else {} :: any
		state.epoch = if type(state.epoch) == "string" then state.epoch else ""
		state.sent = if type(state.sent) == "number" then state.sent else 0
		state.seen = {}
		state.asked = {}
		state.specs = {}
		-- Dialogs and what was typed in them do not come back.
		close(state)
		return state
	end,

	update = function(state, msg, _props)
		if type(msg) ~= "table" then
			if msg == "close" then
				close(state)
			end
			return state
		end
		if msg.topic == "provider/chorus" then
			local value = msg.value
			local specs = {}
			for _, b in (value and value.backends) or {} do
				specs[b.id] = { fields = b.fields, actions = b.actions }
			end
			state.specs = specs
			return state, relay_outbox(state, value and value.outbox, (value and value.backends) or {})
		elseif type(msg.topic) == "string" and string.sub(msg.topic, 1, #PREFIX) == PREFIX then
			local id = string.sub(msg.topic, #PREFIX + 1)
			state.seen[id] = true
			return state, { chorus_send({ cmd = "backend_event", backend = id, event = msg.value }) }
		elseif msg.choose then
			close(state)
			state.open = "choose"
			return state, { { to = "shell", msg = "dismiss-demo-menu" } }
		elseif msg.open then
			close(state)
			state.open = tostring(msg.open)
			state.action = if msg.action then tostring(msg.action) else nil
			state.token = new_token()
			return state, { { to = "shell", msg = "dismiss-demo-menu" } }
		elseif msg.campfire then
			close(state)
			return state, { { to = "shell", msg = { open_campfire = true } } }
		elseif msg.submit then
			return submit(state, msg)
		elseif msg.sign_out then
			-- Any mod may ask; only the user's click on the dialog it opens
			-- signs out, as that forgets the session (and Matrix's keys).
			close(state)
			state.open = tostring(msg.sign_out)
			state.confirm = true
			state.token = new_token()
			return state, { { to = "shell", msg = "dismiss-demo-menu" } }
		elseif msg.confirm_sign_out and state.confirm and from_dialog(state, msg) then
			local id = state.open
			close(state)
			if id then
				return state, { chorus_send({ cmd = "backend_disconnect", backend = id, forget = true }) }
			end
		elseif msg.field and from_dialog(state, msg) then
			local field = tostring(msg.field)
			local value = tostring(msg.value or "")
			if msg.secret then
				secrets[field] = value
				state.typed[field] = string.match(value, "%S") ~= nil
			else
				state.values[field] = value
			end
		end
		return state
	end,

	view = function(state, app)
		local chorus = app.chorus
		if not state.open or not chorus then
			return ui.row { width = 0, height = 0 }
		end
		if state.open == "choose" then
			return chooser(chorus)
		end
		local backend = find(chorus, state.open)
		if not backend then
			return ui.row { width = 0, height = 0 }
		end
		if state.confirm then
			return dialog {
				open = true,
				dismiss = "close",
				title = `Sign out of {backend.title}?`,
				subtitle = backend.account,
				icon = "log-out",
				size = "small",
				buttons = {
					{ label = "Cancel", msg = "close" },
					{ label = "Sign Out", msg = { confirm_sign_out = true, token = state.token }, variant = "danger" },
				},
				ui.text {
					"Chorus forgets this account's saved session on this machine; signing in again needs the password. End-to-end encrypted history may need your recovery key afterwards.",
					size = "small",
					tone = "muted",
				},
			}
		end
		-- A sign-in that went through closes its dialog.
		if not state.action and chorus.backend == backend.id and backend.live then
			return ui.row { width = 0, height = 0 }
		end
		local action: any = nil
		for _, a in backend.actions or {} do
			if a.id == state.action then
				action = a
			end
		end
		local fields = form_fields(backend, state.action)
		local busy = not action and (backend.state == "building" or backend.state == "connecting" or backend.state == "syncing")
		local form = { submit = true, token = state.token }
		local body: { any } = {}
		local note = if action then nil else status_line(backend)
		if note then
			table.insert(body, note)
		end
		for index, f in fields do
			table.insert(body, field_input(f, index, value_of(f, state.values), index == 1, form, state.token))
		end
		if not action and backend.note and backend.note ~= "" then
			table.insert(body, ui.text { backend.note, size = "small", tone = "muted" })
		end
		return dialog {
			open = true,
			dismiss = "close",
			title = if action then action.label else `Connect to {backend.title}`,
			subtitle = if action then backend.account else backend.description,
			icon = ((if action then action.icon else backend.icon) or "plug") :: any,
			size = "medium",
			buttons = {
				{ label = "Cancel", msg = "close" },
				{
					label = if action then "Apply" elseif busy then "Connecting…" else "Sign In",
					msg = form,
					variant = "primary",
					disabled = busy or not filled(fields, state),
				},
			},
			ui.column { gap = "normal", table.unpack(body) },
		}
	end,
}
