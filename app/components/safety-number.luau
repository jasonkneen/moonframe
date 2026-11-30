-- feature: messaging
-- The safety number two people compare to know nobody sits between them:
-- 60 digits in 12 groups of 5, a QR code of it to scan from the other's
-- screen, whether it has been verified, and a banner when it changed since.
-- The app computes the number and keeps the verification.

local banner = use "banner"
local pill = use "pill"
local qr_code = use "qr-code"

type Props = {
	name: string,
	number: string,
	qr: string?,
	verified: boolean?,
	changed: boolean?,
	verify: any,
	unverify: any,
	scan: any,
	size: number?,
	to: string?,
}

-- The digits of `number`, five at a time, with anything else left out.
local function groups(number: string): { string }
	local digits = string.gsub(number, "%D", "")
	local result: { string } = {}
	for start = 1, #digits, 5 do
		table.insert(result, string.sub(digits, start, start + 4))
	end
	return result
end

return component {
	title = "Safety Number",
	category = "Messaging",
	icon = "shield",
	description = "A safety number to compare: 12 groups of 5 digits, a QR code of it, a verified or unverified badge, a banner when it changed, and buttons to mark it verified or scan the other's.",
	when = "A sheet or page opened from a `contact-header`'s badge in an end-to-end encrypted messaging app. For a link someone scans to add you use `invite-card`; for any text as a QR code use `qr-code`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["name"] = "the contact's name",
		["number"] = "the 60 digits; spaces and other characters are left out",
		["qr"] = "what the QR code holds (default the digits)",
		["verified"] = "true when the user marked it verified",
		["changed"] = "it changed since it was last seen or verified: a warning banner",
		["verify"] = "message of the Mark as verified button; no button without it",
		["unverify"] = "message of the Clear verification button shown once verified",
		["scan"] = "message of a Scan their code button; no button without it",
		["size"] = "the QR code's side in pixels (default 168)",
		["to"] = "mod to send them to, if not the drawing one",
	},
	styles = {
		[".safety-number"] = { gap = 14, padding = 16, radius = 12, border = true, border_color = "border", background = "card" },
		[".safety-number-title"] = { weight = "semibold" },
		[".safety-number-hint"] = { color = "muted-foreground", size = "small" },
		[".safety-number-body"] = { gap = 20 },
		[".safety-number-grid"] = { gap = 8 },
		[".safety-number-line"] = { gap = 14 },
		[".safety-number-group"] = { font = "mono", size = "large", weight = "medium" },
	},
	example = {
		name = "Ana",
		number = "37291 04412 88310 57261 19034 66120 48821 90357 21146 73302 55019 84467",
		verified = false,
		verify = "verify",
		size = 140,
	},
	usage = [[local safety_number = use "safety-number"

safety_number {
	name = "Ana", number = state.safety_number, verified = state.verified,
	changed = state.key_changed, verify = "verify", unverify = "unverify", scan = "scan",
}
-- update: "verify" and "unverify" set the contact's verification;
-- "scan" opens the camera to read the other's code.]],

	build = function(props: Props)
		local list = groups(props.number or "")
		local lines: { Element } = {}
		for start = 1, #list, 4 do
			local cells: { Element } = {}
			for index = start, math.min(start + 3, #list) do
				table.insert(cells, ui.text { list[index], class = "safety-number-group" })
			end
			table.insert(lines, ui.row { class = "safety-number-line", table.unpack(cells) })
		end
		local verified = props.verified == true
		local buttons: { any } = {}
		if verified and props.unverify ~= nil then
			table.insert(buttons, ui.button { "Clear verification", small = true, variant = "outline", msg = props.unverify, to = props.to })
		elseif not verified and props.verify ~= nil then
			table.insert(buttons, ui.button { "Mark as verified", icon = "shield", small = true, msg = props.verify, to = props.to })
		end
		if props.scan ~= nil then
			table.insert(buttons, ui.button { "Scan their code", icon = "scan", small = true, variant = "outline", msg = props.scan, to = props.to })
		end
		return ui.column {
			class = "safety-number",
			ui.row {
				align = "center",
				gap = "small",
				ui.text { `Safety number with {props.name}`, class = "safety-number-title", truncate = true },
				ui.spacer(),
				pill {
					label = if verified then "Verified" else "Not verified",
					icon = if verified then "shield" else "triangle-alert",
					tone = if verified then "success" else "neutral",
				},
			},
			props.changed and banner {
				text = "This safety number changed",
				detail = `{props.name} may have a new computer, or someone may be listening in`,
				icon = "triangle-alert",
				tone = "warning",
			},
			ui.row {
				class = "safety-number-body",
				align = "center",
				wrap = true,
				qr_code { text = props.qr or table.concat(list), size = props.size or 168 },
				ui.column {
					class = "safety-number-grid",
					table.unpack(lines),
				},
			},
			ui.text {
				`Compare these numbers with the ones on {props.name}'s screen, in person or on a call, or scan each other's code. If they match, nobody sits between you.`,
				class = "safety-number-hint",
				wrap = true,
			},
			#buttons > 0 and ui.row { gap = "small", table.unpack(buttons) },
		}
	end,
}
