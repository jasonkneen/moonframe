-- The shots under the Talk layout's preview: each clip of the bottom video
-- track (the camera), in order. A click goes to it and chooses it.

type State = {}

local function camera(doc: any): any?
	local found = nil
	for _, track in doc.tracks do
		if track.kind == "video" then
			found = track
		end
	end
	return found
end

return mod<<State>> {
	region = "shots",

	init = function()
		return {}
	end,

	update = function(state, msg)
		if type(msg) == "table" and msg.shot then
			return state, {
				send "provider:edit" { seek = msg.start },
				send "provider:edit" { select = { msg.shot } },
			}
		end
		return state
	end,

	view = function(_, app)
		local edit = app.edit
		local cards: { any } = {}
		local track = if edit then camera(edit.document) else nil
		if edit and track then
			local at = edit.playhead or 0
			for n, clip in track.clips do
				local media = clip.media and edit.document.media and edit.document.media[clip.media]
				local current = clip.start <= at and at < clip.start + clip.duration
				table.insert(cards, ui.column {
					width = 150,
					gap = "small",
					msg = { shot = clip.id, start = clip.start },
					class = if current then "shot shot-current" else "shot",
					ui.column { height = 56, class = "shot-frame", justify = "center", align = "center", ui.icon { "film", tone = "muted" } },
					ui.row {
						gap = "small",
						ui.text { string.format("%02d", n), class = "timecode" },
						ui.text { clip.name or (media and media.name) or clip.id, size = "small", truncate = true },
					},
				})
			end
		end
		if #cards == 0 then
			return ui.row { grow = true, padding = "normal", ui.text { "Shots on the camera track show here.", tone = "muted", size = "small" } }
		end
		return ui.column {
			grow = true,
			gap = "small",
			padding = "normal",
			ui.row { gap = "small", align = "center", ui.text { "Shots", weight = "semibold" }, ui.badge(tostring(#cards)) },
			ui.row { gap = "small", scroll = "x", table.unpack(cards) },
		}
	end,
}
