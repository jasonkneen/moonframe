# Matinee: a media player on Moonframe

Status: plan, 2026-12-02. Nothing is built yet. The decisions in §6 are
confirmed.

Matinee plays your films and shows from a Jellyfin server or a network share
(SMB first). It puts them in one library with posters, "continue watching"
and "next up", and plays nearly any file without transcoding. It is a demo
app in `examples/matinee`, run as a profile. Its look is our own, made from
Moonframe's components. It does not copy any other player's design.

---

## 1. What Moonframe already gives us

- **`ui.video`** (`crates/moonframe/src/video*`, feature `video`, macOS).
  A Metal surface over the window. Its own thread reads the newest frame
  from a shared-memory ring (`moonframe-frames`), so frames never pass
  through Luau or the window's drawing. It already handles zoom, `color`
  (`rec709`, `rec2020`, `display-p3`), `extended` (EDR), and stats.
- **Process providers with an engine**: `examples/framebench` and
  `examples/lightbox` are the shape to copy. The engine runs on its own and
  writes frames to the ring. Commands and state go over a socket as JSON
  lines. `restart = "on-failure"` brings a crashed engine back.
- **`ui.image`** loads local files only, so the engine downloads artwork to
  a cache and hands Luau the paths.
- **`moonframe-store`** (SQLite) for state; the forge and usage crates
  already use the keychain for credentials.

### Gaps to fill

| Gap | Fix |
|---|---|
| The ring has only `Rgba8`, `Rgba16`, `Mono16` and `Bayer16` | **Done in Phase 0.** Add biplanar `Nv12` (8-bit) and `P010` (10-bit) formats. The shader converts YUV→RGB with BT.709/BT.2020 matrices and limited/full range. An RGBA copy of 4K frames would move about 800 MB/s for nothing. |
| The viewer shows the newest frame and has no sense of time | Phase 1: the engine paces frames against the audio clock, which is good enough. Later: the engine writes a frame's presentation time and the viewer picks the frame for the next vsync, which fixes 23.976-on-60 Hz judder. |
| No subtitle drawing | `ui.video` is a native view above the window's drawing, so **nothing Luau draws can sit over the picture**. Subtitles of every kind are drawn by the engine into the frame (libass for text too), or `ui.video` learns to stack a second RGBA ring. |
| Controls over the picture | For the same reason, Phase 0 keeps them in a bar under it. Controls that fade over the picture need a host change: a transparent GPUI layer above the video view, or controls drawn as `guides`. |
| Full screen for the player | Check the `fullscreen` window prop that exists in the types; add a toggle if it is missing. |

---

## 1b. What Infuse ships (read from its binary, 2026-12-02)

Infuse 8 for Mac is a Mac Catalyst app. Its bundled frameworks and imported
symbols show this stack:

| Job | What it uses |
|---|---|
| Demuxing | FFmpeg `libavformat` (`avformat_open_input`, `av_read_frame`), fed through a custom `avio_alloc_context` for network sources. Bitstream filters (`av_bsf_*`) repack packets; `av_dovi_alloc` handles Dolby Vision. |
| Video decoding | Native first: `VTDecompressionSession` with format descriptions built from the stream's parameter sets (`CMVideoFormatDescriptionCreateFromHEVCParameterSets`). FFmpeg `libavcodec` and `libdav1d` decode in software what the hardware can't. |
| Showing video | `AVSampleBufferDisplayLayer` with `AVSampleBufferRenderSynchronizer`. Also a Metal path with `CAMetalLayer`, `CAEDRMetadata` (HDR), MetalFX upscaling and `CVDisplayLink`. Plain `AVPlayer` handles files AVFoundation opens itself. |
| Audio | `AVSampleBufferAudioRenderer` on the same synchronizer, `AudioConverter` (native decoding), `AudioQueue`, and `swresample` for audio FFmpeg decodes. |
| Subtitles | libass, statically linked with fontconfig, plus CoreText for plain text. |
| Network shares | SMB through StratospherixLibSMB (a commercial library), NFS through `libnfs` (with server discovery), Blu-ray folders and ISOs through `libbluray` and `libudfread`. |
| Library | SQLite tables keyed by TMDB, TVDB and IMDb ids, plus tables for Emby/Jellyfin, Plex and Trakt. |

**What we take:** FFmpeg only to read containers (MKV and the rest).
Apple's frameworks decode whatever they can (VideoToolbox, AudioToolbox),
and FFmpeg decodes the rest. libass draws styled subtitles, and libnfs
reads NFS. Infuse draws through `AVSampleBufferDisplayLayer` in its own
process. That layer can't be hosted across processes without private API,
so our engine hands frames to `ui.video` instead (§2).

---

## 2. Architecture

