-- feature: messaging
-- Compact floating 1-to-1 audio/video call Picture-in-Picture overlay: remote
-- peer avatar, encrypted status and live duration, optional self-view badge,
-- and mute, camera, and hang-up controls.

local avatar = use "avatar"

type Props = {
	name: string,
	src: string?,
	color: string?,
	kind: string?,
	seconds: number?,
	muted: boolean?,
	camera: boolean?,
	encrypted: boolean?,
	toggle_mute: any,
	toggle_camera: any,
	hangup: any,
	width: number?,
	to: string?,
}

local function clock(seconds: number): string
	local whole = math.max(0, math.floor(seconds))
	return string.format("%02d:%02d", whole // 60, whole % 60)
end

return component {
	title = "Call PiP",
	category = "Messaging",
	icon = "video",
	description = "Compact floating 1-to-1 audio or video call card with encrypted timer, self-view badge, mute, camera, and hang-up controls.",
	when = "Floated in the corner of a 1-to-1 messaging app while a call is active. For multi-participant meeting grids use `call-stage`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["name"] = "remote participant's display name",
		["src"] = "optional avatar image path",
		["color"] = "optional avatar tint color",
		["kind"] = "\"audio\" or \"video\" (default \"audio\")",
		["seconds"] = "elapsed call duration in seconds",
		["muted"] = "true highlights the mute button and shows mic-off",
		["camera"] = "true shows the video icon and active self-view",
		["encrypted"] = "show the green lock icon beside the timer (default true)",
		["toggle_mute"] = "message sent when mute is clicked",
		["toggle_camera"] = "message sent when camera is clicked",
		["hangup"] = "message sent when hang-up is clicked",
		["width"] = "card width in pixels (default 256)",
		["to"] = "mod or provider to send messages to, if not the drawing one",
	},
	styles = {
		[".call-pip"] = {
			background = "card",
			border = "all",
			border_color = "border",
			radius = 14,
			clip = true,
			shadow = "0 18px 42px -8px #00000066",
		},
		[".call-pip-stage"] = { background = "secondary", padding = 16, gap = 6 },
		[".call-pip-self"] = {
			background = "card",
			border = "all",
			border_color = "border",
			radius = 8,
			padding = { 4, 8 },
		},
		[".call-pip-bar"] = { background = "background", border = "top", border_color = "border", padding = 10, gap = 10 },
		[".call-pip-btn"] = {
			width = 34,
			height = 34,
			radius = 999,
			background = "card",
			border = "all",
			border_color = "border",
			color = "foreground",
		},
		[".call-pip-btn:hover"] = { background = "list-hover" },
		[".call-pip-btn:selected"] = { background = "accent/18", border_color = "accent", color = "accent" },
		[".call-pip-end"] = { width = 34, height = 34, radius = 999, background = "danger", color = "#ffffff" },
	},
	example = {
		name = "Ana Souza",
		color = "#3b82f6",
		kind = "video",
		seconds = 142,
		muted = false,
		camera = true,
		toggle_mute = "mute",
		toggle_camera = "camera",
		hangup = "end",
	},
	usage = [[local call_pip = use "call-pip"

ui.row {
	float = { top = 56, right = 18 },
	call_pip {
		name = call.name, kind = call.kind, seconds = call.seconds,
		muted = call.muted, camera = call.camera,
		toggle_mute = "mute", toggle_camera = "cam", hangup = "end",
	},
}]],

	build = function(props: Props)
		local is_video = props.kind == "video"
		local muted = props.muted == true
		local cam_on = props.camera == true
		local encrypted = props.encrypted ~= false
		return ui.column {
			class = "call-pip",
			width = props.width or 256,
			gap = "none",
			ui.column {
				class = "call-pip-stage",
				height = 148,
				align = "center",
				justify = "center",
				avatar { name = props.name, letters = 2, src = props.src, color = props.color, shape = "circle", size = "large" },
				ui.text { props.name, weight = "semibold", truncate = true },
				ui.row {
					align = "center",
					gap = "small",
					encrypted and ui.icon { name = "lock", size = "small", tone = "success" },
					ui.text {
						`{if is_video then "Video" else "Voice"} · {clock(props.seconds or 0)}`,
						size = "small",
						tone = "muted",
					},
				},
				is_video and ui.row {
					class = "call-pip-self",
					float = { bottom = 8, right = 8 },
					align = "center",
					gap = "small",
					ui.icon { name = if cam_on then "video" else "video-off", size = "small", tone = "muted" },
					ui.text { if cam_on then "You" else "Cam off", size = "small", tone = "muted" },
				},
			},
			ui.row {
				class = "call-pip-bar",
				align = "center",
				justify = "center",
				ui.row {
					class = "call-pip-btn",
					align = "center",
					justify = "center",
					selected = muted,
					tooltip = if muted then "Unmute microphone" else "Mute microphone",
					msg = props.toggle_mute,
					to = props.to,
					ui.icon { name = if muted then "mic-off" else "mic", size = "small" },
				},
				ui.row {
					class = "call-pip-btn",
					align = "center",
					justify = "center",
					selected = not cam_on,
					tooltip = if cam_on then "Turn camera off" else "Turn camera on",
					msg = props.toggle_camera,
					to = props.to,
					ui.icon { name = if cam_on then "video" else "video-off", size = "small" },
				},
				ui.row {
					class = "call-pip-end",
					align = "center",
					justify = "center",
					tooltip = "End call",
					msg = props.hangup,
					to = props.to,
					ui.icon { name = "phone-off", size = "small" },
				},
			},
		}
	end,
}
