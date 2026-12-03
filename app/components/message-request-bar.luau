-- feature: messaging
-- Bottom action bar replacing the composer for an unaccepted conversation
-- from someone outside your contacts: explanation and Block, Delete, or
-- Accept buttons.

type Props = {
	name: string,
	detail: string?,
	accept: any,
	block: any,
	delete: any,
	accept_label: string?,
	to: string?,
}

return component {
	title = "Message Request Bar",
	category = "Messaging",
	icon = "shield",
	description = "Bottom action bar replacing the composer for unknown contacts, with Block, Delete, and Accept actions.",
	when = "At the bottom of an unaccepted 1-to-1 conversation in place of a `composer`. For general confirmation prompts use `confirm`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["name"] = "the sender's display name",
		["detail"] = "optional line explaining what accepting shares",
		["accept"] = "message sent when Accept is clicked; omit to hide",
		["block"] = "message sent when Block is clicked; omit to hide",
		["delete"] = "message sent when Delete is clicked; omit to hide",
		["accept_label"] = "custom label for the primary button (default \"Accept Request\")",
		["to"] = "mod or provider to send messages to, if not the drawing one",
	},
	styles = {
		[".message-request-bar"] = {
			background = "background",
			border = "top",
			border_color = "border",
			padding = { 14, 18 },
			gap = 8,
		},
		[".message-request-bar-title"] = { weight = "semibold" },
		[".message-request-bar-detail"] = { size = "small", color = "muted-foreground" },
	},
	example = {
		name = "Mateo Ruiz",
		accept = "accept",
		block = "block",
		delete = "delete",
	},
	usage = [[local message_request_bar = use "message-request-bar"

message_request_bar {
	name = chat.name,
	accept = "accept",
	block = "block",
	delete = "delete",
}]],

	build = function(props: Props)
		return ui.column {
			class = "message-request-bar",
			align = "center",
			shrink = false,
			ui.text { `{props.name} is not in your contacts.`, class = "message-request-bar-title", wrap = true },
			ui.text {
				props.detail or "Accept to reply and share read receipts and online presence.",
				class = "message-request-bar-detail",
				wrap = true,
			},
			ui.row {
				gap = "small",
				align = "center",
				props.block ~= nil and ui.button {
					"Block",
					icon = "ban",
					variant = "danger",
					small = true,
					msg = props.block,
					to = props.to,
				},
				props.delete ~= nil and ui.button {
					"Delete",
					icon = "trash-2",
					variant = "outline",
					small = true,
					msg = props.delete,
					to = props.to,
				},
				props.accept ~= nil and ui.button {
					props.accept_label or "Accept Request",
					icon = "check",
					variant = "primary",
					small = true,
					msg = props.accept,
					to = props.to,
				},
			},
		}
	end,
}
