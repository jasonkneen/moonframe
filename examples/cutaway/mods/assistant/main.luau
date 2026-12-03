-- The assistant: a chat with a coding agent (the `chat` provider, through
-- Sheprd's sheprd-acp) that edits the timeline. Each prompt carries what
-- the user is looking at: the edit's tracks and clips, the playhead and
-- the selection. The agent changes the edit with the tools of `moonframe
-- mcp edit` (edit_get, edit_apply, edit_undo), which go through the same
-- `edit` provider as a drag does, so each change is one undo.

local agent_chat = use "agent-chat"

type State = {
	chat: string?,
}

-- At most this many clips are described; the agent reads the rest with
-- edit_get.
local MOST_CLIPS = 80

local function clock(t: number): string
	return string.format("%.2f", t)
end

local function context(edit: any): string
	local doc = edit.document
	local lines = {
		"You are the editing assistant in Cutaway, a video editor. The user describes what they want; you change the edit.",
		"Change the edit only with the `edit_apply` tool of the moonframe-edit MCP server (operations: insert, remove, move, trim, split, cut_range, set, set_track, add_track, remove_track, mark, unmark, add_media, remove_media); read it whole with `edit_get` and undo with `edit_undo`.",
		"Times are seconds. Send all the operations of one request in a single edit_apply call with a short label, so the user can undo it in one step, then say in a sentence or two what you changed.",
		"",
		`Edit: "{doc.name or ""}", {clock(edit.duration or 0)} s long, {doc.fps} fps, {doc.width}x{doc.height}.`,
		`Playhead: {clock(edit.playhead or 0)} s. Selected clips: {if #(edit.selected or {}) > 0 then table.concat(edit.selected, ", ") else "none"}.`,
	}
	local count = 0
	for _, track: any in doc.tracks do
		local flags = {}
		for _, key: string in { "muted", "hidden", "locked" } do
			if track[key] then
				table.insert(flags, key)
			end
		end
		local extra = if #flags > 0 then " " .. table.concat(flags, ", ") else ""
		table.insert(lines, `Track {track.id} ({track.kind or "video"}, "{track.name or ""}"){extra}:`)
		for _, clip: any in track.clips do
			count += 1
			if count > MOST_CLIPS then
				break
			end
			local what: string = if clip.text then `"{clip.text}"` elseif clip.media then `{clip.media} from {clock(clip["in"] or 0)} s` else ""
			local link: string = if clip.link then ` link {clip.link}` else ""
			table.insert(lines, `  {clip.id} {clock(clip.start)}-{clock(clip.start + clip.duration)} {what}{link}`)
		end
	end
	if count > MOST_CLIPS then
		table.insert(lines, `({count - MOST_CLIPS} more clips: use edit_get)`)
	end
	local names = {}
	for id: string, media: any in doc.media or {} do
		local length: string = if media.duration then clock(media.duration) else "?"
		table.insert(names, `{id} = "{media.name or media.path}" ({length} s)`)
	end
	table.sort(names)
	if #names > 0 then
		table.insert(lines, "Media: " .. table.concat(names, "; "))
	end
	return table.concat(lines, "\n")
end

return mod<<State>> {
	region = "assistant",

	init = function(previous)
		return { chat = previous and previous.chat }
	end,

	update = function(state, msg)
		if type(msg) == "table" and msg.msg == "chat-started" then
			state.chat = msg.chat
		elseif type(msg) == "table" and msg.chat and not msg.msg then
			state.chat = msg.chat
		end
		return state
	end,

	view = function(state, app)
		local edit = app.edit
		return ui.column {
			grow = true,
			gap = "none",
			agent_chat {
				id = "assistant",
				chat = state.chat,
				title = "What should we make?",
				placeholder = "Tell it what you want to make…",
				context = if edit then context(edit) else nil,
				started = "chat-started",
				suggestions = {
					{ label = "Tighten the pauses", prompt = "Cut the pauses longer than half a second, keeping the captions in sync." },
					{ label = "Hook first", prompt = "Reorder so the edit opens on its strongest line, then the rest in order." },
					{ label = "Title the opening", prompt = "Put a title with the edit's name over the first shot, four seconds long." },
					{ label = "Mark the beats", prompt = "Add a marker at each change of shot, labelled with what happens there." },
				},
			},
		}
	end,
}
