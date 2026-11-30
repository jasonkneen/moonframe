-- feature: messaging
-- An invitation to add you as a contact: a QR code to scan and the same
-- link to copy, with how long it still works. The view has no clock: the
-- app passes the seconds left on each tick and makes a new link when asked.

local copy_field = use "copy-field"
local progress = use "progress"
local qr_code = use "qr-code"

type Props = {
	link: string,
	qr: string?,
	seconds: number?,
	total: number?,
	title: string?,
	detail: string?,
	copied: boolean?,
	copy: any,
	renew: any,
	size: number?,
	to: string?,
}

-- "4:05" or "1:02:05".
local function clock(seconds: number): string
	local whole = math.max(0, math.ceil(seconds))
	local hours, minutes, rest = whole // 3600, whole // 60 % 60, whole % 60
	if hours > 0 then
		return string.format("%d:%02d:%02d", hours, minutes, rest)
	end
	return string.format("%d:%02d", minutes, rest)
end

return component {
	title = "Invite Card",
	category = "Messaging",
	icon = "user-plus",
	description = "An invitation to add a contact: a QR code and the link to copy, with a countdown to its expiry; once expired, the code gives way to a button for a new one.",
	when = "Adding someone in a messaging or pairing flow, in a sheet or a page. For comparing keys once added use `safety-number`; for a QR code alone use `qr-code`; for a link alone use `copy-field`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["link"] = "the invite link, shown and copied",
		["qr"] = "what the QR code holds (default the link)",
		["seconds"] = "seconds left before it expires; 0 or less: expired; nil: it does not expire",
		["total"] = "seconds it lasts in all, for the bar (no bar without it)",
		["title"] = "the heading (default \"Invite a contact\")",
		["detail"] = "a line under the heading (default how to use it)",
		["copied"] = "show Copied on the copy button (the app sets it after `copy`)",
		["copy"] = "message the copy button sends",
		["renew"] = "message of the New link button, shown once expired",
		["size"] = "the QR code's side in pixels (default 180)",
		["to"] = "mod to send them to, if not the drawing one",
	},
	styles = {
		[".invite-card"] = { gap = 12, padding = 16, radius = 12, border = true, border_color = "border", background = "card", width = 320 },
		[".invite-card-title"] = { weight = "semibold" },
		[".invite-card-detail"] = { color = "muted-foreground", size = "small" },
		[".invite-card-expired"] = { gap = 8, padding = 16, radius = 8, background = "secondary" },
		[".invite-card-expired-text"] = { color = "muted-foreground" },
		[".invite-card-time"] = { color = "muted-foreground", size = "small" },
		[".invite-card-time-low"] = { color = "warning", size = "small", weight = "medium" },
	},
	example = {
		link = "https://moonmail.app/invite/7Q2K-M4XD-91PF",
		seconds = 245,
		total = 600,
		copy = "copy",
		renew = "renew",
		size = 150,
	},
	usage = [[local invite_card = use "invite-card"

invite_card {
	link = state.invite.link, seconds = state.seconds_left, total = 600,
	copy = "copy", copied = state.copied, renew = "renew",
}
-- update: the copy button copies the link itself and sends "copy" (set `copied`);
-- "renew" makes a new invite.]],

	build = function(props: Props)
		local seconds = props.seconds
		local expired = seconds ~= nil and seconds <= 0
		local size = props.size or 180
		local code: Element
		if expired then
			code = ui.column {
				class = "invite-card-expired",
				align = "center",
				justify = "center",
				height = size,
				ui.icon { name = "timer", size = "large", class = "invite-card-expired-text" },
				ui.text { "This invite expired", class = "invite-card-expired-text" },
				props.renew ~= nil and ui.button { "New link", icon = "refresh-cw", small = true, msg = props.renew, to = props.to },
			}
		else
			code = ui.row { justify = "center", qr_code { text = props.qr or props.link, size = size } }
		end
		local countdown: any = nil
		if seconds ~= nil and not expired then
			local low = seconds < 60
			local text = `Expires in {clock(seconds)}`
			if props.total and props.total > 0 then
				countdown = progress {
					value = math.clamp(seconds / props.total, 0, 1),
					detail = text,
					percent = false,
					tone = if low then "warning" else "accent",
					width = 288,
				}
			else
				countdown = ui.text { text, class = if low then "invite-card-time-low" else "invite-card-time" }
			end
		end
		return ui.column {
			class = "invite-card",
			ui.column {
				gap = "none",
				ui.text { props.title or "Invite a contact", class = "invite-card-title" },
				ui.text {
					props.detail or "Have them scan this code, or send them the link. It works once.",
					class = "invite-card-detail",
					wrap = true,
				},
			},
			code,
			countdown,
			not expired and copy_field { text = props.link, copied = props.copied, msg = props.copy, to = props.to },
		}
	end,
}
