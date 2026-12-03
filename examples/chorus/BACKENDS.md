# Chorus chat backends

Chorus talks to chat servers through backends that plug in from outside its
code. A backend is any Moonframe provider whose name starts with `chorus-`
(`providers/chorus-zulip/`, `providers/chorus-acme/`) and that speaks the
protocol below. Chorus finds every one of them, lists it under **Connect a
Chat Server…**, draws its sign-in form from what it declares, and shows its
rooms and messages with the same views as Demo Mode.

Two ship with Chorus and serve as examples:

| Backend | Folder | Written in |
|---|---|---|
| Matrix | `providers/chorus-matrix` | Rust (matrix-rust-sdk, in `matrix/`), started by a Python launcher that builds it on first use |
| Zulip | `providers/chorus-zulip` | Python, standard library only |

ONCE Campfire predates this and is still built into the `chorus` provider.

## Adding one

1. Make a folder `providers/chorus-<id>/` with a `provider.toml`. `<id>` is
   lowercase letters, digits and `-`. Any provider kind works:
   - `kind = "process"`: a program in any language that reads and writes JSON
     lines (both built-in backends). It runs as the user, so it can reach the
     network and keep a session file.
   - `kind = "socket"`: the same lines over a Unix socket, to a program that
     runs on its own.
   - `kind = "native"`: Rust compiled into an app built on the Moonframe
     library.
   - `kind = "wasm"`: sandboxed, but Wasm providers have no network today
     (only the `system` capability and those a host app registers), so a
     chat backend can't be one yet. Once Moonframe has an `http` capability,
     a Wasm backend will plug in the same way, with nothing in Chorus to change.
2. Speak the protocol: publish `hello` when you start, then answer commands.
3. Share it as a Moonframe package (a git repository holding
   `providers/chorus-<id>/`), installed into Chorus's profile with
   `moonframe --profile chorus mod install github.com/you/chorus-acme`.
   Moonframe shows the provider's command and asks before running it. A
   folder in `~/.config/moonframe/profiles/chorus/providers/` works too while
   you build it.

Nothing in Chorus changes: the `backends` mod subscribes to
`provider/chorus-*`, which starts every such provider and hears what each
publishes.

## How the pieces talk

```text
backend provider ──publishes events──▶ mods/backends ──backend_event──▶ provider:chorus
backend provider ◀──{op: ...}───────── mods/backends ◀──snapshot.outbox── provider:chorus
backend provider ◀──{op: "login"}───── mods/backends (the sign-in dialog)
```

