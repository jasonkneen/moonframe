# Riptide: a BitTorrent client on Moonframe

Status (2026-12-02): all six phases built, uncommitted on `feat/riptide`.

- **1-3** (over qBittorrent's Web API, `crates/moonframe-torrent`,
  `examples/riptide`): reading, actions, and the VPN guard (interface
  binding, kill switch, static port, leak check), tested live against
  qBittorrent 5.2.
- **4** (`crates/moonframe-libtorrent`, feature `torrent-native`, off by
  default): libtorrent 2.1 through a cxx bridge, peer ID `-RT0100-`, fast
  resume; it answers qBittorrent's Web API in process, so the UI, actions
  and guard run on it unchanged. Moving everything from qBittorrent (no
  re-download) works. Tested offline on loopback.
- **5**: torrent creator (v1, private, `source`; its hash matches an
  independent build), cross-seed matching on add, RSS feeds and rules
  (qBittorrent's), the Trackers page, and qBittorrent's Web API served on
  localhost by the native engine for Sonarr, Radarr and the like.
- **6**: menu bar item; the guard's SOCKS5 route (also how WireGuard runs
  without a system VPN: wireproxy and the VPN's WireGuard file). An
  in-process WireGuard tunnel is not built: it would need a user-space
  TCP/IP stack for every peer connection (see 1.4).

Tried in a Sheprd VM (2026-12-02): a bundled Riptide.app with the native
engine (`scripts/embed-dylibs.sh` carries libtorrent and OpenSSL into it)
downloaded Debian 13.8's netinst from its public swarm at about 30 MB/s,
passed a full recheck against the torrent's piece hashes, and came back
seeding from fast-resume after a restart.

Not yet checked against real services: NAT-PMP with a real gateway, PIA's
port API (not built), the native engine on public swarms and private
trackers (it needs whitelisting first), the Web API with a real Sonarr.
Decisions are in section 3.

Riptide is a desktop BitTorrent client for someone who seeds on private
trackers and keeps their home connection out of every swarm. It does what
qBittorrent does for a seeder, binds every packet to a VPN, and stops cold
when the VPN drops.

Mockups: `design/riptide/mockups.luau` (`just mockup render` draws them).

---

## 1. Research

### 1.1 What the clients people use offer

| Client | Engine | Known for | Seeders complain about |
| --- | --- | --- | --- |
| qBittorrent 5.3 | libtorrent 2.1 (1.2 build still offered) | everything: categories, tags, RSS rules, search, WebUI and the v2 Web API every *arr app speaks; whitelisted everywhere | memory with libtorrent 2.x (mmap), slow tables at thousands of torrents, dated Qt UI, WebUI CVEs |
| Transmission 4.1 | own C/C++ | light (50-80 MB), native Mac app, sequential download, JSON-RPC 2.0 | no categories or tags; 4.0.6 was blacklisted by trackers over a bug |
| Deluge 2.2 | libtorrent | daemon and thin clients, plugins | slow releases, sluggish with big libraries |
| BiglyBT | own Java | swarm merging, I2P/Tor, tags | Java memory, cluttered UI |
| Tixati | own, closed | swarm and bandwidth diagnostics | no macOS, slow to be whitelisted |
| rTorrent + ruTorrent/Flood | libtorrent (rakshasa) | 1,000+ torrents at flat cost, seedbox standard | hard to set up |
| Porla | libtorrent | headless, Lua workflows, several sessions | web only |
| rqbit | librqbit (Rust) | small, fast, HTTP API, library | not whitelisted, few seeder features |
| qui | drives qBittorrent | fast web UI over several qBittorrent instances, cross-seed | needs qBittorrent |

What this says: the engine people trust is libtorrent, the UI people want
is faster and cleaner than qBittorrent's, and the *arr ecosystem talks to
qBittorrent's Web API. qui exists because seeders want a better front end
over a trusted engine.

The layout everyone shares: a toolbar; a sidebar of filters (status,
category, tag, tracker, tracker status); a table of torrents with
optional columns (name, size, progress, status, seeds and peers as
"connected (total)", speeds, ETA, ratio, category, tags, added, tracker,
seeding time); bottom tabs (General, Trackers, Peers, HTTP sources,
Content, Speed); a status bar (connection, DHT nodes, free space, speeds,
alternative speeds).

### 1.2 Features, and which a private-tracker seeder needs (★)

- **Protocol:** ★ TCP and uTP, ★ encryption (MSE/PE), ★ magnet links,
  ★ v2 and hybrid torrents (BEP 52), ★ file and piece priority, ★ IPv6 and
  UDP trackers, DHT, PeX and LSD for public torrents, web seeds,
  super-seeding, sequential download.
- **Private trackers:** ★ honour the private flag (BEP 27: no DHT, PeX or
  LSD, only the torrent's trackers); ★ announce to every tracker in a tier
  and every tier; ★ ratio, seeding-time and inactive-time limits per
  torrent, category and globally; ★ force reannounce (all or one tracker),
  and reannounce when the address changes; ★ honest, stable announces
  (own peer-ID prefix, User-Agent, stable `key`, exact byte counts,
  `stopped` on exit); ★ tracker errors in plain sight; ★ cross-seeding (add
  at an existing path, skip the hash check); ★ a torrent creator with the
  private flag and `source`; ★ hit-and-run guards (never stop before the
  minimum seed time, warn before deleting).
- **Organisation:** ★ categories with save paths, ★ tags, ★ automatic
  management (move files when the category changes), watched folders, RSS
  with regex rules.
- **Bandwidth:** ★ global and alternative limits, a scheduler, per-torrent
  limits, ★ queueing.
- **Network:** ★ bind to an interface, proxy, IP filter. Never anonymous
  mode on private trackers.
- **Remote:** ★ a WebUI and ★ qBittorrent's v2 Web API, so Sonarr, Radarr,
  Prowlarr, autobrr and cross-seed work unchanged.
- **Files:** ★ incomplete folder and move on completion, ★ rename,
  ★ export .torrent, ★ recheck, relocate without downloading again.
- **Scale:** ★ 5,000+ torrents with a virtual table, fast resume, and a
  disk cache that stays at its size.

### 1.3 The whitelist problem

Most private trackers allow only listed clients, by peer-ID prefix
(`-qB5310-`) and User-Agent, often by version, and they fingerprint the
handshake too. A new client is not on any list, and spoofing another's ID
gets accounts banned. So:

1. Never spoof. Riptide gets its own prefix (for example `-RT0100-`) and
   an honest User-Agent.
2. Behave exactly like libtorrent where trackers look.
3. Publish a page for tracker staff (peer ID, User-Agent, BEPs, source, a
   build) and ask each tracker to list it.
4. Until then, **Riptide can drive the user's qBittorrent** over its Web
   API, as qui does: the same UI, with qBittorrent's whitelisted engine
   underneath. This is what makes Riptide usable on private trackers on
   day one.

### 1.4 Keeping the real connection out of the swarm

How qBittorrent does it: "Network interface" in Advanced binds
libtorrent's sockets to one adapter. When it goes down, traffic stops
rather than leaks, but recovery is weak (libtorrent #4412: DHT at zero,
dead trackers until the port changes). Leaks people hit: IPv6 when the
tunnel is IPv4 only, DNS through the system resolver, UPnP opening a port
on the home router, LSD on the LAN.

The way to do it right, per platform:

- **macOS:** pin every socket with `IP_BOUND_IF` / `IPV6_BOUND_IF` to the
  utun's index (`if_nametoindex` at runtime; utun numbers change). Binding
  only the source address is not enough on macOS's weak host model. Pick
  the VPN as "a utun with a routable address in this subnet", watch
  `State:/Network/Interface/*/IPv4` in SCDynamicStore and poll
  `getifaddrs` every second or two so a missed event still fails closed.
- **Linux:** `SO_BINDTODEVICE` (no root since kernel 5.7), check what
  actually got bound; a network namespace with only `wg0` is the strongest
  setup for people who want it.
- **DNS:** never `getaddrinfo`. An in-process resolver (hickory) on pinned
  sockets, pointed at the VPN's DNS, with no negative cache across
  reconnects.
- **Port forwarding:** NAT-PMP to the gateway for ProtonVPN (10.2.0.1, 60
  s lease, renew every 45 s; the port can change), PIA's HTTPS API
  (renew every 15 min), a static port for AirVPN. Mullvad has none since
  2023. Set the listen port from the answer, rebind, reannounce. Never
  fall back to UPnP on the LAN.
- **Kill switch:** the network layer runs only while the interface is up
  with the expected address; otherwise every socket closes and torrents
  stop. UPnP, LAN NAT-PMP and LSD are forced off while bound; IPv6 stays
  off unless the tunnel has a global IPv6 address. On reconnect: check
  the address, flush resolver caches, ask for the port, rebuild DHT,
  reannounce, then resume.
- **Leak check:** an HTTPS "what is my IP" over a pinned socket against
  one over the default route (they must differ), the address trackers
  (BEP 24) and DHT (BEP 42) report back, and ipleak.net's torrent address
  magnet on demand.
- **Built-in WireGuard (later):** boringtun or GotaTun with smoltcp would
  tunnel torrent traffic only, with no system VPN and no root, and fail
  closed by design. The risk is running hundreds of peer connections over
  a user-space TCP stack. SOCKS5 is a weak fallback: no inbound
  connections, and usually no UDP, so no uTP or DHT.

### 1.5 Rust crates for the engine

**librqbit 9.1** (Apache-2.0, pure Rust, active) is pleasant to embed and
already pins DHT, TCP, uTP, UDP trackers, LSD and UPnP sockets to a named
interface (`bind_device_name`: `IP_BOUND_IF` on macOS, `SO_BINDTODEVICE`
on Linux), with HTTP trackers through reqwest's `interface()`. But reading
its source shows it is not fit for private trackers yet:

- only the first tracker of a private torrent is used ("private trackers
  are not fully implemented");
- HTTP announces send `started` and never `completed` or `stopped`, so
  ratio and snatches are wrong; UDP repeats events;
- it reannounces at `min_interval`, which strict trackers call hammering;
- no encryption, no v2 torrents, no scrape, no queue, no ratio or seed-time
  limits; uTP is off by default; two open bugs lose pieces around pause;
- its `-rQ` peer ID is on no whitelist.

Fixing all of that is months of work in a fork.

**libtorrent-rasterbar 2.1** (BSD-3, released 2026-11-23) is what
qBittorrent, Deluge and seedboxes run: reference tracker behaviour (tiers,
all trackers, events, scrape, `trackerid`), the private flag, encryption,
uTP, v2 and hybrid, queueing and share limits, resume data, and
`outgoing_interfaces` / `listen_interfaces` by device name or address on
every platform. 2.1's `pread_disk_io` answers the 2.0 mmap memory
complaints. The Rust bindings on crates.io are dead or toy-sized, so we
would write a narrow cxx bridge (session and settings, add/remove,
handles, alerts as Rust enums, resume data, file priorities, stats): about
3-6 weeks and 2-4k lines of C++ shim, with Boost and CMake in the build.

Around the engine, all Rust:

| Need | Crate |
| --- | --- |
| Interfaces, spotting `utun*`/`wg*`/`tun*`, gateways | `netdev` 0.48 |
| Pinning sockets (IP_BOUND_IF, SO_BINDTODEVICE) | `socket2` 0.6 |
| NAT-PMP and PCP to the VPN gateway | `crab_nat` 0.8 |
| DNS on pinned sockets | `hickory-resolver` |
| Interface changes | SCDynamicStore on macOS, rtnetlink on Linux, plus polling |
| RSS and Atom | `feed-rs` 3.1 |
| Bencode, .torrent files, v1/v2 hashes | `bendy` 0.6, `hightorrent` |
| Peer client names | `tdyne-peer-id-registry` |

---

## 2. Recommendation

### 2.1 Engines behind one trait

Riptide's UI talks to an `Engine` trait (list torrents with stats, add,
remove, pause, set priorities, trackers, peers, files, settings, events).
Two engines, in this order:

1. **qBittorrent over its Web API (first).** Riptide drives the user's
   own qBittorrent (local or on a seedbox), as qui does. Day one it works
   on every private tracker the user is on, with no whitelist request and
   no ratio risk. Riptide still owns the VPN side: it sets qBittorrent's
   network interface, runs NAT-PMP to the VPN gateway and writes the
   forwarded port into qBittorrent's listen port, watches the interface,
   pauses everything when the VPN drops, and runs the leak check.
2. **libtorrent 2.1 in process (second).** The native engine, behind a
   cargo feature that is off in the Moonframe library. Riptide then pins
   every socket itself (peers, trackers, DHT, DNS), so the kill switch is
   enforced in one process instead of two. Ships with its own peer ID
   and a tracker-staff page to get whitelisted.

librqbit stays a candidate for public torrents and streaming later, not
for the private-tracker core.

### 2.2 Shape on Moonframe

- `crates/moonframe-torrent`: the native provider. Engine trait, the
  qBittorrent client, later the libtorrent bridge (feature `libtorrent`).
  Publishes `app.torrent`: torrents (only what the table shows, and
  diffs, so 5,000 rows stay cheap), counts per filter, the selected
  torrent's details, speeds, and the `vpn` state.
- `crates/moonframe-vpnbind` (or a module of the above): interface
  discovery and watching, socket pinning, NAT-PMP / PIA / static ports,
  resolver, leak check. Owns the `Protected / Blocked / Reconnecting /
  Port failed` state machine.
- `examples/riptide`: the app (`moonframe.toml` with a `[release]`
  table later). Mods: toolbar, filters sidebar, torrent table, details
  tabs, status bar, trackers page, settings, add-torrent dialog, a
  notification when the kill switch fires.
- New settings go through `scripts/check-features.py`'s `opt_in` list when
  the `libtorrent` feature lands.

### 2.3 Phases

1. **Read only, over qBittorrent.** Connect to a qBittorrent Web API;
   the main window (filters, virtual table, details tabs, status bar) and
   the trackers page from live data.
2. **Actions.** Add (file, magnet, drop, with category, tags, skip
   check), pause, resume, remove (with H&R warning), reannounce,
   categories and tags, limits, file priorities.
3. **VPN guard.** Interface picker and match rule, watcher, kill switch
   (pauses qBittorrent and sets its interface), the static port
   (AirVPN) first, then NAT-PMP and PIA, written into qBittorrent, leak check, the status bar pill.
4. **Native engine.** libtorrent bridge, sockets pinned by Riptide, own
   peer ID, tracker-staff page, whitelist requests. Import from
   qBittorrent (fastresume, categories, tags).
5. **Seeder extras.** Torrent creator (private, source), cross-seed
   matching, RSS rules, a qBittorrent-compatible Web API so *arr apps can
   talk to the native engine.
6. **Later.** Built-in WireGuard backend (boringtun or GotaTun with
   smoltcp), I2P, a menu bar extra with speeds.

---

## 3. Decided (2026-12-02)

1. **Engine order:** qBittorrent over its Web API first; the native
   engine comes after.
2. **Native engine:** libtorrent 2.1 through our own cxx bridge, not
   librqbit.
3. **VPN:** generic, any VPN that shows up as an interface. The user runs
   **AirVPN**, so the first port-forwarding method built is a **static
   port**: the user reserves it in AirVPN's Client Area and enters it once,
   and Riptide keeps the local listening port equal to it. NAT-PMP
   (ProtonVPN) and PIA's API come next, behind one `PortForward` trait
   (static, NAT-PMP, PIA, none), so the rest of the app never knows the
   provider. Riptide checks the port is reachable from outside through the
   tunnel, not just that it is set.
4. **Name:** Riptide.
