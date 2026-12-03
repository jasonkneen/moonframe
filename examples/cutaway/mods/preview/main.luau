-- The preview: the frame at the playhead. Until the media engine draws the
-- picture (plans/cutaway.md, step 3) it shows what is there: the top
-- visible shot, the title and the caption over it, so an edit can be read
-- and checked by its words.

local icon_button = use "icon-button"

type State = {}

-- The clip of each kind under `at`: the topmost visible video, a title,
-- a caption.
local function under(doc: any, at: number): (any?, any?, any?)
	local video, title, caption = nil, nil, nil
	for _, track in doc.tracks do
		if not track.hidden then
			for _, clip in track.clips do
				if clip.start <= at and at < clip.start + clip.duration then
					if track.kind == "video" and video == nil then
						video = clip
					elseif track.kind == "title" and title == nil then
						title = clip
					elseif track.kind == "caption" and caption == nil then
						caption = clip
					end
				end
			end
		end
	end
	return video, title, caption
end

local function name_of(doc: any, clip: any): string
	if clip.name then
		return clip.name
	end
	local media = clip.media and doc.media and doc.media[clip.media]
	return (media and (media.name or media.path)) or clip.id
end

local function clock(t: number): string
	return string.format("%d:%05.2f", math.floor(t / 60), t % 60)
end

return mod<<State>> {
	region = "preview",

	init = function()
		return {}
	end,

	update = function(state)
		return state
	end,

	view = function(_, app)
		local edit = app.edit
		if not edit then
			return ui.column { grow = true }
		end
		local doc = edit.document
		local at = edit.playhead or 0
		local video, title, caption = under(doc, at)
		local frame = ui.column {
			grow = true,
			justify = "center",
			align = "center",
			class = "frame",
			video and ui.column {
				align = "center",
				gap = "small",
				ui.icon { "film", class = "frame-icon" },
				ui.text { name_of(doc, video), class = "frame-shot" },
				ui.text { string.format("source %s", clock((video["in"] or 0) + at - video.start)), class = "frame-detail" },
			} or ui.text { if #doc.tracks == 0 then "No tracks" else "Black", class = "frame-detail" },
			title and ui.row { float = { at = "top", inset = 28 }, hug = true, class = "frame-title", ui.text { title.text or "", class = "frame-title-text" } } or nil,
			caption and ui.row { float = { at = "bottom", inset = 24 }, hug = true, class = "frame-caption", ui.text { caption.text or "", class = "frame-caption-text" } } or nil,
		}
		return ui.column {
			grow = true,
			gap = "small",
			padding = "normal",
			ui.row {
				gap = "small",
				align = "center",
				ui.text { "PREVIEW", size = "small", tone = "muted" },
				ui.spacer(),
				ui.text { string.format("%d×%d · %s fps", doc.width or 1920, doc.height or 1080, tostring(doc.fps or 25)), size = "small", tone = "muted" },
			},
			frame,
			ui.row {
				gap = "small",
				align = "center",
				ui.text { `{clock(at)} / {clock(edit.duration or 0)}`, class = "timecode" },
				ui.spacer(),
				icon_button { icon = "skip-back", tooltip = "Previous edit", size = "small", msg = { seek_edit = "previous" }, to = "provider:edit" },
				icon_button { icon = "play", tooltip = "Playback comes with the media engine", size = "small", variant = "solid", disabled = true },
				icon_button { icon = "skip-forward", tooltip = "Next edit", size = "small", msg = { seek_edit = "next" }, to = "provider:edit" },
				ui.spacer(),
				ui.text { (video and name_of(doc, video)) or "", size = "small", tone = "muted", truncate = true },
			},
		}
	end,
}
