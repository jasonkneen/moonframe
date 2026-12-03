-- What the `edit` provider publishes, as `app.edit`, and the messages it
-- takes (crates/moonframe-edits).

export type Step = {
	label: string,
	-- "you", or the agent that made it.
	by: string,
}

export type Published = {
	-- The edit, as `ui.tracks`'s `document` takes it.
	document: any,
	revision: number,
	path: string?,
	dirty: boolean,
	can_undo: boolean,
	can_redo: boolean,
	undo_label: string?,
	redo_label: string?,
	history: { Step },
	duration: number,
	error: string?,
	error_seq: number,
	playhead: number,
	selected: { string },
}

export type Message = {
	apply: any?,
	label: string?,
	by: string?,
	undo: boolean?,
	redo: boolean?,
	seek: number?,
	select: { string }?,
	new: { name: string?, fps: number?, width: number?, height: number? }?,
	load: any?,
	open: string?,
	save: (boolean | string)?,
}
