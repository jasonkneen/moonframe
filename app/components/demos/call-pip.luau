-- Floating 1-to-1 call PiP: toggle mute, camera, and hang up / rejoin.
local call_pip = use "call-pip"

type State = { active: boolean, muted: boolean, camera: boolean }

return mod<<State>> {
	init = function(previous)
		return previous or { active = true, muted = false, camera = true }
	end,

	update = function(state, msg)
		if msg == "mute" then
			state.muted = not state.muted
		elseif msg == "camera" then
			state.camera = not state.camera
		elseif msg == "end" then
			state.active = false
		elseif msg == "rejoin" then
			state.active = true
		end
	end,

	view = function(state)
		if not state.active then
			return ui.button { "Start 1-to-1 video call", icon = "video", small = true, msg = "rejoin" }
		end
		return call_pip {
			name = "Ana Souza",
			color = "#3b82f6",
			kind = "video",
			seconds = 142,
			muted = state.muted,
			camera = state.camera,
			toggle_mute = "mute",
			toggle_camera = "camera",
			hangup = "end",
		}
	end,
}