```
examples/matinee/           Luau app: mods, components, style
  mods/home                 rows: Continue, Next up, Recently added, per library
  mods/browse               poster grid, filters, search
  mods/detail               backdrop, overview, seasons/episodes, versions, tracks
  mods/player               ui.video + auto-hiding controls, track menus, subs
  mods/sources              add/edit Jellyfin servers and shares, discovery
  providers/engine          process provider → matinee-engine
crates/moonframe-media/     matinee-engine binary (Rust)
  source/jellyfin           HTTP API client
  source/smb                SMB2/3 client + ffmpeg custom AVIO (read/seek)
  source/local              folders, also WebDAV later
  library                   SQLite index, filename parser, NFO, TMDB (optional)
  artwork                   download/resize cache, frame-grab thumbnails
  player                    FFmpeg demux/decode (VideoToolbox) → ring, CoreAudio
```

**Why a separate engine process?** FFmpeg crashes, LGPL dynamic linking and
a large dependency stay out of the app binary, as the memory note on niche
features asks. The engine also runs and tests without the window, as
framebench's does.

### Playback engine ("native first, FFmpeg for the rest")

- **Demuxing:** FFmpeg `libavformat`, so MKV, MP4, TS, AVI and M2TS all
  open the same way. Network sources (SMB, NFS, Jellyfin over HTTP) are
  fed through a custom AVIO with read and seek. `av_bsf` turns packets
  into what VideoToolbox expects.
- **Video:** a `VTDecompressionSession` decodes H.264, HEVC (including
  10-bit and HDR), ProRes, and AV1 on M3 and later. FFmpeg `libavcodec`
  and dav1d decode in software what the hardware can't: AV1 on M1/M2,
  MPEG-2, VC-1, VP9 where hardware is missing.
- **Audio:** `AudioConverter` decodes AAC, AC-3, E-AC-3, ALAC, FLAC, MP3
  and Opus. FFmpeg decodes DTS, TrueHD and the rest, and `swresample`
  converts them. Output goes through `AVSampleBufferAudioRenderer` on an
  `AVSampleBufferRenderSynchronizer`. The synchronizer's clock is the
  master clock, and video frames are released against it.
- **To the window:**
  - Phase 0 copies each decoded `CVPixelBuffer` (NV12 or P010) into a ring
    slot, tagged with its presentation time.
  - Phase 4 hands over the frame's IOSurface itself (a mach port over the
    socket), so there is no copy. The engine keeps a small pool of
    surfaces, and the window says when it is done with one.
- **Crash isolation:** the engine is a process provider with
  `restart = "on-failure"`. If FFmpeg crashes, the window stays up, says
  so, and resumes at the last reported position.
- **Commands:** `open {url, start}`, `play`, `pause`, `seek {t}`,
  `audio {track}`, `subs {track|off}`, `rate`, `volume`, `stop`. It
  publishes `state`, `position` (`publish = "latest"`), `tracks`,
  `chapters`, `cues` and `ended`.
- **HDR:** HDR10 and HLG map to `color = "rec2020"` plus
  `extended = true`. With Dolby Vision, play the HDR10 base layer when
  there is one and say so in the UI. Profile 5 is out of scope for now.
- **Subtitles:**
  - Plain text (SRT, WebVTT, mov_text) and ASS/SSA go through libass.
    PGS and VobSub are bitmaps.
  - The engine blends them into the frame, since it copies frames anyway
    until Phase 4. Luau can't draw over `ui.video` (see the gaps table).
    A second RGBA ring that `ui.video` stacks is the cleaner way later.

### Sources

**Jellyfin**
- Find servers with the UDP broadcast on port 7359, or by URL. Sign in with
  a password or **Quick Connect**, and keep the token in the keychain.
- Views, items, `Shows/NextUp`, `UserItems/Resume`, and images resized
  server-side (`maxWidth`) into the artwork cache.
- Always direct play (`/Videos/{id}/stream?static=true`), since the engine
  decodes everything. Transcoding (HLS) is only for a bandwidth cap.
- Report `Sessions/Playing`, `Progress` (every 10 s) and `Stopped`, so
  resume points and watched status sync with other clients.
- Extras that come almost free: trickplay tiles (10.9+) for the scrub
  preview, and media segments for "Skip intro".

**SMB and NFS shares** (plus local folders, then WebDAV)
- Discover with Bonjour `_smb._tcp`. Credentials go in the keychain.
- **Read from the share without mounting**: an SMB2/3 client (evaluate
  the pure-Rust `smb` crate against `libsmb2`; Infuse pays for a
  commercial library) and `libnfs` for NFS, as Infuse uses. Both feed
  FFmpeg through the custom AVIO. Mounting with `mount_smbfs` is the
  fallback if the SMB client falls short.
- Indexing: walk the share, parse names (`Title (2019).mkv`,
  `Show/Season 01/S01E02`), read `.nfo` sidecars, `poster.jpg` and
  `fanart.jpg`. **TMDB** metadata only when the user gives an API key.
  Without one, the engine grabs a frame at 10 % as the thumbnail.
- Watch state for shares stays local, in SQLite.

### UI notes

- Home: a hero backdrop, then horizontal rows of poster cards. Browse: a
  grid. Detail: a backdrop, title logo, seasons and episodes.
