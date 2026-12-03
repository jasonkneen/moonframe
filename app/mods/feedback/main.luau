-- Make it yours: accent sparkles in the title bar open a window
-- (mods/feedback-window) where the user writes what should change in the
-- app. It is a window, not a dialog over the app, so the app stays usable
-- while an agent works. This mod keeps what the window shows and talks to
-- the providers; it shares that on the topic `feedback/dialog`, and the
-- window sends its clicks and edits back here. The `acp` provider hands it
-- to a coding agent (Claude by default, over the Agent Client Protocol)
-- working on the app's own files, so the window reloads with the change.
-- The provider tells the agent about whichever app runs this (its folders,
-- its check), and undoes a change that breaks it. The window follows each
-- run under "Feedback & fixes", where the agent asks before what
-- providers/acp's `allow` does not cover: by default, anything but
-- reading and editing the app's own folder and running its check. The icon
-- spins while an agent works, and shows a dot when one finished since the
-- window was last opened or closed. Inspect in the window picks an element
-- in the app to attach, or to copy for an agent of the user's own; the
-- app's quick inspect shortcut does the same with the window closed, and
-- using the pick opens it. The mic beside it dictates the request instead
-- (see providers/speech). The shell mounts it in its title bar.

-- The mod drawing the window, and the topic it reads.
local WINDOW = "feedback-window"
-- Its size once it lists sessions under the request, which the size its
-- `window` key opens at, sized for the request alone, leaves no room for.
local LISTING = { width = 760, height = 460 }
local TOPIC = "topic:feedback/dialog"

-- The window going away takes the mic button with it, so the take is
-- cancelled or the microphone would stay on until the limit. The window's
-- mod started it, so it is the one to cancel it.
local STOP_LISTENING = { to = WINDOW, msg = "stop-listening" }

type State = {
	-- Whether the window is open, as far as this mod knows: it hears Cancel,
	-- not the window's own close button.
	open: boolean,
	text: string,
	agent: string?,
	picking: boolean,
	-- The element picked with Inspect to go with the request:
	-- { element, mod, at, report } from `app/inspect`. Dropped when the
	-- window closes and not kept across launches.
	attached: any?,
	-- The attached element's Copy button was pressed.
	copied: boolean,
	-- Picking for the window, until the pick comes back.
	inspecting: boolean,
	-- The mic button is listening or transcribing.
	listening: boolean?,
	expanded: string?,
	error: string?,
	-- The newest time one of our runs finished, and the newest the user has
	-- seen in the window.
	latest: number,
	seen: number,
	-- The main tab's title, from `tabs/main`: what they are looking at.
	tab: string?,
	-- The reply being written under the open conversation, and per-request
	-- correlation state for overlapping `provider:acp` start requests.
	reply: string,
	next_req: number,
	pending: { [string]: { following: string?, quiet: boolean? } },
	-- From `app.acp`: our runs (newest first), and this window's process,
	-- to screenshot.
	runs: { any },
	pid: number?,
}

-- How the agent looks at the user's window (the process `pid`), when the
-- change calls for it: a color or a word that passes the check does not.
local function look(pid: number?): string
	local window = if pid then `the user's window (process {pid})` else "the user's window"
	return `Look at {window} only for a change of layout or size, or when you cannot tell from the code that it shows: on macOS, \`screencapture -x -o -l<window number> <file>\`, with the number from CGWindowListCopyWindowInfo for that process; on Linux under X11, \`import -window <id> <file>\`, with the id from \`xdotool search --all --onlyvisible --pid <process>\`; on Windows, PrintWindow with PW_RENDERFULLCONTENT on that process's window, from PowerShell. A change of color, text or style that passes the check needs no screenshot.`
end

