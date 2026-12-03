-- Far-left Discord/Slack workspace switcher rail + Activity, Channel Browser,
-- and Search quick utilities pinned at the foot.

local workspace_rail = use "workspace-rail"

type State = {}

-- A rail tile from a provider workspace (Demo workspaces, IRC networks, Campfire).
local function tile(ws: any): any
	return {
		id = ws.id,
		name = ws.name,
		initial = ws.initial,
		color = ws.color,
		unread = ws.unread,
		mentions = ws.mentions,
		tooltip = ws.tooltip or ws.name,
		context = ws.context,
	}
end

return mod<<State>> {
	init = function()
		return {}
	end,

	update = function(state, msg)
		if type(msg) == "table" then
			if msg.select_workspace then
				return state, { { to = "provider:chorus", msg = { cmd = "select_workspace", workspace_id = msg.select_workspace } } }
			elseif msg.open_inbox then
				return state, { { to = "provider:chorus", msg = { cmd = "open_inbox" } } }
			elseif msg.toggle_folder then
				return state, { { to = "provider:chorus", msg = { cmd = "toggle_folder", folder_id = msg.toggle_folder } } }
			elseif msg.choose_backend then
				return state, { { to = "backends", msg = { choose = true } } }
			elseif msg.cmd then
				return state, { { to = "provider:chorus", msg = msg } }
			end
		end
	end,

	view = function(_, app)
		local chorus = app.chorus
		local is_campfire = chorus ~= nil and chorus.backend == "campfire"
		local is_irc = chorus ~= nil and chorus.backend == "irc"
		local rail = if chorus then chorus.rail else nil
		local live = rail ~= nil and rail.inbox ~= nil
		-- A backend plugged in (BACKENDS.md): any other real server.
		local is_plugin = chorus ~= nil and chorus.backend ~= "demo" and not is_campfire and not is_irc
		local active = chorus ~= nil and (chorus.demo_mode ~= false or is_campfire or is_irc or is_plugin or live)
		if not active or not chorus then
			return ui.row { width = 0 }
		end

		local caps = chorus.capabilities or {}
		-- Every open connection: Demo workspaces, then IRC and Campfire folders.
		local items: { any } = {}
		for _, ws in (if rail then rail.items else chorus.workspaces) or {} do
			if ws.items then
				local inner: { any } = {}
				for _, child in ws.items do
					table.insert(inner, tile(child))
				end
				table.insert(items, { id = ws.id, name = ws.name, color = ws.color, collapsed = ws.collapsed, items = inner, tooltip = ws.name })
			else
				table.insert(items, tile(ws))
			end
		end

		local folders: { any } = {}
		for _, folder in (if rail then rail.folders else chorus.folders) or {} do
			table.insert(folders, {
				id = folder.id,
				name = folder.name,
				color = folder.color,
				collapsed = folder.collapsed,
				items = folder.items or {},
				tooltip = folder.name,
			})
		end

		local view = chorus.view or "feed"
		local huddle_on = chorus.huddle and chorus.huddle.connected == true

		local bottom_items: { any } = {
			{
				id = "activity",
				icon = "bell",
				tooltip = "Activity & Mentions",
				count = chorus.activity_unread or 0,
				selected = view == "activity",
				msg = { cmd = "set_view", view = "activity" },
			},
			{
				id = "browser",
				icon = "globe",
				tooltip = "Browse Channels",
				selected = view == "browser",
				msg = { cmd = "set_view", view = "browser" },
			},
		}
		if caps.voice ~= false then
			table.insert(bottom_items, {
				id = "stage",
				icon = "headphones",
				tooltip = if huddle_on then "Open Active Huddle Stage" else "Start Design Lounge Huddle",
				selected = view == "stage",
				msg = { cmd = "set_view", view = "stage" },
			})
		end

		return ui.column {
			class = "ch-rail",
			width = 60,
			shrink = false,
			workspace_rail {
				items = items,
				folders = folders,
				selected = if view == "feed" or view == "stage" then (if rail then rail.selected else chorus.workspace_id) else nil,
				header = if live
					then {
						{
							id = "inbox",
							icon = "inbox",
							tooltip = "Inbox: direct messages and mentions from every network",
							count = rail.inbox.count,
							selected = rail.inbox.selected == true,
							msg = { open_inbox = true },
						},
					}
					else nil,
				event = "select_workspace",
				folder_event = "toggle_folder",
				add = if is_plugin then { choose_backend = true }
					elseif live or is_irc or is_campfire then { cmd = "open_modal", modal = "irc", fresh = true }
					else { cmd = "add_workspace" },
				add_tooltip = if is_plugin then "Connect another chat server"
					elseif live or is_irc or is_campfire then "Add an IRC network"
					else "Create a demo workspace",
				fill = true,
				bottom = bottom_items,
			},
		}
	end,
}