- Player: `ui.video` fills the window, and controls fade after 3 s (once
  the host can draw over the video; until then, a bar under it).
  - Keys: a click plays or pauses (mod keys never take Space, which types
    text), ←/→ skip 10 s, ↑/↓ change volume, `f` for
    full screen, `s` for subtitles, `a` for audio.
  - Scrub with trackpad swipe or drag, with a trickplay preview.
  - "Next episode" card near the end.
- Pick existing components first (`moonframe-components` skill), then
  sketch variants (`moonframe-mockups`) before building screens.

---

## 3. Demo and test setup

- **Demo mode with no server**: a built-in local source pointing at
  Blender's open movies (Big Buck Bunny, Sintel, Tears of Steel, all
  CC-BY). They are downloaded on first run and never committed. Tears of
  Steel also has a 4K HDR master, to test HDR.
- **Docker test bed**: `jellyfin/jellyfin` plus a Samba container serving
  the same folder. A `just matinee-testbed` recipe starts both, so agents
  can run end-to-end tests the way Chorus does against Tuwunel.
- Engine tests run without the window: decode a clip, assert frame count,
  pts and A/V drift, and seek accuracy.

---

## 4. Phases

### Phase 0 results (2026-12-02, Apple Silicon, `examples/matinee`)

- **Go.** A 30 s test MKV with 4K HEVC 10-bit video tagged HDR10 (PQ,
  BT.2020) and 5.1 E-AC-3 sound plays in the real window:
  - VideoToolbox decodes it and the engine writes P010.
  - `ui.video`'s own stats report 24.0 i/s shown, 0 dropped.
  - The engine takes about 3 % CPU, with 320 MB resident, of which 100 MB
    is the four-slot ring.
- A 1080p H.264 MKV with AAC sound plays as NV12 in the same way.
- The colours of the frames in the ring are right: `grab` turns them into
  RGB with the shader's sums.
- The clock waits for the first frame after an open or a seek, so playback
  starts without late frames.
- **Not done yet:**
  - Sound is decoded by FFmpeg, not AudioConverter, and played through
    cpal rather than an `AVSampleBufferAudioRenderer`.
  - No IOSurface hand-over, and no frame pick against vsync.
  - A/V drift was not measured beyond positions that track the clock.
- **Found:**
  - Nothing can be drawn over `ui.video`, which changes subtitles and
    controls (see the gaps table).
  - A window capture (`MOONFRAME_CAPTURE`) can't see the video layer.


0. **Spike (go/no-go)**: the engine plays a local 4K HEVC 10-bit MKV
   (FFmpeg demux, VideoToolbox decode) through a new `P010` ring into
   `ui.video`, with audio on the render synchronizer. Measure CPU,
   dropped frames and A/V drift on Apple Silicon with framebench's stats.
1. **Player**: seek, pause, track menus, text subtitles, resume, HDR,
   full screen, keys. **Done 2026-12-02:**
   - The audio and subtitles panel sits beside the picture.
   - Subtitles are drawn by the engine: libass for text and ASS, blended
     as they are for PGS, VobSub and DVB, with HDR paper white.
   - Resume, mute, volume keys, and a new `toggle-fullscreen` command.
   - Still to do: native audio decoding (AudioConverter) and faster
     seeks (skip non-reference frames on the way to the seek's point).
2. **Jellyfin**: sign-in, home rows, browse, detail, direct play, progress
   sync. **Done 2026-12-02, against Jellyfin 12.4 in Docker:**
   - Sign-in with a password, Quick Connect, or a server found on the
     network.
   - Home rows, shelves, and a title's page with seasons and episodes.
   - Direct play from the server, with progress, pause and stop reported
     back.
   - The token stays in the keychain, read by the library and the engine.
   - Still to do: trickplay, skip intro, playing the next episode by
     itself, and transcoding under a bandwidth cap.
3. **Shares**: SMB without mounting, local folders, indexing, artwork,
   optional TMDB.
4. **Polish**: trickplay, skip intro, next-episode autoplay, discovery,
   bitmap subtitles, IOSurface zero-copy, vsync-aware frame pick.
5. **Ship**: a standalone cask like the other apps, an LGPL-only FFmpeg
   build bundled as dylibs, and a check on bundle size.

## 5. Risks

- FFmpeg build and licensing in CI and in the cask (LGPL, no GPL parts;
  libass is ISC, libnfs and libsmb2 are LGPL, dav1d is BSD).
- Two native decode paths plus a software one, so testing needs a codec
  matrix: one sample clip per codec and container.
- `ui.video` is macOS-only (Metal). On Linux the app would browse but not
  play.
- How mature pure-Rust SMB is: spike it early, with the fallback ready.
- Pacing judder until the vsync-aware frame pick lands.

## 6. Decided

1. **Native first, and MKV must play:** FFmpeg reads the containers, Apple's
   frameworks decode what they can, and FFmpeg decodes the rest, as Infuse
   does.
2. **The engine runs out of the app**, as a process provider, so an FFmpeg
   crash never takes the window down.
3. **TMDB only with a key the user brings.**
4. **The name is Matinee.**
