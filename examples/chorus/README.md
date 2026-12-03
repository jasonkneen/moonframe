# chorus

**Chorus**, a [Moonframe](../..) team-chat demo app blending the best of
Discord, Slack, and Microsoft Teams — built on all 8 `chat-ui-*` component
packs with an instant, interactive **Demo Mode** and a swappable backend
provider boundary.

## What's inside

- **Workspace Rail (`workspace-rail`):** Multi-workspace switcher (`Moonframe HQ`,
  `Open Source`), a collapsible workspace folder (`Side Projects`), `+` to create
  a demo workspace, and bottom shortcuts for Activity, Browse Channels, and Voice
  Stage.
- **Navigation & Presence (`channel-row`, `dm-row`, `voice-channel-item`,
  `huddle-bar`, `self-dock`, `status-editor`, `people-picker`):** Starred, public,
  private, announcement, and forum channels; live voice channels with nested
  speaking participants; 1-on-1 & group DMs with presence dots; a docked Huddle
  Bar; and a Self Dock with interactive Status Editor popover.
- **Rich Message Feed & Composer (`channel-header`, `date-divider`, `message-row`,
  `message-actions`, `reaction-bar`, `thread-summary`, `system-message`,
  `typing-indicator`, `jump-to-present`, `chat-composer`):** Markdown messages,
  inline editing, emoji reaction picker, `@`/`#`/`:`/`/` autocomplete (including
  `/poll`, `/shrug`, `/huddle`), attachments, and formatting toolbar.
- **Rich Media & Interactive Cards (`embed-card`, `poll-card`, `audio-clip`,
  `media-grid`, `mention-chip`):** Link/CI embeds, live-voting polls, scrubbable
  voice notes with speed control and expandable transcripts, adaptive media grids
  with click-to-reveal spoilers & lightbox, and clickable `@user`/`#channel` chips.
- **Drawers & Exploration (`thread-panel`, `member-list`, `profile-card`,
  `channel-details`, `activity-feed`, `search-results`, `channel-browser`):**
  Slide-in Threads, role-grouped Members with floating Profile Cards, Channel
  Details (`About`/`Pinned`/`Files`/`Members`), Activity Inbox, Global Search
  with filter tokens, and Channel Browser.
- **Voice Huddle & Call Stage (`call-stage`):** Spotlight & Grid layouts, live
  screen-share preview card, speaking rings, mute/camera/screen-share/hand-raise
  controls, and inline Call Chat & Participants side panels.
- **Demo Mode (`DEMO MODE · Live Sim ▾`):** Opens pre-populated right away, with
  one-click live event simulation (typing + incoming reply, `@mention` ping,
  team huddle), showcase view jumps, Demo Mode pause/resume, and full reset.

## Run it

```sh
moonframe app link examples/chorus   # from the repository
moonframe --profile chorus
just bundle-app chorus               # target/bundle/Chorus.app
```

## Connecting to ONCE Campfire (`basecamp/once-campfire`)

Chorus ships with a built-in, pure-stdlib adapter for any unmodified
[basecamp/once-campfire](https://github.com/basecamp/once-campfire) server:

- **From the UI:** Click **DEMO MODE · Live Sim ▾** (or **File → Connect to
  ONCE Campfire…**) and enter your server URL + email/password (or a signed
  `session_token` cookie).
- **Via environment variables (auto-connect on launch):**
  ```sh
  CHORUS_CAMPFIRE_URL="https://chat.example.com" \
  CHORUS_CAMPFIRE_EMAIL="you@example.com" \
  CHORUS_CAMPFIRE_PASSWORD="..." \
  moonframe --profile chorus
  ```
  (Or set `CHORUS_CAMPFIRE_COOKIE` instead of email/password.)

The adapter authenticates over Campfire's session cookie protocol (`POST /session`),
loads members from `/autocompletable/users.json`, parses rooms/messages/boosts
and search results from Campfire's Hotwire HTML, and maintains a live RFC 6455
ActionCable WebSocket (`/cable`) for `RoomMessagesChannel`,
`TypingNotificationsChannel`, `PresenceChannel`, `UnreadRoomsChannel`, and
`ReadRoomsChannel`. Features Campfire doesn't have (threads, voice huddles,
polls, pins) are automatically hidden while connected.

## Matrix, Zulip and other servers

Beyond Campfire, chat servers plug in as backends: Moonframe providers named
`chorus-<id>` that speak one JSON-lines protocol. Chorus finds them on its
own, so adding a server needs no change to Chorus. [BACKENDS.md](BACKENDS.md)
is the guide to writing one; two ship here:

