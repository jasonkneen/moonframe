"""Matinee's library: the Jellyfin servers the user signed in to, as
`app.library`. It publishes the home rows (Continue Watching, Next Up, the
latest of each library), a library's shelf, and a title's details, with
artwork downloaded to the cache. Playing goes to the engine: each item
carries `play = { server, item, start }`, and the engine takes the token
from the keychain itself, so no token is ever published.

Messages: "refresh", "back", "discover", {"connect": {"address", "user", "password"}},
{"quick_connect": ADDRESS}, "cancel", {"forget": SERVER}, {"shelf": VIEW},
{"detail": ITEM, "season": SEASON?}, "home", {"played": ITEM, "value": BOOL}.
"""

import hashlib
import json
import os
import queue
import sys
import threading
import time
import traceback
from concurrent.futures import ThreadPoolExecutor

sys.dont_write_bytecode = True

import jellyfin  # noqa: E402
import keep  # noqa: E402
import log  # noqa: E402
import week  # noqa: E402

# How often the home rows are fetched again by themselves.
REFRESH = 120
# How often an approved Quick Connect code is looked for.
QUICK_POLL = 2

lock = threading.RLock()
state = {
    "state": "starting",
    "servers": [],
    "found": [],
    "sign_in": None,
    "home": {"continue": [], "next_up": [], "latest": []},
    "libraries": [],
    "shelf": None,
    "detail": None,
    "error": None,
    # A week's board of episodes: watched, added, airing (the Week view).
    "week": None,
    # The page or shelf asked for last: an answer for another is dropped.
    "wanted": None,
}
kept = keep.load()
servers = {}  # id -> jellyfin.Server
wanted_art = queue.Queue()


def shown(value):
    """`value` without the library's own bookkeeping (`_art`)."""
    if isinstance(value, dict):
        return {key: shown(child) for key, child in value.items() if not key.startswith("_")}
    if isinstance(value, list):
        return [shown(child) for child in value]
    return value


# The host refuses a publish of more values than this (10,000): keep a
# margin.
MOST_VALUES = 9000


def values(value):
    if isinstance(value, dict):
        return sum(values(child) for child in value.values()) or 1
    if isinstance(value, list):
        return sum(values(child) for child in value) or 1
    return 1


def within_limit(out):
    """`out` cut down until the host takes it: the longest of the unpaged
    lists (the home rows, a week's days) lose their tail first. A shelf's
    page and a show's page of episodes are never cut, or their arrows
    would skip what was cut: they are sized to fit (`PAGE` brief titles,
    `EPISODES` brief episodes, under 3,000 values each), whatever else
    the state holds."""
    total = values(out)
    if total <= MOST_VALUES:
        return out
    lists = []
    for key in ("week", "home"):
        for found in lists_in(out.get(key)):
            lists.append(found)
    lists.sort(key=len, reverse=True)
    for found in lists:
        while found and total > MOST_VALUES:
            total -= values(found.pop())
    log.line(f"publish cut to {total} values to stay within the host's limit")
    return out


def lists_in(value):
    """Every list of items under `value`."""
    if isinstance(value, dict):
        for child in value.values():
            yield from lists_in(child)
    elif isinstance(value, list):
        if value and isinstance(value[0], dict) and "id" in value[0]:
            yield value
        for child in value:
            yield from lists_in(child)


def publish():
    with lock:
        # Seconds since local midnight, for "ends at" (Luau has no clock).
        now = time.localtime()
        state["clock"] = now.tm_hour * 3600 + now.tm_min * 60 + now.tm_sec
        line = json.dumps(within_limit(shown(state)), separators=(",", ":"))
    print(line, flush=True)


def art_path(server_id, item, kind, tag, width):
    name = hashlib.sha1(f"{server_id}/{item}/{kind}/{tag}/{width}".encode()).hexdigest()[:20]
    return os.path.join(keep.art_folder(), name + ".jpg")


def art(server_id, item, kind, tag, width):
    """The artwork's file once downloaded; else asks for it and says `None`."""
    if not item or not tag:
        return None
    path = art_path(server_id, item, kind, tag, width)
    if os.path.exists(path):
        return path
    wanted_art.put((server_id, item, kind, tag, width, path))
    return None


