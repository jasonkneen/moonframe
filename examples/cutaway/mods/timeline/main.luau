-- The timeline: `ui.tracks` over the `edit` provider's document. The view
-- never changes the edit; each gesture comes here as operations, which go
-- to the provider as one undoable step. The playhead and the selection
-- live in the provider too, so the preview and the assistant see them.

local segmented = use "segmented"
local icon_button = use "icon-button"

type Tool = "select" | "blade"

type State = {
	tool: Tool,
	snap: boolean,
	-- Pixels per second, as the view last said.
	pps: number,
	-- A camera request for the view, asked again with each new seq.
	camera: { seq: number, fit: boolean?, zoom: number? }?,
	seq: number,
}

local function apply(ops: { any }, label: string): { any }
	return { send "provider:edit" { apply = ops, label = label } }
end

local function toolbar(state: State, edit: any)
	local playhead = (edit and edit.playhead) or 0
	local fps = (edit and edit.document and edit.document.fps) or 25
	local frames = math.floor(playhead * fps + 0.5)
	local per = math.max(1, math.floor(fps + 0.5))
	local secs = math.floor(frames / per)
	local timecode = string.format("%02d:%02d:%02d:%02d", secs // 3600, (secs // 60) % 60, secs % 60, frames % per)
	local chosen = edit and edit.selected and #edit.selected > 0
	return ui.row {
		gap = "small",
		align = "center",
		padding = "small",
		class = "timeline-toolbar",
		segmented {
			small = true,
			selected = state.tool,
			event = "tool",
			options = {
				{ id = "select", icon = "mouse-pointer-2", tooltip = "Select (A)" },
				{ id = "blade", icon = "scissors", tooltip = "Blade (B)" },
			},
		},
		icon_button { icon = "split", tooltip = "Split at playhead (S)", size = "small", msg = "split" },
		icon_button { icon = "trash-2", tooltip = "Delete, closing the gap (⇧⌫)", size = "small", disabled = not chosen, msg = "delete" },
		icon_button { icon = "magnet", tooltip = "Snapping", size = "small", active = state.snap, msg = "snap" },
		icon_button { icon = "flag", tooltip = "Marker at the playhead (M)", size = "small", msg = "mark" },
		ui.spacer(),
		icon_button { icon = "zoom-out", tooltip = "Zoom out", size = "small", msg = "zoom-out" },
		icon_button { icon = "zoom-in", tooltip = "Zoom in", size = "small", msg = "zoom-in" },
		icon_button { icon = "maximize-2", tooltip = "Fit the edit (⌘0)", size = "small", msg = "fit" },
		ui.text { timecode, class = "timecode" },
	}
end

return mod<<State>> {
	region = "timeline",

	init = function(previous)
		local state: State = previous or { tool = "select", snap = true, pps = 60, seq = 0, camera = nil }
		state.camera = nil
		return state
	end,

	update = function(state, msg)
		if type(msg) == "table" then
			if msg.edit then
				return state, apply(msg.edit.ops, msg.edit.label)
			elseif msg.selected then
				return state, { send "provider:edit" { select = msg.selected } }
			elseif msg.seek then
				return state, { send "provider:edit" { seek = msg.seek } }
			elseif msg.tool == "select" or msg.tool == "blade" then
				state.tool = msg.tool
			elseif msg.zoom then
				state.pps = msg.zoom
			end
			return state
		end
		if msg == "snap" then
			state.snap = not state.snap
		elseif msg == "fit" then
			state.seq += 1
			state.camera = { seq = state.seq, fit = true }
		elseif msg == "zoom-in" or msg == "zoom-out" then
			state.seq += 1
			state.pps = state.pps * (if msg == "zoom-in" then 1.5 else 1 / 1.5)
			state.camera = { seq = state.seq, zoom = state.pps }
		elseif msg == "split" then
			return state, { send "provider:edit" { split_playhead = true } }
		elseif msg == "delete" then
			return state, { send "provider:edit" { delete_selected = true, ripple = true } }
		elseif msg == "mark" then
			return state, { send "provider:edit" { mark_playhead = "" } }
		end
		return state
	end,

	view = function(state, app)
		local edit = app.edit
		if not edit then
			return ui.column { grow = true, justify = "center", align = "center", ui.text { "Opening the edit…", tone = "muted" } }
		end
		return ui.column {
			grow = true,
			gap = "none",
			toolbar(state, edit),
			ui.tracks {
				id = "main",
				document = edit.document,
				playhead = edit.playhead,
				selected = edit.selected,
				tool = state.tool,
				snap = state.snap,
				camera = state.camera,
				peaks = app.media and app.media.peaks,
			},
		}
	end,
}