- **Matrix** (`providers/chorus-matrix`): matrix.org or any homeserver
  (Synapse, Tuwunel, Continuwuity…), signed in as a new device named
  “Chorus”, end-to-end encrypted. It runs `chorus-matrix`, a Rust program on
  [matrix-rust-sdk](https://github.com/matrix-org/matrix-rust-sdk) in
  [`matrix/`](matrix), built with cargo into `~/.cache/moonframe/chorus-matrix`
  at the first sign-in (a few minutes, once; `CHORUS_MATRIX_BIN` runs a
  build of your own). A recovery key (Element: Settings › Encryption)
  unlocks messages sent before Chorus signed in, from the sign-in form or
  later from the **MATRIX ▾** menu.
- **Zulip** (`providers/chorus-zulip`): any Zulip server or Zulip Cloud, in
  standard-library Python. Streams show as channels, each topic as a thread
  (general chat stays in the channel), direct messages as DMs. Sign in with
  a password, or an API key from Zulip's Personal settings.

Connect from **DEMO MODE · Live Sim ▾** or **File → Connect a Chat
Server…**. Chorus signs in again to the last server used at the next launch.
For both, messages, edits, deletions, reactions, threads, typing, read
markers, new rooms and new direct chats go both ways; search covers the
messages loaded so far; files, voice and calls are not wired up yet. Each
keeps its session under `~/.local/share/moonframe/chorus/<id>` (mode `0600`
files); passwords are never written.

Tests: `python3 -B providers/chorus/test_plugins.py` (Chorus's side),
`python3 -B providers/chorus-zulip/test_zulip.py`, and
`cargo test --manifest-path matrix/Cargo.toml`.

## Connecting to IRC

Chorus also speaks IRC, to any network, with a pure-stdlib client:

- **From the UI:** **File → Connect to IRC…** (or the backend pill in the title
  bar). Pick a network (Libera.Chat, IRCnet, OFTC, EFnet, QuakeNet, Undernet,
  DALnet, Rizon) or type any `host:port`, a nickname, and channels to join.
- **Via environment variables (auto-connect on launch):**
  ```sh
  CHORUS_IRC_SERVER="irc.libera.chat:6697" \
  CHORUS_IRC_NICK="fabien" \
  CHORUS_IRC_CHANNELS="#moonframe" \
  moonframe --profile chorus
  ```
  (`CHORUS_IRC_TLS=0` for a plain-text port; `CHORUS_IRC_ACCOUNT` and
  `CHORUS_IRC_PASSWORD` to sign in.)

Channels, private messages, and the server log become Chorus channels and DMs.
The client negotiates IRCv3 (`server-time`, `echo-message`, `message-tags`
for typing and reactions, `multi-prefix`, `away-notify`, SASL PLAIN) where
the server offers it and works without it on servers that have no CAP at all
(IRCnet's ircd 2.11, ircu on Undernet and QuakeNet, bahamut on DALnet). It
answers PING cookies, retries taken nicks, honours each network's case
mapping and PREFIX ranks, splits long messages under the 512-byte line limit,
paces what it sends, and reconnects and rejoins after a drop. Accounts sign in
with SASL only: on a network without SASL the password is not sent at all
(an automatic `NickServ IDENTIFY` would hand it to whoever holds that nick,
and IRCnet has no services), and Chorus says so. The composer takes `/join`,
`/part`, `/me`, `/msg`, `/query`, `/nick`, `/topic`, `/whois`, `/away`,
`/list`, and `/quote`; any other `/command` goes to the server as typed. The
network, nickname, account name, and channels are saved in
`~/.local/share/moonframe/chorus/irc/<network>.json` (mode `0600`); the password never is.

## Several connections at once

Demo, every IRC network you connect, and a Campfire server stay open side by
side. The rail lists the Demo workspaces, then an **IRC** folder with a tile
per network and a **Campfire** folder; `+` adds another IRC network. The
**Inbox** tile on top swaps the sidebar for direct messages and mentions from
all of them, unread first, each row naming its network in the time label
("Libera.Chat · 10:44 AM"). Networks you used come back on the next launch,
except those that sign in, whose password is never saved. Each network keeps
its settings in `~/.local/share/moonframe/chorus/irc/<network>.json`.

## Tests

```sh
cd providers/chorus
python3 -B test_campfire.py
python3 -B test_plugins.py                   # plugged-in backends (BACKENDS.md)
python3 -B test_irc.py                       # mock servers, one suite per network
python3 -B test_connections.py               # several networks, the rail and the Inbox
CHORUS_IRC_LIVE=1 python3 -B test_irc_live.py  # the real networks, opt in
```

`test_irc.py` runs the same suite against a mock server that reproduces each
network's server software (`mock_irc_server.py`). `test_irc_live.py` signs two
throwaway nicks in to each real network, meets in a fresh random channel,
exchanges a channel and a private message, and quits; set `CHORUS_IRC_LIVE`
to a comma list such as `ircnet,libera` to pick networks.

## Swapping in another chat backend

All Luau UI mods read `app.chorus` and send commands to `provider:chorus`.
Demo state is persisted in `~/.local/share/moonframe/chorus/state.json` by
`providers/chorus/chorus.py` (seeded from `providers/chorus/seed.py`); saved
Campfire sessions (URL, email, and signed cookie — never passwords) live in
`~/.local/share/moonframe/chorus/campfire.json` (mode `0600`). To hook up
another server (Mattermost, Slack, a custom one), write a `chorus-<id>`
backend as [BACKENDS.md](BACKENDS.md) describes; nothing in Chorus changes.
