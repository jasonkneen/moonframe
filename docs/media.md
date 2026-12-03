# Media: preview and export an edit

The `media` provider plays an edit document (`crates/moonframe-edit`, the
format is in `plans/cutaway.md`) into a `ui.video` with its sound, and
exports it to an .mp4. It also learns what each file holds and makes its
thumbnails and waveform. An app writes no video code: it sends the document
and shows what `app.media` says. macOS first, behind the `media` feature
(the starter has it; a library app adds `features = ["media", "video"]`).

## How the parts fit

```text
mod ── { open = document } ──► media provider ── stdin ──► engine
app.media ◄── publish ─────────  (relay)  ◄──── stdout ───  (FFmpeg, VideoToolbox, CoreAudio)
ui.video { source = app.media.ring } ◄──────── frame ring ── engine
```

- The engine (`crates/moonframe-media/engine`) is a program of its own that
  links FFmpeg, so the app never does and a decoder that crashes never takes
  the window with it. It reads files with FFmpeg, decodes with VideoToolbox
  for heavy streams (HEVC, ProRes, past HD) and FFmpeg's own decoder on
  every core for the rest (quicker to scrub), plays sound through CoreAudio,
  and encodes with VideoToolbox.
- The `media` provider starts it and relays. In a checkout of Moonframe it
  builds the engine from source the first time (`app.media.state` is
  `"building"` meanwhile; it needs `brew install ffmpeg pkg-config`). A
  bundle carries it with `PAYLOAD=DIR just bundle-app`, or it is found beside
  the app, on the `PATH`, or at `MOONFRAME_MEDIA_ENGINE`.
- If the engine stops it starts again, and is handed the last document
  opened. Other messages sent while it is down are dropped, as for any link.

An app declares the provider:

```toml
# providers/media/provider.toml
kind    = "native"
# While playing, the playhead moves 20 times a second: only the newest matters.
publish = "latest"
```

and shows the preview:

```lua
ui.video { source = app.media and app.media.ring or "", color = "rec709" }
```

## Messages

| Message | What it does |
| --- | --- |
| `{ open = document }` | Plays this document from where the playhead is; send it again after each edit. Learns about its files. |
| `"close"` | No document. |
| `"play"`, `"pause"`, `"toggle"` | At the end, play starts again from 0 (or the loop's start). |
| `{ seek = t }`, `{ scrub = t }` | Moves the playhead; paused, the frame there is drawn. Of several waiting, only the last is done. |
| `{ loop = { from = a, to = b } }`, `{ loop = false }` | Plays `a .. b` over and over. |
| `{ volume = 0.8 }` | 0 to 1. |
| `{ preview = 1920 }` | The preview's longer side in pixels (1280 by default). |
| `{ probe = path }` or `{ probe = { path, ... } }` | Learns about files not in the document, for an import. |
| `{ refresh = path }` | Learns about a file again: it changed. |
| `{ peaks = { path, rate, from, to } }` | Replies to the mod that asked with `{ peaks = { path, rate, from, values } }`: the waveform over `from .. to` seconds, at most `rate` a second (100), at most 8,000 values. |
| `{ export = { path, codec, width, height, bitrate } }` | Writes an .mp4: `codec` is `"h264"` (default) or `"hevc"`, the size the document's unless given. |
| `{ export = false }` | Cancels the export; nothing is left. |

## `app.media`

```lua
{
  ready = true,              -- false while the engine builds or failed
  state = "building",        -- only when not ready: "building" or "failed"
  error = nil,               -- what went wrong, if something did
  ring = "moonframe-media-4242", color = "rec709",
  open = true,               -- a document is open
  playing = false,
  playhead = 12.48,          -- seconds
  duration = 63.2, fps = 25, -- the document's
  loop = { from = 2, to = 4 },
  volume = 1,
  preview = { width = 1280, height = 720, written = 312, skipped = 0 },
  files = {
    ["/Users/me/Movies/take3.mov"] = {
      pending = false,       -- true until thumbs and peaks are made
      duration = 102.4, fps = 25, width = 3840, height = 2160,
      video = true, audio = true,
      video_codec = "hevc", audio_codec = "aac", sample_rate = 48000, channels = 2,
      thumbs = { every = 2.0, width = 192, height = 108, files = { "/…/thumb-00.png", ... } },
      peaks = { rate = 100, count = 10240, file = "/…/peaks.json" },
      error = nil,
    },
  },
  export = { path = "/…/cut.mp4", state = "running", progress = 0.42, seconds = 3.1, error = nil },
}
```

- `files` is keyed by path, and its `duration`, `fps`, `width`, `height`,
  `video` and `audio` are `moonframe_edit::Media`'s keys: copy them into
  `document.media[id]`.
- The thumbnail for `t` seconds into a file is `files[floor(t / every) + 1]`
  in Luau. They are PNGs in the user's caches, for `ui.image`.
- `peaks.file` is JSON, `{ "rate": 100, "peaks": [0.12, ...] }`, each the
  loudest sample of its hundredth of a second, 0 to 1. Ask with `peaks` for
  values in Luau.
- `export.state` is `"running"`, `"done"`, `"failed"` or `"cancelled"`.

## What plays

- Video tracks composite bottom up: the last video track listed is at the
  bottom (V1 under V2). Each picture fits the frame whole, centred. Hidden
  tracks show nothing. A clip's `fade_in` and `fade_out` fade it.
- Audio tracks sound; muted ones don't. A clip's level is its track's
  `gain_db` plus its own `gain_db` plus its `gain` points (clip-relative
  seconds, in dB, a straight line between two), with its fades.
- Video tracks carry no sound: a take's sound is its linked clip on an audio
  track.
- Not yet: titles and captions, `color`, `speed`, rotation metadata, proxies.

## Trying it

```sh
just media-engine                      # build it (needs FFmpeg)
just test-media                        # its tests, on files ffmpeg makes
crates/moonframe-media/engine/target/release/moonframe-media-engine probe FILE
crates/moonframe-media/engine/target/release/moonframe-media-engine export DOC.json OUT.mp4 [hevc]
crates/moonframe-media/engine/target/release/moonframe-media-engine play DOC.json
```

`MOONFRAME_MEDIA_SILENT=1` plays without the speakers (at their pace), and
`MOONFRAME_MEDIA_DECODE=hardware` or `software` picks the decoder.
`MOONFRAME_CAPTURE` can't see the preview (it is a native layer): read the
ring, as `crates/moonframe-media/engine/tests/engine.rs` does.
