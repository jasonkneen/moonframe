-- feature: messaging
-- The top of a conversation with a person: their avatar with an online or
-- offline dot, the name with a verified or unverified badge, a line of
-- presence ("Online", "Last seen 2h ago"), the app's actions, and, when
-- their safety number changed, a banner asking to check it again.

local avatar = use "avatar"
local banner = use "banner"
local pill = use "pill"

type Props = {
	name: string,
	detail: string?,
	online: boolean?,
	verified: boolean?,
	avatar: string?,
	color: string?,
	changed: boolean?,
	safety: any,
	actions: { any }?,
	to: string?,
}

return component {
	title = "Contact Header",
	category = "Messaging",
	icon = "user",
	description = "A conversation's header: the contact's avatar with an online dot, name, a verified or unverified badge, presence, actions, and a banner when their safety number changed.",
	when = "Over a `message-thread` in a messaging app. The badge or the banner's button opens a `safety-number` view. For an email's sender use `message-header`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["name"] = "the contact's name; the avatar's initials and colour come from it",
		["detail"] = "the line under the name (default \"Online\" or \"Offline\")",
		["online"] = "a green dot on the avatar",
		["verified"] = "true: a Verified badge; false: Not verified; nil: no badge",
		["avatar"] = "an image file instead of the initials",
		["color"] = "the avatar's colour instead of the one picked from the name",
		["changed"] = "their safety number changed: a warning banner under the header",
		["safety"] = "message the badge and the banner's button send, to show the safety number",
		["actions"] = "elements on the right (buttons)",
		["to"] = "mod to send `safety` to, if not the drawing one",
	},
	styles = {
		[".contact-header"] = { gap = 0 },
		[".contact-header-bar"] = { padding = { 10, 14 }, gap = 10, border = "bottom", border_color = "border" },
		[".contact-header-name"] = { weight = "semibold" },
		[".contact-header-detail"] = { color = "muted-foreground", size = "small" },
		[".contact-header-online"] = { color = "success", size = "small" },
		[".contact-header-presence"] = { radius = 999, border = "all", border_color = "background", background = "muted-foreground/50" },
		[".contact-header-presence-online"] = { background = "success" },
	},
	example = { name = "Ana Souza", online = true, verified = true, safety = "safety" },
	usage = [[local contact_header = use "contact-header"

contact_header {
	name = "Ana Souza", online = state.online, verified = state.verified,
	detail = if state.online then "Online" else "Last seen 2h ago",
	changed = state.key_changed, safety = "safety",
	actions = { ui.button { icon = "user-plus", variant = "ghost", small = true, msg = "invite" } },
}
-- update: msg == "safety" opens the safety number view.]],

	build = function(props: Props)
		local online = props.online == true
		local detail = props.detail or (if online then "Online" else "Offline")
		local badge = nil
		if props.verified ~= nil then
			badge = pill {
				label = if props.verified then "Verified" else "Not verified",
				icon = if props.verified then "shield" else "triangle-alert",
				tone = if props.verified then "success" else "neutral",
				msg = props.safety,
				to = props.to,
				tooltip = if props.safety ~= nil then "Show the safety number" else nil,
			}
		end
		local actions: { any } = props.actions or {}
		return ui.column {
			class = "contact-header",
			ui.row {
				class = "contact-header-bar",
				align = "center",
				ui.row {
					gap = "none",
					shrink = false,
					avatar { name = props.name, letters = 2, src = props.avatar, color = props.color, shape = "circle", size = "large" },
					ui.row {
						class = if online then { "contact-header-presence", "contact-header-presence-online" } else "contact-header-presence",
						width = 10,
						height = 10,
						float = { bottom = -1, right = -1 },
					},
				},
				ui.column {
					grow = true,
					gap = "none",
					ui.row {
						align = "center",
						gap = "small",
						ui.text { props.name, class = "contact-header-name", truncate = true },
						badge,
					},
					ui.text { detail, class = if online then "contact-header-online" else "contact-header-detail", truncate = true },
				},
				table.unpack(actions),
			},
			props.changed and banner {
				text = "Safety number changed",
				icon = "triangle-alert",
				tone = "warning",
				action = if props.safety ~= nil then { label = "Check", msg = props.safety, to = props.to } else nil,
			},
		}
	end,
}
