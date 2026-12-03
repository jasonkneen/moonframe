# Cutaway: video editing primitives, and an agent-first editor on them

An editor where you say what you want and an agent you already use cuts it,
modelled on [Olly](https://superolly.app) (see `design/cutaway/mockups.luau`,
variant A "Talk" picked on 2026-12-03). The point is the primitives: any
Moonframe app can put a multitrack timeline, a preview and an agent that
edits on screen, and the `sparkles` (Make it yours) lets a user change the
app itself.

## Goals

- **Primitives first.** Each piece is usable on its own by any app: the
  edit document, the timeline view, the media engine, transcripts with
  word times, the agent's edit tools. Cutaway is one app built from them.
- **One document.** Everything reads and writes the same edit document
  (below): the timeline draws it, the engine plays and exports it, an agent
  patches it through MCP, the user drags it. Nobody else keeps a copy.
- **Agents describe, Moonframe applies.** Agents send operations ("cut
  12.2–14.4 on V1, ripple"), never whole documents; each is undoable and
  shown as a change.
- **Local.** Playback, proxies, transcription and export run on the Mac.
  The agent gets the document, transcripts and stills it asks for; no video
  leaves the machine.

## The edit document

JSON, also as Luau tables. Times are **seconds** (numbers), which agents
read best; operations snap them to the sequence's frames.

```json
{
  "version": 1,
  "name": "Sourdough, 6 a.m.",
  "fps": 25, "width": 1920, "height": 1080, "sample_rate": 48000,
  "media": {
    "m1": { "path": "/Users/me/Movies/take3.mov", "name": "Kitchen · take 3",
            "duration": 102.4, "fps": 25, "width": 3840, "height": 2160,
            "video": true, "audio": true }
  },
  "tracks": [
    { "id": "CC", "kind": "caption", "name": "Captions",
      "clips": [ { "id": "c1", "start": 0.4, "duration": 1.6, "text": "So this is" } ] },
    { "id": "T1", "kind": "title", "name": "Titles",
      "clips": [ { "id": "t1", "start": 1.6, "duration": 4.4, "text": "Sourdough, 6 a.m." } ] },
    { "id": "V1", "kind": "video", "name": "Camera",
      "clips": [ { "id": "v1", "media": "m1", "start": 0, "in": 12.0, "duration": 8.2,
                   "link": "l1", "color": { "temperature": 300, "shadows": 8 } } ] },
    { "id": "A1", "kind": "audio", "name": "Voice", "gain_db": 0,
      "clips": [ { "id": "a1", "media": "m1", "start": 0, "in": 12.0, "duration": 8.2,
                   "link": "l1", "gain": [ { "at": 0, "db": 0 } ] } ] }
  ],
  "markers": [ { "id": "k1", "at": 3.0, "label": "hook", "tone": "warning" } ]
}
```

- Tracks are drawn top to bottom as listed; video tracks composite bottom
  up (V1 under V2), titles and captions over all video.
- A clip occupies `start .. start + duration` on its track; a media clip
  reads its source from `in`. Clips on one track never overlap.
- `link` ties clips that move and trim together (a take's picture and
  sound).
- `track.muted`, `track.hidden`, `track.locked`, `track.gain_db`; on clips
  `gain_db`, `gain` (points, for ducking), `fade_in`, `fade_out`, `color`
  (`temperature`, `tint`, `exposure`, `contrast`, `saturation`, `shadows`,
  `highlights`), `speed` (later).
- Unknown keys are kept, so an app can carry its own.

## Pieces

### 1. `crates/moonframe-edit`: the model (this branch)

Plain data, no GUI, no Moonframe: the document types, (de)serialization,
validation, and **operations** with undo: `insert`, `remove` (`ripple`),
`move`, `trim` (`start`/`end`, `ripple`), `split`, `set` (properties),
`add_track`, `remove_track`, `marker`. Each operation returns its inverse,
so a list of them is a change set an app can show, tick and apply (variant
D later). Tested headless.

### 2. Timeline view, `ui.tracks` (this branch)

A GPUI view in `moonframe-edit` behind its `view` feature (as
`moonframe-diagram`), hosted as `ui.tracks` in `crates/moonframe` behind a
`tracks` cargo feature, on in the starter. Draws the ruler, track headers,
clips (labels, waveforms from peaks, thumbnails later), markers and the
playhead; zooms and scrolls; and tells its owner each gesture (select,
scrub, move, trim, split) as a message. It never changes the document
itself: the mod applies operations and passes the new document back.

### 3. Media engine (parallel)

An out-of-process engine, as Matinee's (`plans/matinee.md`,
`examples/matinee/engine` on `feat/matinee`): probes media (duration,
streams), makes proxies, thumbnails and waveform peaks, plays the edit
document at the playhead into a `ui.video` frame ring with its audio, and
exports it (H.264/HEVC via VideoToolbox, AAC). Driven over a socket
provider. Its own crate (`moonframe-media`) plus a binary, behind a
`media` feature.

### 4. Transcripts with word times (parallel)

Transcribe a media file (not the mic) to words with start and end times
and speaker turns: Apple's on-device recognizer and whisper.cpp
(`-ojf`), through `moonframe-speech`'s engines. Shared per media as
`app.transcripts`, cached beside the project.

### 5. Agent edit tools (after 1)

`moonframe mcp edit`: MCP tools on the open document, as `moonframe mcp
diagrams` does: `edit_get` (document, or a summary), `edit_apply`
(operations), `edit_transcript` (words for a range), `edit_stills` (frames
for a range, as images), `edit_play` (move the playhead). Each apply shows
up live, undoable as one change. The `edit` native provider shares the
document as `app.edit` and applies the user's own operations.

### 6. Cutaway (the app)

`examples/cutaway`: layout A (Talk) from the mockups, layout B (Edit) as a
second layout; **View > Talk / Edit** switches them (⌘1, ⌘2). The chat is
`agent-chat` with the edit tools; the sparkles (`feedback`) change the app.
Later layouts: Transcript (C) and Review (D).

## Order

1. Plan, model, timeline view (`ui.tracks`), the `edit` provider with
   undo, `moonframe mcp edit`, and Cutaway's Talk and Edit layouts. (done
   on `feat/cutaway`)
2. Engine (`feat/cutaway-engine`) and transcripts (`feat/cutaway-words`),
   in parallel worktrees, against the document.
3. Preview, playback, thumbnails, waveforms and export in Cutaway; captions
   from transcripts.
4. Review and Transcript layouts (variants C and D of the mockups).
