# relay

**Relay**, a [Moonframe](../..) 1-to-1 private messaging demo app in the style
of Signal, Telegram, WhatsApp, and iMessage — built directly on Moonframe's
`messaging` and `chat-ui` component packs.

## Highlights

- **Signal & Telegram layouts:** Switch live in the titlebar between a calm
  2-pane Signal layout and a Telegram-style folder rail (`All`, `Unread`,
  `Pinned`, `Requests`).
- **Built-in `messaging` pack in action:** `conversation-list` (with pinned,
  recent, and collapsible archived sections), `contact-header` (verified badge
  and safety-number-changed warning banner), `message-thread` (used directly on
  pure-text and request conversations), `safety-number`, `invite-card`, and
  `qr-code`.
- **Rich 1-to-1 bubbles:** Inline `media-grid` with click-to-reveal spoilers,
  scrubbable `audio-clip` voice notes (live playback progress, speed cycle,
  transcript), live `ui.map` shared-location cards, inline call-event cards,
  interactive `poll-card` in small groups, emoji `reaction-bar`, and hover
  `message-actions` (reply, edit, pin, delete, quick-react).
- **1-to-1 flows:** Message requests (`Block` / `Delete` / `Accept`), voice
  note recording strip, floating 1-to-1 video/voice Call PiP overlay, pinned
  message banner, in-chat `find-bar`, and a right-hand Contact Info drawer
  (disappearing timer, read receipts, safety number, shared media summary,
  groups in common).
- **Demo Simulator (`Demo Sim` in the titlebar):** Trigger typing + incoming
  reply, safety number change alerts, a 1-to-1 video call PiP, QR invite
  countdown, or reset demo state.

## Run it

```sh
just app relay
# or:
moonframe app link examples/relay
moonframe --profile relay
```

## Component inventory

| Role | Source | Notes |
| --- | --- | --- |
| `conversation-list`, `contact-header`, `message-thread`, `rich-thread`, `contact-inspector`, `pinned-banner`, `message-request-bar`, `voice-recorder`, `call-pip`, `safety-number`, `invite-card`, `qr-code` | Moonframe (`messaging`) | Full 1-to-1 messaging component pack used directly from the toolbox. |
| `audio-clip`, `media-grid`, `poll-card`, `file-card`, `reaction-bar`, `message-actions`, `emoji-picker`, `typing-indicator`, `jump-to-present`, `system-message`, `date-divider` | Moonframe (`chat-ui`) | Composed by `rich-thread` and `mods/thread/main.luau`. |
| `composer`, `search-field`, `pill-tabs`, `find-bar`, `switch`, `avatar`, `pill`, `ui.map` | Moonframe (core / `map`) | Used directly for search, filters, settings, and shared locations. |

## Swapping the backend

All Luau mods read `app.relay` and send commands to `provider:relay`. Demo state
is stored in `~/.local/share/moonframe/relay/state.json` by
`providers/relay/relay.py` (seeded from `providers/relay/seed.py`). Replace that
provider while keeping the same JSON snapshot and command contract to connect
a real transport (Signal/Matrix/MLS/custom E2EE daemon).
