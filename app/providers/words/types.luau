-- What this provider publishes, as `app.words` (`just provider-types`
-- copies it into types/moonframe.d.luau). published.json is an example the
-- check holds it to.

-- A word and when it is said, in seconds of its file.
export type Word = {
	-- With the punctuation that follows it ("morning,").
	text: string,
	start: number,
	["end"]: number,
	-- How sure the engine is, from 0 to 1.
	confidence: number?,
	-- Who says it, when the engine tells speakers apart.
	speaker: string?,
	-- Another speaker talks after this word.
	turn: boolean?,
}

-- Words up to a full stop, a pause of 1.5 s or another speaker.
export type Sentence = {
	text: string,
	start: number,
	["end"]: number,
	-- Its first and last words, as indexes of `words`.
	first: number,
	last: number,
	-- Counts up from 1 at each change of speaker.
	turn: number,
	speaker: string?,
}

-- How one file asked for stands, by its path. What it says goes only to
-- the mods that asked (`Answer`).
export type Media = {
	path: string,
	-- "extracting" is reading the sound out of the file.
	state: "queued" | "extracting" | "transcribing" | "done" | "failed",
	engine: string,
	-- From 0 to 1 while transcribing, when the engine says.
	progress: number?,
	error: string?,
	-- Once done: its language when asked for one, how long its sound is
	-- and how many words it has.
	language: string?,
	duration: number?,
	count: number?,
}

-- What a mod that asked gets in its `update`: the file's words, or why not.
export type Answer = {
	reply: any,
	action: "transcribe",
	ok: boolean,
	path: string?,
	engine: string?,
	count: number?,
	language: string?,
	duration: number?,
	text: string?,
	words: { Word }?,
	sentences: { Sentence }?,
	-- The cache file holding the transcript as JSON.
	file: string?,
	-- Answered from before, without hearing it again.
	cached: boolean?,
	error: string?,
	cancelled: boolean?,
}

export type Engine = {
	name: string,
	title: string,
	kind: "apple" | "command" | "remote" | "host",
	remote: boolean,
	-- Ready to hear a file now.
	ready: boolean,
	reason: string?,
}

export type Published = {
	-- Some engine in `prefer` is ready; `reason` says why not otherwise.
	available: boolean,
	reason: string?,
	-- The engine a file that names none is heard by.
	engine: string?,
	engines: { Engine },
	-- The files waiting or being heard, and the last 64 done or failed.
	media: { [string]: Media },
}

-- `transcribe` (a path, or the request) hears a file; `cancel` stops what
-- was asked with that `id` (or for that path); `forget` drops a path from
-- `media`.
export type Message = {
	transcribe: string | {
		path: string,
		id: any?,
		engine: string?,
		language: string?,
		fresh: boolean?,
	},
} | { cancel: any } | { forget: string }
