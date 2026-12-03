# Tabbench

Times switching between ten tabs of live terminals, frame by frame, against
a 120 Hz refresh (8.33 ms), whatever the display runs at.

```sh
just tabbench --foreground          # on this Mac: takes the focus for about a minute
just tabbench --switch-ms 250,33,8  # more switching phases
just tabbench -- --help             # every option
```

The recipe builds the app with the `profiler` feature, which keeps GPUI's
frame statistics, and `scripts/tabbench.py` runs it with folders of its
own: a private tmux server and herdr-core server, so the shells it starts
and the state it keeps never mix with yours, and are gone when it ends.

## What runs

- `mods/bench` draws a strip of ten tabs and the selected tab's terminal.
  Each tab is the `pane` mod mounted with its own id (`pane#t1` ...), as a
  tabbed workspace mounts one per tab.
- `providers/driver` picks the tab. It shows each tab once so every shell
  starts, types work into the shells with `hc send` (or `tmux send-keys`):
  `top`, a `yes` flood, colored listings, an agent-like stream, a dense
  static screen, a pager, then holds tab 1 and switches on a schedule
  (every 250 ms, then every 33 ms, as a held key repeats).
- The app appends the window's frame statistics to
  `MOONFRAME_FRAME_LOG` once a second; the script subtracts the lines at
  each phase's ends.

## Reading the table

| column | meaning |
| --- | --- |
| over 8.33ms | frames whose main-thread work missed a 120 Hz refresh |
| work | a frame's main-thread time, from its start to its submission |
| shown | time from a change (a switch, new output) to its frame on screen, display wait included |
| CPU | the app's processor time over the phase, % of one core |

`open` is each tab drawn for the first time, its shell starting; `idle`
is tab 1 (`top`) showing with every shell busy; `flood` and `colors` keep
a terminal printing as fast as it can on screen (`yes`, then a colored
flood).

## Where to run it

The window has to be on screen: macOS sends no frames to a covered or
minimized window, or while the screen saver runs (the script holds that off
with `caffeinate`). A run in the background on a busy desktop warns that
the window was not drawing.

A Sheprd VM runs it without taking your focus: copy
`target/release/moonframe`, `app/`, `examples/tabbench/`,
`scripts/tabbench.py` and `hc` (herdr-core) into one, keeping the layout,
and run `python3 -B scripts/tabbench.py --foreground` there with `hc` on
the `PATH`. Its display is 60 Hz and its GPU virtual, so read its work
times as a comparison between builds, not as what a real Mac does; for
120 Hz itself run on a ProMotion Mac, where `--overlay full` also paints
GPUI's own frame panel in the window.

macOS only: the workloads use macOS's `top`, `ls` and `base64`.
