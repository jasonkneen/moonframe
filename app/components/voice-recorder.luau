-- feature: messaging
-- Compact voice-note recording bar that replaces the composer while a user
-- records audio: pulsing dot, elapsed clock, animated amplitude bars, Cancel
-- and Send buttons.

type Props = {
	seconds: number?,
	peaks: { number }?,
	cancel: any,
	send: any,
	to: string?,
}

local DEFAULT_BARS: { number } = {
	0.30, 0.58, 0.85, 0.42, 0.96, 0.66, 0.36, 0.74,
	0.90, 0.52, 0.68, 0.40, 0.80, 0.48, 0.92, 0.62,
}

local function clock(seconds: number): string
	local whole = math.max(0, math.floor(seconds))
	return string.format("%d:%02d", whole // 60, whole % 60)
end

return component {
	title = "Voice Recorder",
	category = "Messaging",
	icon = "mic",
	description = "A compact composer recording strip with elapsed timer, live waveform bars, Cancel, and Send.",
	when = "In place of a `composer` while recording a voice note in a messaging app. For playing back a recorded clip use `audio-clip`; for speech-to-text use `dictation`. Needs the `messaging` Cargo feature (on in the starter app).",
	props = {
		["seconds"] = "elapsed recording duration in seconds (default 0)",
		["peaks"] = "optional list of 0..1 amplitude values for the bars",
		["cancel"] = "message sent when Cancel is clicked",
		["send"] = "message sent when Send is clicked",
		["to"] = "mod or provider to send messages to, if not the drawing one",
	},
	styles = {
		[".voice-recorder"] = {
			background = "card",
			border = "all",
			border_color = "danger/45",
			radius = 14,
			padding = { 8, 12 },
			gap = 10,
		},
		[".voice-recorder-dot"] = { width = 9, height = 9, radius = 999, background = "danger" },
		[".voice-recorder-time"] = { size = "small", font = "mono", weight = "semibold" },
		[".voice-recorder-bar"] = { background = "danger/75", radius = 999 },
	},
	example = { seconds = 14, cancel = "cancel", send = "send" },
	usage = [[local voice_recorder = use "voice-recorder"

voice_recorder {
	seconds = state.recording_seconds,
	cancel = "cancel-recording",
	send = "send-recording",
}]],

	build = function(props: Props)
		local sec = props.seconds or 0
		local source = if props.peaks and #props.peaks > 0 then props.peaks else DEFAULT_BARS
		local shift = math.floor(sec * 2)
		local bars: { Element } = {}
		for i = 1, #source do
			local idx = ((i + shift - 1) % #source) + 1
			local amp = math.clamp(source[idx], 0.1, 1)
			table.insert(bars, ui.row {
				class = "voice-recorder-bar",
				grow = true,
				height = math.max(4, math.floor(amp * 22)),
			})
		end
		return ui.row {
			class = "voice-recorder",
			align = "center",
			shrink = false,
			ui.row { class = "voice-recorder-dot", shrink = false },
			ui.text { clock(sec), class = "voice-recorder-time" },
			ui.row {
				grow = true,
				height = 24,
				align = "center",
				style = { gap = 2 },
				table.unpack(bars),
			},
			props.cancel ~= nil and ui.button {
				"Cancel",
				variant = "ghost",
				small = true,
				msg = props.cancel,
				to = props.to,
			},
			props.send ~= nil and ui.button {
				"Send",
				icon = "send",
				variant = "primary",
				small = true,
				msg = props.send,
				to = props.to,
			},
		}
	end,
}