# Artwork being downloaded: asked for again meanwhile, it isn't fetched
# twice.
fetching = set()
fetching_lock = threading.Lock()


def fetch_one(wanted):
    server_id, item, kind, tag, width, path = wanted
    server = servers.get(server_id)
    with fetching_lock:
        if server is None or os.path.exists(path) or path in fetching:
            return False
        fetching.add(path)
    try:
        return download(server, item, kind, tag, width, path)
    finally:
        with fetching_lock:
            fetching.discard(path)


def download(server, item, kind, tag, width, path):
    try:
        data = server.image(item, kind, tag, width)
    except Exception as error:  # noqa: BLE001 - artwork is best effort
        log.line(f"artwork {item}/{kind}: {error}")
        return False
    os.makedirs(os.path.dirname(path), exist_ok=True)
    partial = f"{path}.{threading.get_ident()}.partial"
    with open(partial, "wb") as file:
        file.write(data)
    os.replace(partial, path)
    return True


def fetch_art():
    """Downloads wanted artwork, a few at once, then has everything drawn
    again with it."""
    with ThreadPoolExecutor(max_workers=6) as pool:
        while True:
            batch = {wanted_art.get()}
            while not wanted_art.empty():
                batch.add(wanted_art.get())
            # Every download of the batch finishes before anything is drawn
            # again (and asks for what is still missing).
            if any(list(pool.map(fetch_one, batch))):
                with lock:
                    rebuild_art()
                publish()


def item_of(server_id, raw):
    """An item as the mods draw it."""
    kind = raw.get("Type")
    user = raw.get("UserData") or {}
    images = raw.get("ImageTags") or {}
    backdrops = raw.get("BackdropImageTags") or []
    duration = (raw.get("RunTimeTicks") or 0) / jellyfin.TICKS
    position = (user.get("PlaybackPositionTicks") or 0) / jellyfin.TICKS
    title, subtitle = raw.get("Name"), None
    if kind == "Episode":
        title = raw.get("SeriesName") or title
        season, episode = raw.get("ParentIndexNumber"), raw.get("IndexNumber")
        number = f"S{season}:E{episode} · " if season is not None and episode is not None else ""
        subtitle = number + (raw.get("Name") or "")
    elif raw.get("ProductionYear"):
        subtitle = str(raw["ProductionYear"])
    item = {
        "id": raw["Id"],
        "server": server_id,
        "kind": kind,
        "title": title,
        "subtitle": subtitle,
        "name": raw.get("Name"),
        "year": raw.get("ProductionYear"),
        "overview": raw.get("Overview"),
        "duration": duration,
        "position": position,
        "progress": (user.get("PlayedPercentage") or 0) / 100,
        "played": bool(user.get("Played")),
        "unplayed": user.get("UnplayedItemCount"),
        "series": raw.get("SeriesId"),
        "added": raw.get("DateCreated"),
        "new": week.recent(raw.get("DateCreated")),
        "genres": raw.get("Genres") or [],
        "aired": raw.get("PremiereDate"),
        "last_played": user.get("LastPlayedDate"),
        "season": raw.get("ParentIndexNumber"),
        "episode": raw.get("IndexNumber"),
        # Where its pictures come from, made into paths by rebuild_art().
        "_art": {
            "poster": ("Primary", images.get("Primary"), raw["Id"])
            if kind != "Episode"
            else ("Primary", raw.get("SeriesPrimaryImageTag"), raw.get("SeriesId")),
            "thumb": ("Primary", images.get("Primary"), raw["Id"])
            if kind == "Episode"
            else ("Backdrop", backdrops[0] if backdrops else None, raw["Id"]),
            "backdrop": ("Backdrop", backdrops[0], raw["Id"])
            if backdrops
            else ("Backdrop", (raw.get("ParentBackdropImageTags") or [None])[0], raw.get("ParentBackdropItemId")),
        },
    }
    if kind in ("Movie", "Episode"):
        item["play"] = {"server": server_id, "item": raw["Id"], "start": position, "title": title}
    return item


WIDTHS = {"poster": 360, "thumb": 560, "backdrop": 1600}


