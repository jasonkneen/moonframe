-- feature: messaging
-- A slim pinned-message strip directly under a `contact-header`: a thin
-- accent rule, sender/title line, truncated message snippet, click-to-jump,
-- and an optional unpin button.

type Props = {
	sender: string?,
	text: string,
	label: string?,
	jump: any,
	unpin: any,
	to: string?,
}

return component {
	title = "Pinned Banner",
	category = "Messaging",
	icon = "pin",
	description = "A slim single-line banner under a contact header showing a pinned message, with click-to-jump and an optional unpin button.",
	when = "Under a `contact-header` when a conversation has a pinned message (Signal, Telegram, WhatsApp). For warning or status alerts use `banner`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["sender"] = "name of the person who sent the pinned message",
		["text"] = "pinned message preview text",
		["label"] = "custom heading instead of \"Pinned · SENDER\" or \"Pinned message\"",
		["jump"] = "message sent when the banner is clicked (e.g. to scroll_to the message)",
		["unpin"] = "message sent when the unpin button is clicked; omit to hide the button",
		["to"] = "mod or provider to send messages to, if not the drawing one",
	},
	styles = {
		[".pinned-banner"] = {
			background = "background",
			border = "bottom",
			border_color = "border",
			padding = { 7, 14 },
			gap = 10,
		},
		[".pinned-banner:hover"] = { background = "list-hover" },
		[".pinned-banner-accent"] = { width = 3, height = 26, radius = 2, background = "accent" },
		[".pinned-banner-title"] = { size = "small", weight = "semibold", color = "accent" },
		[".pinned-banner-text"] = { size = "small", color = "muted-foreground" },
	},
	example = {
		sender = "Ana Souza",
		text = "Train tickets & gate code: 4819# — platform 4 at 9:10 AM.",
		jump = "jump",
		unpin = "unpin",
	},
	usage = [[local pinned_banner = use "pinned-banner"

pinned_banner {
	sender = pinned.sender,
	text = pinned.text,
	jump = { jump = pinned.id },
	unpin = "unpin",
}]],

	build = function(props: Props)
		local heading = props.label or (if props.sender then `Pinned · {props.sender}` else "Pinned message")
		return ui.row {
			class = "pinned-banner",
			align = "center",
			shrink = false,
			msg = props.jump,
			to = props.to,
			ui.row { class = "pinned-banner-accent", shrink = false },
			ui.column {
				grow = true,
				gap = "none",
				ui.text { heading, class = "pinned-banner-title", truncate = true },
				ui.text { props.text, class = "pinned-banner-text", truncate = true },
			},
			props.unpin ~= nil and ui.button {
				icon = "close",
				variant = "ghost",
				small = true,
				tooltip = "Unpin message",
				msg = props.unpin,
				to = props.to,
			},
		}
	end,
}