Providers can't message each other, so the `backends` mod relays. Name it
in your `provider.toml`, so Moonframe asks before a package replaces that
mod (it gates privileged mod names the same way for git's writers):

```toml
[settings]
writers = ["backends"]
```

Commands arrive on stdin as Moonframe wraps them:
`{"from": "backends", "message": {"op": "open", "room_id": "..."}}`.
**Only obey `from == "backends"`.** Any mod can send to a provider, and only
that mod speaks for Chorus. Lines from `""` are the app's own news; ignore
them. Sign-ins go from the dialog straight to you, so passwords never pass
through Chorus's published state.

Every line you print on stdout is one event. Mods hear each publish, so
don't set `publish = "latest"`. A line may hold at most 1 MiB and 10,000
values: send the newest 150 or so messages of a room, not all of them.

## Events (what you publish)

Each event is a JSON object with `ev` naming it.

| `ev` | Fields | When |
|---|---|---|
| `hello` | `protocol` (1), `id`, `title`, `icon`, `color`, `description`, `fields`, `note`, `actions`, `capabilities`, `has_saved_session` | at start, and when asked with `{"op": "hello"}` |
| `status` | `state`, `user_id`, `account`, `server`, `detail`, `error`, `has_saved_session` | whenever it changes |
| `rooms` | `rooms`: every room, each a **room** | after signing in, and when the list or an unread count changes |
| `timeline` | `room_id`, `messages`: the room's messages, oldest first, each a **message**; `more` | after `open`, and when a message in a loaded room arrives, changes or goes |
| `members` | `members`: `{ id, name }`; optional `room_id` (then also its member count) and `total` (that count, when members come in batches) | after signing in or opening a room; split a large list into batches of ~1,000 |
| `typing` | `room_id`, `user_ids` | as people start and stop |
| `opened` | `room_id`, and `request` when answering a command that carried one | after `create_room`, `create_dm` or `join`: Chorus switches to it |
| `notice` | `text`, `tone` (`accent`, `muted`, `danger`) | a line for the user: a failed send, a created room |

`state` is `logged_out`, `building` (preparing, say compiling), `connecting`,
`syncing` (signed in, still loading), `live` or `error`. Chorus switches to
your backend once a sign-in the user asked for reaches `syncing` or `live`,
and goes back to Demo Mode if the active backend falls to `logged_out`.
`user_id` is your own id, as messages' `author_id` gives it; `account` is
how the account menu names you (an email; `user_id` when absent); `server`
(a URL) names the workspace, and `detail` is a line under it. A `connecting`
status starts a fresh store, so send it before the rooms and members of a
new sign-in.

**hello.fields** describe the sign-in form, in order:
`{ id, label, placeholder, secret, optional, default }`. `secret` fields are
masked and never kept by Chorus. **hello.actions** are extra forms in the
account menu, `{ id, label, detail, icon, fields }`, sent as `action`
(Matrix's recovery key is one). **hello.capabilities** turns views on or
off: `threads`, `create_channel`, `voice`, `polls`, `pins`, `bookmarks`.

**room**: `{ id, name, topic, is_dm, dm_members, member_count, unread,
mentions, encrypted, joined }`. `joined = false` puts it in the channel
browser (an invite, a stream to join); `encrypted` shows it as private;
`dm_members` are the others' user ids.

**message**: `{ id, author_id, ts_ms, body, kind, edited, locked,
attachments, reactions, replies }`. `body` is Markdown; `ts_ms` is
milliseconds since the epoch. `locked` means it can't be read yet (Matrix
before its keys arrive). `attachments` are `{ name, kind }` (`image`,
`video`, `audio`, `doc`). `reactions` are `{ emoji, count, mine, senders }`.
`replies` are messages of the same shape: the thread under it.

Ids are yours, any strings. Chorus maps them to short ids for its views and
gives yours back in commands.

## Commands (what you're sent)

| `op` | Fields |
|---|---|
| `hello` | |
| `login` | `fields`: `{ <field id>: <value> }` from the form |
| `restore` | sign in again with what you saved |
| `logout` | `forget`: also drop the saved session |
| `action` | `action` (an id from `hello.actions`), `fields` |
| `open` | `room_id`: publish its `timeline` (and `members`), mark it read |
| `older` | `room_id`: load older messages, if you can |
| `send` | `room_id`, `text`, optional `thread_root` (a message id) |
| `edit` | `room_id`, `event_id`, `text` |
| `redact` | `room_id`, `event_id` |
| `react` | `room_id`, `event_id`, `key`: add it, or take back yours |
| `typing` | `room_id`, `typing` |
| `create_room` | `name`, `private` |
| `create_dm` | `user_ids`, `request` (echo it on the `opened` that answers) |
| `join`, `leave` | `room_id` |
| `set_topic` | `room_id`, `topic` |

Answer what fails with a `notice`; never exit on an error. Exit when stdin
closes.

## A skeleton

```python
#!/usr/bin/env python3
import json, sys

HELLO = {"protocol": 1, "id": "acme", "title": "Acme Chat", "icon": "messages-square",
         "fields": [{"id": "server", "label": "Server"},
                    {"id": "token", "label": "Token", "secret": True}],
         "capabilities": {"threads": False, "create_channel": False}}

def say(ev, **fields):
    print(json.dumps(dict(fields, ev=ev)), flush=True)

say("hello", **HELLO, has_saved_session=False)
say("status", state="logged_out")
for line in sys.stdin:
    wrapped = json.loads(line)
    if wrapped.get("from") != "backends":
        continue
    cmd = wrapped["message"]
    if cmd.get("op") == "login":
        # ...sign in with cmd["fields"], save the session (mode 0600)...
        say("status", state="live", user_id="me@acme", server=cmd["fields"]["server"])
        say("rooms", rooms=[{"id": "1", "name": "general", "joined": True}])
    elif cmd.get("op") == "open":
        say("timeline", room_id=cmd["room_id"], messages=[
            {"id": "m1", "author_id": "bot", "ts_ms": 0, "body": "Hello from Acme"}])
```

## Testing

Drive the provider by hand with the lines Chorus would send:

```sh
cd providers/chorus-zulip
printf '%s\n' '{"from":"backends","message":{"op":"login","fields":{"server":"https://chat.example.com","email":"me@example.com","password":"..."}}}' \
  | python3 -B zulip.py
```

Unit-test the mapping as `providers/chorus-zulip/test_zulip.py` does, and
the Chorus side with `providers/chorus/test_plugins.py`. For a live server
in Docker, the Matrix backend was tested against Tuwunel
(`jevolk/tuwunel`) and the Zulip one against `zulip/docker-zulip`.