def with_art(item):
    for name, (kind, tag, owner) in item.get("_art", {}).items():
        item[name] = art(item["server"], owner, kind, tag, WIDTHS[name])
    return item


def items_in(value):
    """Every item dict anywhere in the published state."""
    if isinstance(value, dict):
        if "_art" in value:
            yield value
        for child in value.values():
            yield from items_in(child)
    elif isinstance(value, list):
        for child in value:
            yield from items_in(child)


def rebuild_art():
    for item in items_in(state):
        with_art(item)


def connected():
    return [server for server in state["servers"] if server["id"] in servers]


def remember_server(server, info, user):
    if not keep.valid_server_id(info.get("Id")):
        raise jellyfin.Error("the server answered with an id that isn't one")
    entry = {"id": info["Id"], "name": info.get("ServerName"), "address": server.address, "user": user, "user_id": server.user_id}
    kept["servers"] = [s for s in kept["servers"] if s["id"] != entry["id"]] + [entry]
    keep.save(kept)
    try:
        keep.set_token(entry["id"], server.token)
    except ValueError as error:
        raise jellyfin.Error(str(error)) from error
    servers[entry["id"]] = server
    with lock:
        state["servers"] = [{k: s[k] for k in ("id", "name", "address", "user")} for s in kept["servers"]]
        state["sign_in"] = None


def load_servers():
    for entry in kept["servers"]:
        token = keep.token(entry["id"])
        if token:
            servers[entry["id"]] = jellyfin.Server(entry["address"], kept["device"], token, entry.get("user_id"))
    with lock:
        state["servers"] = [{k: s.get(k) for k in ("id", "name", "address", "user")} for s in kept["servers"]]


def server_home(server_id, server):
    """One server's rows, its requests made side by side: a far server
    answers each in a round trip or two."""
    with ThreadPoolExecutor(max_workers=4) as pool:
        resume = pool.submit(server.resume)
        next_up = pool.submit(server.next_up)
        views = [view for view in server.views() if view.get("CollectionType") in ("movies", "tvshows", None, "mixed")]
        latest = [pool.submit(server.latest, view["Id"]) for view in views]
        home = {
            "continue": [item_of(server_id, raw) for raw in resume.result()],
            "next_up": [item_of(server_id, raw) for raw in next_up.result()],
            "latest": [],
        }
        libraries = []
        for view, items in zip(views, latest):
            libraries.append({"id": view["Id"], "server": server_id, "name": view["Name"], "kind": view.get("CollectionType")})
            rows = [item_of(server_id, raw) for raw in items.result()]
            if rows:
                home["latest"].append({"library": view["Id"], "name": f"Latest in {view['Name']}", "items": rows})
    return home, libraries


def refresh_home():
    home = {"continue": [], "next_up": [], "latest": []}
    libraries, errors = [], []
    for server_id, server in list(servers.items()):
        try:
            rows, views = server_home(server_id, server)
        except jellyfin.Error as error:
            errors.append(str(error))
            continue
        for key in home:
            home[key] += rows[key]
        libraries += views
    with lock:
        state["home"], state["libraries"] = home, libraries
        state["error"] = "; ".join(errors) or None
        state["state"] = "ready" if servers else "signed-out"
        rebuild_art()
        kept_home = {"home": state["home"], "libraries": libraries}
    save_home(kept_home)
    threading.Thread(target=prefetch_pages, daemon=True).start()


def home_path():
    return os.path.join(keep.state_folder(), "home.json")


def save_home(home):
    """The last home rows, shown at once next time while they are fetched
    again."""
    try:
        partial = home_path() + ".partial"
        with open(partial, "w") as file:
            json.dump(shown(home), file)
        os.replace(partial, home_path())
    except OSError as error:
        log.line(f"saving the home rows: {error}")


def load_home():
    try:
        with open(home_path()) as file:
            kept_home = json.load(file)
    except (OSError, ValueError):
        return
    # Their pictures' sources are gone with `_art`: rows show what was
    # downloaded, and the fetch that follows asks for the rest.
    with lock:
        state["home"], state["libraries"] = kept_home.get("home", state["home"]), kept_home.get("libraries", [])
        state["state"] = "ready"