-- How the agent should work on the app. The provider adds what it needs
-- to know about this app (`app = true`): its folders, where to write, the
-- command that checks it, a short guide and an index of its files, from
-- the app that runs it, so nothing here names this repository's tools.
local function instructions(pid: number?, follow: boolean): string
	return [[
The user of this Moonframe app wrote this in the app's "Make it yours" window. Change the app so it does what they ask.

How to work:
- Follow "This app" below: change files only where it says, and run its check command after your edits until it reports no problems. Go straight to the file: the context's Inspect pick and the file index say where things are.
- Keep the change to what they ask for, as small as it can be. When it is unclear which part they mean and nothing was picked with Inspect, change the likeliest one and say which: do not hunt for it.
- ]] .. look(pid) .. [[

- Do not commit, push, build, or stop the user's running app: it reloads by itself.
- End with two or three plain sentences for the user: what you changed and where; or why you did not.]]
		.. if follow
			then [[


This continues a conversation: `conversation` in the context has the user's earlier requests and the answers given, oldest first, and their new words say what is still wrong. Do not trust the earlier answers: read the files as they are now before changing anything.]]
			else ""
end

-- How the agent builds variants instead of changing the app: versions of
-- the picked element (or what the user names), each the real app with only
-- its changed files laid over it, drawn and shown side by side by
-- `moonframe variants` in a Variants tab of the user's window.
local function variant_instructions(): string
	return [[
The user of this Moonframe app pressed "Build variants" in the app's "Make it yours" window. They want to see several versions of part of the app side by side before choosing one. Build them as whole-app variants and show them all at once. Do not change the app itself.

What to vary: the element picked with Inspect (`inspect_element_selection` in the context), or, when nothing was picked, what their words name. Their words, if any, also say what kind of versions they want and how many.

How to work:
- `moonframe variants` is run as the check command in "This app" is, with `--check` taken out and `variants <command> ...` put at the end, after the app's folder if it names one: `"/path/to/moonframe" --user /u /app variants new DIR`.
- Start the folder with `variants new <workdir>/design/<short-name>.variants --count N --ask "<what they asked for>"`: N is as many as they ask for, else 6. Variant A stays "Now", the app as it is, to compare against.
- Make the others really differ: layout, density, hierarchy, color, what shows at all; not one idea at different paddings. Name each in two or three words and give it a one-line `note` in variants.toml saying what it tries and what it gives up.
- In each variant's folder put copies of only the files it changes, laid out like the app's folder, and change the copies. A mod or provider replaces the one of the same name whole, so copy its entire folder; a style.luau merges over the app's, so write only the rules it changes. Never edit the app's own files.
- Run `variants check DIR` until it reports no problem for any variant.
- Then run `variants open DIR`: it draws each variant as the app runs and shows them in a Variants tab of the user's window. If it says the build draws no pictures and the workdir has a justfile with a `variants` recipe (Moonframe's own checkout), run `just variants open DIR` there instead. Otherwise stop and tell the user this build cannot draw variants.
- Read two or three of the pictures in DIR/shots before you end: a picture of an error or an empty window is a broken variant to fix and draw again (`variants open DIR` again).
- Do not commit, push, build, or stop the user's running app.
- End with one line per variant (letter, name, what it tries), then: pick one in the Variants tab (Pick copies which) and ask here to apply it, which `variants apply DIR <letter>` does.]]
end

-- Starts the agent ahead of the request, while the user writes it, so the
-- run that follows takes it without waiting for it to start.
local function warm(agent: string?): any
	return { to = "provider:acp", msg = { warm = true, agent = agent } }
end

-- Our runs, newest first.
local function ours(acp: any): { any }
	local runs = {}
	for _, run in (acp and acp.runs) or {} do
		if run.owner == "feedback" then
			table.insert(runs, run)
		end
	end
	return runs
end

-- The newest time one of `runs` finished.
local function newest(runs: { any }): number
	local latest = 0
	for _, run in runs do
		if run.finished and run.finished > latest then
			latest = run.finished
		end
	end
	return latest
end

local function going(run: any): boolean
	return run.status == "starting" or run.status == "running" or run.status == "waiting"
end

-- Opens the window (or raises it) and starts an agent for the request.
local function show(state: State): { any }
	state.open = true
	state.seen = state.latest
	local size = if #state.runs > 0 then LISTING else nil
	return { { to = "app:window", msg = { open = WINDOW, size = size } }, warm(state.agent) }
end

-- What the window draws from this mod, shared on `feedback/dialog`.
local function shared(state: State): any
	return {
		to = TOPIC,
		msg = {
			text = state.text,
			agent = state.agent,
			picking = state.picking,
			attached = state.attached,
			copied = state.copied,
			listening = state.listening,
			expanded = state.expanded,
			error = state.error,
			reply = state.reply,
			tab = state.tab,
		},
	}
end

-- A pick from Inspect Element, started from the window's Inspect button
-- (asked by the window's mod, which passes it on) or the app's quick
-- inspect shortcut (asked by this one).
local function inspected(state: State, pick: any): { any }?
	if pick.asker ~= "feedback" and pick.asker ~= WINDOW then
		return nil
	elseif pick.picking then
		state.inspecting = true
		return {}
	elseif state.inspecting then
		state.inspecting = false
		if pick.picked then
			state.attached = { element = pick.element, mod = pick.mod, at = pick.at, report = pick.report }
			state.copied = false
			-- Using the pick opens the window, as the shortcut starts
			-- from no window.
			return show(state)
		end
	end
	return {}
end

-- What `update` does with a message, and what it sends.
local function handle(state: State, msg: any): { any }?
	if type(msg) ~= "table" then
		if msg == "open" then
			state.picking = false
			state.error = nil
			return show(state)
		elseif msg == "close" then
			-- What the window showed counts as seen; closing drops the pick.
			state.open = false
			state.picking = false
			state.seen = state.latest
			state.attached = nil
			state.copied = false
			local sends: { any } = { { to = "app:window", msg = { close = WINDOW } } }
			if state.listening then
				state.listening = false
				table.insert(sends, STOP_LISTENING)
			end
			return sends
		elseif msg == "pick-agent" then
			state.picking = not state.picking
		elseif msg == "close-agents" then
			state.picking = false
		elseif msg == "detach" then
			state.attached = nil
			state.copied = false
		elseif msg == "copied" then
			state.copied = true
		end
		return {}
	end
	if msg.topic == "app/inspect" then
		return inspected(state, msg.value)
	elseif msg.inspected then
		-- The window's own picks, passed on.
		return inspected(state, msg.inspected)
	elseif msg.topic == "tabs/main" then
		state.tab = msg.value and msg.value.title
	elseif msg.topic == "provider/acp" then
		state.runs = ours(msg.value)
		state.pid = msg.value and msg.value.pid
		state.latest = newest(state.runs)
		if state.open then
			state.seen = state.latest
		end
	elseif msg.msg == "type" then
		state.text = msg.value
	elseif msg.msg == "dictated" then
		local blank = string.match(state.text or "", "^%s*$") ~= nil
		state.text = if blank then msg.value else `{state.text} {msg.value}`
	elseif msg.msg == "listening" then
		state.listening = msg.value and state.open
		if msg.value and not state.open then
			return { STOP_LISTENING }
		end
	elseif msg.msg == "dictation-failed" then
		state.error = msg.value
	elseif msg.agent_pick then
		state.agent = msg.agent_pick
		state.picking = false
		return { warm(state.agent) }
	elseif msg.expand then
		state.expanded = if state.expanded == msg.expand then nil else msg.expand
		state.reply = ""
	elseif msg.follow_type then
		state.reply = msg.value or ""
	elseif msg.forget_thread then
		-- Each run of the conversation.
		local sends = {}
		for _, run in state.runs do
			if run.id == msg.forget_thread or run.thread == msg.forget_thread then
				table.insert(sends, { to = "provider:acp", msg = { forget = run.id } })
			end
		end
		return sends
	elseif msg.undo_thread then
		-- Newest first, so the app ends up as the conversation found it.
		local sends = {}
		for _, run in state.runs do
			if (run.id == msg.undo_thread or run.thread == msg.undo_thread) and run.changed and not run.undone then
				table.insert(sends, { to = "provider:acp", msg = { undo = run.id } })
			end
		end
		return sends
	elseif msg.follow then
		-- A follow-up in the conversation `msg.follow`, with what was said.
		local text = msg.value or state.reply
		if string.match(text or "", "^%s*$") then
			return nil
		end
		local said = {}
		for index = #state.runs, 1, -1 do
			local run = state.runs[index]
			if run.id == msg.follow or run.thread == msg.follow then
				table.insert(said, { request = run.text, answer = run.message or run.error or run.status })
			end
		end
		state.reply = ""
		state.error = nil
		state.next_req += 1
		local req_id = `feedback:{state.next_req}`
		state.pending[req_id] = { following = msg.follow, quiet = msg.quiet }
		return {
			{
				to = "provider:acp",
				msg = {
					start = text,
					id = req_id,
					thread = msg.follow,
					agent = state.agent,
					app = true,
					instructions = instructions(state.pid, true),
					context = { main_tab = state.tab, conversation = said },
				},
			},
		}
	elseif msg.send then
		-- The Send button can't read the field, so it carries no `value`;
		-- ⌘↩ does.
		local text = msg.value or state.text
		local blank = string.match(text or "", "^%s*$") ~= nil
		if blank and not (msg.variants and state.attached) then
			return nil
		elseif msg.variants and blank then
			-- Build variants of the pick, with nothing more said.
			text = `Build variants of {state.attached.element}`
		end
		local context = msg.context or {}
		context.main_tab = context.main_tab or state.tab
		if state.attached then
			context.inspect_element_selection = state.attached.report
		end
		-- The window stays open on the new run, which opens under the
		-- field as it starts, so the user follows it and replies there.
		state.text = ""
		state.error = nil
		state.attached = nil
		state.copied = false
		state.next_req += 1
		local req_id = `feedback:{state.next_req}`
		state.pending[req_id] = { following = nil :: string?, quiet = msg.quiet == true }
		local sends: { any } = {
			{
				to = "provider:acp",
				msg = {
					start = text,
					id = req_id,
					agent = state.agent,
					app = true,
					instructions = if msg.variants then variant_instructions() else instructions(state.pid, false),
					context = context,
				},
			},
		}
		if state.listening then
			state.listening = false
			table.insert(sends, STOP_LISTENING)
		end
		if not msg.quiet then
			-- Sent from the window, which then lists the new session: it
			-- grows to make room, unless already larger.
			table.insert(sends, { to = "app:window", msg = { open = WINDOW, size = LISTING } })
		end
		return sends
	elseif type(msg.reply) == "string" and string.sub(msg.reply, 1, 9) == "feedback:" and msg.action == "finished" then
		-- Ready for a follow-up while the window is open.
		if state.open then
			return { warm(state.agent) }
		end
	elseif type(msg.reply) == "string" and string.sub(msg.reply, 1, 9) == "feedback:" and msg.action == "start" then
		local entry = state.pending[msg.reply]
		state.pending[msg.reply] = nil
		local following = entry and entry.following or nil
		local quiet = entry and entry.quiet or nil
		if msg.ok then
			state.expanded = following or msg.run
		else
			-- In the window, with why; the Developer tools show it themselves.
			state.error = msg.error
			if not quiet and not state.open then
				return show(state)
			end
		end
	end
	return {}
end

return mod {
	title = "Feedback",
	subscribe = { "tabs/main", "provider/acp", "app/inspect" },

	init = function(previous: State?): State
		local seen = previous and previous.seen or 0
		return {
			open = false,
			text = "",
			agent = previous and previous.agent,
			picking = false,
			-- Not kept: a pick belongs to the request being written.
			attached = nil,
			copied = false,
			inspecting = false,
			expanded = nil,
			error = nil,
			latest = seen,
			seen = seen,
			tab = nil,
			reply = "",
			next_req = 0,
			pending = {},
			runs = {},
			pid = nil,
		}
	end,

	update = function(state: State, msg)
		local sends = handle(state, msg)
		if sends == nil then
			return nil
		end
		-- Runs reach the window through `app.acp`; the rest through the
		-- topic, sent only when the window has something new to draw.
		if not (type(msg) == "table" and msg.topic == "provider/acp") then
			table.insert(sends, shared(state))
		end
		return state, sends
	end,

	view = function(state: State, app)
		local runs = ours(app.acp)
		local running, asking = 0, false
		for _, run in runs do
			if going(run) then
				running += 1
			end
			asking = asking or run.status == "waiting"
		end
		local unseen = state.latest > state.seen

		-- Sparkles, not a help `?`: this changes the app, it is not docs.
		local icon = if asking then "circle-alert" elseif running > 0 then "loader-circle" else "sparkles"
		return ui.row {
			-- `feedback-button` lets an app reshape the button (a round one
			-- in a round corner) without restyling every `tool`.
			class = if asking then "tool feedback-button feedback-magic feedback-asking" else "tool feedback-button feedback-magic",
			align = "center",
			justify = "center",
			msg = "open",
			tooltip = if asking
				then "An agent needs your answer"
				elseif running > 0 then "Make it yours (an agent is working)"
				else "Make it yours: point at anything, say what to change",
			ui.icon { name = icon :: any, spin = running > 0 and not asking },
			unseen and running == 0 and ui.row { class = "feedback-dot", float = { top = 3, right = 3 } },
		}
	end,

	styles = {
		[".feedback-dot"] = { width = 6, height = 6, radius = 3, background = "accent" },
		-- Accent, so it stands apart from the other tools.
		[".feedback-magic"] = { color = "accent" },
		[".feedback-magic:hover"] = { background = "accent/14", color = "accent" },
		[".feedback-asking"] = { color = "warning" },
		[".feedback-asking:hover"] = { color = "warning" },
	},
}
