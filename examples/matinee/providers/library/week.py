"""A week's board for the Week view: for each day, the episodes and films
watched that day, those added to the library, and the episodes that air,
from every signed-in server."""

import datetime
from concurrent.futures import ThreadPoolExecutor

import jellyfin
import log

NEW_FOR = datetime.timedelta(days=7)


def when(text):
    """A Jellyfin date ("2026-12-01T22:10:00.0000000Z") in local time."""
    if not text:
        return None
    try:
        utc = datetime.datetime.strptime(text[:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=datetime.timezone.utc)
    except ValueError:
        return None
    return utc.astimezone()


def recent(text):
    """Whether something added at `text` is new: this past week."""
    at = when(text)
    return at is not None and datetime.datetime.now().astimezone() - at < NEW_FOR


def board(servers, item_of, offset=0):
    """The week `offset` weeks from this one, Monday first."""
    today = datetime.date.today()
    monday = today - datetime.timedelta(days=today.weekday()) + datetime.timedelta(weeks=offset)
    days = [monday + datetime.timedelta(days=n) for n in range(7)]
    entries = {day: [] for day in days}

    def place(at, item):
        if at is not None and at.date() in entries:
            entries[at.date()].append((at, item))

    # Further back takes more of the history: newest plays come first.
    history = 150 * (1 + abs(min(offset, 0)))
    for server_id, server in servers:
        with ThreadPoolExecutor(max_workers=3) as pool:
            watched = pool.submit(server.recently, "DatePlayed", "IsPlayed", history)
            added = pool.submit(server.recently, "DateCreated", None, history)
            airing = pool.submit(server.upcoming)
            try:
                for raw in watched.result():
                    at = when((raw.get("UserData") or {}).get("LastPlayedDate"))
                    item = item_of(server_id, raw)
                    item["state"] = "watched"
                    item["when"] = "Watched " + at.strftime("%H:%M") if at else "Watched"
                    place(at, item)
                for raw in added.result():
                    at = when(raw.get("DateCreated"))
                    item = item_of(server_id, raw)
                    item["state"] = "new"
                    item["when"] = "Added " + at.strftime("%H:%M") if at else "Added"
                    place(at, item)
                for raw in airing.result():
                    at = when(raw.get("PremiereDate"))
                    item = item_of(server_id, raw)
                    item["state"] = "airing"
                    # Jellyfin keeps an air date without a time for most.
                    item["when"] = "Airs " + at.strftime("%H:%M") if at and at.strftime("%H:%M") != "00:00" else "Airs"
                    place(at, item)
            except jellyfin.Error as error:
                log.line(f"week: {error}")
    return {
        "offset": offset,
        "title": f"{days[0].strftime('%-d %b')} – {days[-1].strftime('%-d %b')}",
        "days": [
            {
                "date": day.isoformat(),
                "number": day.day,
                "name": day.strftime("%a"),
                "today": day == today,
                # One entry per item, the day's latest first.
                "items": list({item["id"] + item["state"]: item for _, item in sorted(entries[day], key=lambda pair: pair[0], reverse=True)}.values())[:12],
            }
            for day in days
        ],
    }