# Pages and shelves fetched before, shown at once and fetched again: a far
# server takes a second or more for a show's page.
pages = {}  # (item, season) -> detail
shelves = {}  # library -> shelf
# Pages fetched ahead for what the home rows show.
PREFETCH = 60


# What narrows the shelf shown (the Wall's search, chips, letter, sort
# and how many): a library can hold more titles than one publish may.
wall = {}
PAGE = 120


def letter_of(title):
    name = title[4:] if title.startswith("The ") else title[2:] if title.startswith("A ") else title
    first = name[:1].upper()
    return first if first.isalpha() else "#"


def brief(item):
    """A title as a shelf shows it: no overview, one picture."""
    keep_keys = ("id", "server", "kind", "title", "subtitle", "year", "progress", "played", "unplayed", "new", "added", "duration", "position", "series", "play")
    out = {key: item[key] for key in keep_keys if key in item}
    out["_art"] = {"poster": item["_art"]["poster"]}
    return out


def page_of(full):
    """The page of `full` (a whole library) that `wall` asks for."""
    items = full["items"]
    chips = wall.get("chips") or {}
    query = (wall.get("query") or "").lower()
    picked = [
        item
        for item in items
        if not (chips.get("unwatched") and item.get("played"))
        and not (chips.get("progress") and not 0 < (item.get("progress") or 0) < 1)
        and not (chips.get("new") and not item.get("new"))
        and not (wall.get("letter") and letter_of(item.get("title") or "") != wall["letter"])
        and (not query or query in (item.get("title") or "").lower())
    ]
    sort = wall.get("sort") or "title"
    if sort == "added":
        picked.sort(key=lambda item: item.get("added") or "", reverse=True)
    elif sort == "year":
        picked.sort(key=lambda item: item.get("year") or 0, reverse=True)
    # One page at a time: a library can hold more titles than one publish
    # may carry.
    pages = max(1, -(-len(picked) // PAGE))
    page = min(max(int(wall.get("page") or 0), 0), pages - 1)
    return {
        "library": full["library"],
        "name": full["name"],
        "items": [brief(item) for item in picked[page * PAGE : (page + 1) * PAGE]],
        "page": page,
        "pages": pages,
        "matching": len(picked),
        "total": len(items),
        "counts": {
            "unwatched": sum(1 for item in items if not item.get("played")),
            "progress": sum(1 for item in items if 0 < (item.get("progress") or 0) < 1),
            "new": sum(1 for item in items if item.get("new")),
        },
    }


def show_page(view_id):
    with lock:
        if state["wanted"] == view_id and state["detail"] is None and view_id in shelves:
            state["shelf"] = page_of(shelves[view_id])
            rebuild_art()


def open_shelf(view_id):
    with lock:
        # A library's id, or a kind ("movies", "tvshows") for its first one.
        library = next((library for library in state["libraries"] if view_id in (library["id"], library["kind"])), None)
        if library is None:
            return
        view_id = library["id"]
        state["detail"], state["wanted"] = None, view_id
        if view_id not in shelves:
            state["shelf"] = {"library": view_id, "name": library["name"], "items": [], "loading": True}
    show_page(view_id)
    publish()
    server = servers[library["server"]]
    items = [item_of(library["server"], raw) for raw in server.titles(view_id)]
    shelves[view_id] = {"library": view_id, "name": library["name"], "items": items}
    show_page(view_id)


def fetch_detail(item_id, server_id=None, kind=None, season=None):
    """A title's page: two rounds of requests made side by side (the item,
    and for a show its seasons and next episode; then that season's
    episodes)."""
    candidates = [server_id] if server_id in servers else list(servers)
    for candidate in candidates:
        server = servers[candidate]
        with ThreadPoolExecutor(max_workers=3) as pool:
            raw = pool.submit(server.item, item_id)
            seasons = pool.submit(server.seasons, item_id) if kind == "Series" else None
            upcoming = pool.submit(server.next_up_for, item_id) if kind == "Series" else None
            try:
                raw = raw.result()
            except jellyfin.Error:
                continue
            if raw.get("Type") == "Series" and seasons is None:
                seasons = pool.submit(server.seasons, item_id)
                upcoming = pool.submit(server.next_up_for, item_id)
            detail = {"item": item_of(candidate, raw), "seasons": [], "episodes": [], "season": None, "next": None}
            if seasons is not None:
                found = seasons.result()
                following = upcoming.result()
                detail["seasons"] = [{"id": s["Id"], "name": s.get("Name"), "number": s.get("IndexNumber")} for s in found]
                if following:
                    detail["next"] = item_of(candidate, following[0])
                chosen = season or (following[0].get("SeasonId") if following else None) or (found[0]["Id"] if found else None)
                if chosen:
                    detail["season"] = chosen
                    detail["episodes"] = [item_of(candidate, e) for e in server.episodes(item_id, chosen)]
            return detail
    raise jellyfin.Error("that title is gone")


def known_item(item_id):
    """The item as a row already shows it, for a page drawn before the
    server answers."""
    with lock:
        return next((dict(item) for item in items_in(state["home"]) if item.get("id") == item_id), None)


# A show's episodes go out a page at a time: a long season would pass the
# host's limit in one publish.
EPISODES = 100
episode_page = {"page": 0}


def brief_episode(item):
    """An episode as a show's page lists it."""
    keep_keys = ("id", "server", "kind", "name", "subtitle", "episode", "season", "overview", "duration", "position", "progress", "played", "play")
    out = {key: item[key] for key in keep_keys if key in item}
    out["_art"] = {"thumb": item["_art"]["thumb"]}
    return out


def page_view(detail):
    """`detail` with one page of its episodes."""
    episodes = [brief_episode(episode) for episode in detail.get("episodes") or []]
    pages_count = max(1, -(-len(episodes) // EPISODES))
    page = min(episode_page["page"], pages_count - 1)
    return {
        **detail,
        "episodes": episodes[page * EPISODES : (page + 1) * EPISODES],
        "episode_page": page,
        "episode_pages": pages_count,
        "episode_count": len(episodes),
    }


def open_detail(item_id, server_id=None, kind=None, season=None, page=0):
    key = (item_id, season)
    episode_page["page"] = page
    with lock:
        state["wanted"] = item_id
        cached = pages.get(key) or (pages.get((item_id, None)) if season is None else None)
        if cached:
            state["detail"] = page_view(cached)
        else:
            item = known_item(item_id)
            state["detail"] = {"item": item, "seasons": [], "episodes": [], "season": season, "loading": True} if item else None
        rebuild_art()
    publish()
    detail = fetch_detail(item_id, server_id, kind, season)
    pages[key] = detail
    with lock:
        if state["wanted"] == item_id:
            state["detail"] = page_view(detail)
            rebuild_art()


def prefetch_pages():
    """Fetches, a few at once, the pages of what the home rows show, so
    opening one is instant."""
    with lock:
        wanted, seen = [], set()
        for item in items_in(state["home"]):
            # An episode's page, and its show's.
            for entry in ((item["id"], item["server"], item.get("kind")), (item.get("series"), item["server"], "Series")):
                if entry[0] and entry[0] not in seen and (entry[0], None) not in pages:
                    seen.add(entry[0])
                    wanted.append(entry)
    began = time.monotonic()

    def one(entry):
        try:
            pages[(entry[0], None)] = fetch_detail(entry[0], entry[1], entry[2])
        except jellyfin.Error as error:
            log.line(f"prefetch {entry[0]}: {error}")

    with ThreadPoolExecutor(max_workers=3) as pool:
        list(pool.map(one, wanted[:PREFETCH]))
    log.line(f"prefetched {min(len(wanted), PREFETCH)} pages in {time.monotonic() - began:.1f}s")


def sign_in(address, user, password, allow_http=False):
    if not address.strip() or not user.strip():
        raise jellyfin.Error("type the server's address and your user name")
    server, info = jellyfin.reach(address, kept["device"], allow_http)
    log.line(f"signing in to {server.address} as {user!r}")
    name = server.sign_in(user, password)
    remember_server(server, info, name)


# The Quick Connect attempt that counts: a new one, or Cancel, moves it on,
# and an older attempt's answers are dropped wherever they arrive.
attempts = {"current": 0}


def quick_connect(address, allow_http=False, attempt=0):
    def current():
        return attempts["current"] == attempt

    server, info = jellyfin.reach(address, kept["device"], allow_http)
    log.line(f"quick connect with {server.address}")
    code, secret = server.quick_connect()
    with lock:
        if not current():
            log.line("quick connect: cancelled before its code showed")
            return False
        state["sign_in"] = {"address": server.address, "code": code, "server": info.get("ServerName")}
    publish()
    while True:
        time.sleep(QUICK_POLL)
        if not current():
            log.line("quick connect: cancelled")
            return False
        name = server.quick_connect_done(secret)
        # Cancelled while that answer was on its way: nothing is kept.
        if name and current():
            remember_server(server, info, name)
            return True


def quick_connect_then(address, allow_http=False, attempt=0):
    try:
        if not quick_connect(address, allow_http, attempt):
            return
        log.line("quick connect: signed in")
        refresh_home()
    except jellyfin.Insecure as error:
        log.line(f"quick connect: {error}; asking before signing in over it")
        with lock:
            # A cancelled attempt leaves the screen as it is.
            if attempts["current"] == attempt:
                state["sign_in"] = {"address": address, "insecure": error.address, "via": "quick_connect"}
    except Exception as error:  # noqa: BLE001 - shown, never lost with the thread
        text = str(error) if isinstance(error, jellyfin.Error) else f"something went wrong: {error!r}"
        log.line(f"quick connect failed: {text}")
        if not isinstance(error, jellyfin.Error):
            log.line(traceback.format_exc().rstrip())
        with lock:
            if attempts["current"] == attempt:
                state["sign_in"] = {"address": address, "error": text}
    publish()


# A sign-in waiting for the user to accept plain HTTP: address, user and
# password, in memory only.
pending_sign_in = {}
# The password as it is typed: the form sends each edit here, so it is
# never in the mod's state, which is saved to disk.
draft = {}


def forget(gone):
    """Signs out of the servers `gone`: their tokens leave the keychain."""
    for server_id in gone:
        servers.pop(server_id, None)
        keep.forget_token(server_id)
    kept["servers"] = [s for s in kept["servers"] if s["id"] not in gone]
    keep.save(kept)
    pages.clear()
    shelves.clear()
    with lock:
        state["servers"] = [s for s in state["servers"] if s["id"] not in gone]
        state["shelf"], state["detail"] = None, None
    refresh_home()


def obey(message):
    if message == "back":
        with lock:
            state["wanted"] = None
            if state["detail"] is not None:
                state["detail"] = None
            else:
                state["shelf"] = None
    elif message == "home":
        with lock:
            state["shelf"], state["detail"] = None, None
        refresh_home()
    elif message == "refresh":
        refresh_home()
    elif message == "discover":
        found = jellyfin.discover()
        with lock:
            state["found"] = found
    elif message == "sign-out":
        forget(list(servers))
    elif message == "cancel":
        pending_sign_in.clear()
        draft.clear()
        attempts["current"] += 1
        with lock:
            state["sign_in"] = None
    elif isinstance(message, dict):
        if "connect" in message:
            c = message["connect"]
            with lock:
                state["sign_in"] = {"address": c.get("address"), "busy": True}
            publish()
            # Kept in memory only, never published: a sign-in the user then
            # agrees to send over plain HTTP doesn't ask for it again.
            pending_sign_in.update(address=c.get("address", ""), user=c.get("user", ""), password=draft.get("password", ""))
            sign_in(pending_sign_in["address"], pending_sign_in["user"], pending_sign_in["password"])
            # Kept until it worked: a retry after a wrong user name or a
            # network error sends what the field still shows.
            draft.clear()
            pending_sign_in.clear()
            refresh_home()
        elif message.get("allow_http") and (state["sign_in"] or {}).get("via") == "connect" and pending_sign_in:
            with lock:
                state["sign_in"] = {"address": pending_sign_in["address"], "busy": True}
            publish()
            try:
                sign_in(pending_sign_in["address"], pending_sign_in["user"], pending_sign_in["password"], allow_http=True)
                draft.clear()
            finally:
                pending_sign_in.clear()
            refresh_home()
        elif message.get("allow_http") and (state["sign_in"] or {}).get("via") == "quick_connect":
            address = state["sign_in"]["address"]
            attempts["current"] += 1
            threading.Thread(target=quick_connect_then, args=(address, True, attempts["current"]), daemon=True).start()
        elif "quick_connect" in message and (state["sign_in"] or {}).get("code"):
            log.line("quick connect: a code is already showing")
        elif "quick_connect" in message:
            # Waits for the user in another client: not on the worker.
            attempts["current"] += 1
            threading.Thread(target=quick_connect_then, args=(message["quick_connect"], False, attempts["current"]), daemon=True).start()
        elif "forget" in message:
            forget([message["forget"]])
        elif "shelf" in message:
            wall.clear()
            wall.update(message.get("wall") or {})
            open_shelf(message["shelf"])
        elif "wall" in message:
            wall.clear()
            wall.update(message["wall"] or {})
            show_page(state["wanted"])
        elif "detail" in message:
            open_detail(message["detail"], message.get("server"), message.get("kind"), message.get("season"), int(message.get("page") or 0))
        elif "week" in message:
            offset = int(message.get("week") or 0)
            board = week.board([(sid, srv) for sid, srv in servers.items()], item_of, offset, message.get("show") or "all")
            with lock:
                state["week"] = board
                rebuild_art()
        elif "played" in message:
            for server in servers.values():
                try:
                    server.mark_played(message["played"], bool(message.get("value", True)))
                    break
                except jellyfin.Error:
                    continue
            refresh_home()


def work(messages):
    last = 0.0
    while True:
        try:
            message = messages.get(timeout=5)
        except queue.Empty:
            message = "refresh" if servers and time.time() - last > REFRESH else None
        if message is None:
            continue
        if message is StopIteration:
            return
        # A password being typed: kept, nothing logged or published.
        if isinstance(message, dict) and "draft" in message:
            draft.update(message["draft"] or {})
            continue
        log.line(f"message {json.dumps(log.redact(message))}")
        try:
            obey(message)
        except jellyfin.Insecure as error:
            log.line(f"{error}; asking before signing in over it")
            with lock:
                state["sign_in"] = {"address": (state["sign_in"] or {}).get("address"), "insecure": error.address, "via": "connect"}
        except Exception as error:  # noqa: BLE001 - never exit on a bad answer
            pending_sign_in.clear()
            text = str(error) if isinstance(error, jellyfin.Error) else f"something went wrong: {error!r}"
            log.line(f"message failed: {text}")
            if not isinstance(error, jellyfin.Error):
                log.line(traceback.format_exc().rstrip())
            with lock:
                state["error"] = text
                if state["sign_in"]:
                    state["sign_in"] = {**state["sign_in"], "busy": False, "error": text}
        if message == "refresh":
            last = time.time()
        publish()


def main():
    # What the library writes (its log, the servers, the last home, the
    # artwork) is this user's alone: it tells what they watch.
    os.umask(0o077)
    keep.make_private()
    log.line(f"library starting, python {sys.version.split()[0]} at {sys.executable}, log in {log.path()}")
    load_servers()
    log.line(f"{len(servers)} of {len(kept['servers'])} kept servers have a token")
    if servers:
        load_home()
    messages = queue.Queue()
    threading.Thread(target=fetch_art, daemon=True).start()
    worker = threading.Thread(target=work, args=(messages,), daemon=True)
    worker.start()
    messages.put("refresh")
    # For tests and demos: a title's page, a library ("movies") or the
    # week's board open from the start.
    if os.environ.get("MATINEE_DETAIL"):
        messages.put({"detail": os.environ["MATINEE_DETAIL"]})
    if os.environ.get("MATINEE_SHELF"):
        messages.put({"shelf": os.environ["MATINEE_SHELF"]})
    if os.environ.get("MATINEE_WEEK"):
        messages.put({"week": 0})
    publish()
    for line in sys.stdin:
        try:
            messages.put(json.loads(line)["message"])
        except (ValueError, KeyError):
            print(f"not a message: {line!r}", file=sys.stderr, flush=True)
    messages.put(StopIteration)


if __name__ == "__main__":
    main()
