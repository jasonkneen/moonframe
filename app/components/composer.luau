-- Where a message to an agent is written: a chip naming who it goes to, an
-- attach button, the field, and a round send button. The host keeps the
-- text; the mod gets it on each edit and on send.

type Props = {
	id: string?,
	value: string?,
	placeholder: string?,
	agent: string?,
	icon: string?,
	change: any,
	submit: any,
	attach: any,
	send: any,
	stop: any,
	trailing: any,
	actions: { any }?,
	to: string?,
	focus: boolean?,
	multiline: boolean?,
	disabled: boolean?,
	reason: string?,
	reason_icon: string?,
}

return component {
	title = "Composer",
	category = "Forms",
	icon = "send",
	description = "A message box for an agent or a person: a chip naming it, an attach button, the field (one line or growing) and a round send button; off, with the reason, when nothing can be sent.",
	when = "The bottom of a chat with an agent or a person. For a search box use `search-field`; for a longer form field use `ui.input` with `multiline`.",
	props = {
		["id"] = "keeps the text across renders (default \"composer\")",
		["value"] = "the text; \"\" after sending clears it",
		["placeholder"] = "grey text while empty",
		["agent"] = "who it goes to, in a chip above the field",
		["icon"] = "the chip's icon (default sparkles)",
		["change"] = "sent on each edit, with `value` set to the text",
		["submit"] = "sent on Enter and by the send button, with `value`",
		["attach"] = "message the attach button sends; no button without it",
		["actions"] = "elements between the field and the send button (an AI draft button)",
		["send"] = "message the round button sends; a click cannot read the field, so the mod keeps the text from `change`",
		["stop"] = "when set, turns the round button into Stop (square icon) and sends this message instead of `send`",
		["trailing"] = "custom element replacing the trailing Send/Stop button (e.g. a split send menu)",
		["to"] = "mod to send them to, if not the drawing one",
		["focus"] = "take focus when it appears",
		["multiline"] = "a field that grows to six lines; Enter adds a line and ⌘↩ (Ctrl+Enter) sends",
		["disabled"] = "nothing can be typed or sent: say why in `reason`",
		["reason"] = "a line above the field saying why sending is off or what happens to a message (\"Ana is offline: messages wait until you are both online\")",
		["reason_icon"] = "the reason's icon (default wifi-off)",
	},
	styles = {
		[".composer"] = { background = "background", border = true, border_color = "border", radius = 14, padding = { 10, 12 }, gap = 8, shadow = "0 2px 8px #0000000d" },
		[".composer-chip"] = { background = "secondary", radius = 6, padding = { 2, 8 }, gap = 6 },
		[".composer-chip-icon"] = { color = "accent" },
		[".composer-field"] = { background = "#00000000", border = "none", shadow = "none", padding = { 4, 0 } },
		[".composer-send"] = { background = "foreground", color = "background", radius = 14 },
		[".composer-stop"] = { background = "foreground", color = "background", radius = 14 },
		[".composer-attach"] = { color = "muted-foreground" },
		[".composer-send-disabled"] = { opacity = 0.35 },
		[".composer-reason"] = { color = "muted-foreground", gap = 6 },
	},
	example = { agent = "Sales agent", placeholder = "Ask the sales agent anything…", attach = "attach", submit = "send", send = "send" },

	build = function(props: Props)
		local submit = props.submit
		-- The line: attach, the field, the mod's actions, then send.
		local line: { any } = {}
		if props.attach ~= nil then
			table.insert(line, ui.button { icon = "link", variant = "ghost", small = true, msg = props.attach, to = props.to, disabled = props.disabled })
		end
		table.insert(line, ui.input {
			id = props.id or "composer",
			value = props.value,
			placeholder = props.placeholder or "Write a message…",
			change = props.change,
			submit = submit,
			to = props.to,
			focus = props.focus,
			multiline = props.multiline,
			max_rows = if props.multiline then 6 else nil,
			disabled = props.disabled,
			grow = true,
			class = "composer-field",
		})
		local actions: { any } = props.actions or {}
		for _, action in actions do
			table.insert(line, action)
		end
		if props.trailing ~= nil then
			table.insert(line, props.trailing)
		else
			local stopping = props.stop ~= nil
			local classes = { "composer-send" }
			if stopping then
				table.insert(classes, "composer-stop")
			end
			if props.disabled then
				table.insert(classes, "composer-send-disabled")
			end
			table.insert(line, ui.row {
				class = classes,
				width = 28,
				height = 28,
				align = "center",
				justify = "center",
				shrink = false,
				tooltip = if props.disabled
					then props.reason
					elseif stopping then "Stop"
					elseif props.multiline then "Send (⌘↩)"
					else "Send (Enter)",
				msg = if props.disabled then nil elseif stopping then props.stop else props.send,
				to = props.to,
				ui.icon { name = (if stopping then "square" else "arrow-up") :: any, size = "small" },
			})
		end
		return ui.column {
			class = "composer",
			props.reason and ui.row {
				class = "composer-reason",
				align = "center",
				ui.icon { name = (props.reason_icon or "wifi-off") :: any, size = "small" },
				ui.text { props.reason, size = "small", wrap = true },
			},
			props.agent and ui.row {
				class = "composer-chip",
				align = "center",
				hug = true,
				ui.icon { name = (props.icon or "sparkles") :: any, size = "small", class = "composer-chip-icon" },
				ui.text { props.agent, size = "small", weight = "medium" },
			},
			ui.row {
				align = "center",
				gap = "small",
				table.unpack(line),
			},
		}
	end,
}
