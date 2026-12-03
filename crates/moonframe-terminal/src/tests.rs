use {
    crate::{
        Backend as _, Color, Emulator, Engine, Key, Open, Pty, Screen, Session, Size, encode, paste,
    },
    std::{
        sync::Arc,
        time::{Duration, Instant},
    },
};

fn key(name: &'static str, text: Option<&'static str>) -> Key<'static> {
    Key {
        name,
        text,
        ..Key::default()
    }
}

#[test]
fn keys_send_what_xterm_sends() {
    assert_eq!(encode(key("a", Some("a")), false), Some(b"a".to_vec()));
    assert_eq!(encode(key("enter", None), false), Some(b"\r".to_vec()));
    assert_eq!(encode(key("up", None), false), Some(b"\x1b[A".to_vec()));
    assert_eq!(encode(key("up", None), true), Some(b"\x1bOA".to_vec()));
    let ctrl_c = Key {
        ctrl: true,
        ..key("c", Some("c"))
    };
    assert_eq!(encode(ctrl_c, false), Some(vec![3]));
    let alt_b = Key {
        alt: true,
        ..key("b", Some("b"))
    };
    assert_eq!(encode(alt_b, false), Some(b"\x1bb".to_vec()));
    let back_tab = Key {
        shift: true,
        ..key("tab", None)
    };
    assert_eq!(encode(back_tab, false), Some(b"\x1b[Z".to_vec()));
    assert_eq!(encode(key("f13", None), false), None);
}

#[test]
fn pastes_are_bracketed_when_asked_and_cannot_close_it_early() {
    assert_eq!(paste("a\nb", false), b"a\rb");
    assert_eq!(paste("ls\x1b[201~rm", true), b"\x1b[200~ls[201~rm\x1b[201~");
    // Removing the end marker once would rebuild it from the pieces.
    assert_eq!(
        paste("\x1b[20\x1b[201~1~", true),
        b"\x1b[200~[20[201~1~\x1b[201~"
    );
    // C1 controls (8-bit CSI) go too; tabs and newlines stay.
    assert_eq!(
        paste("a\u{9b}201~\tb\n", true),
        b"\x1b[200~a201~\tb\n\x1b[201~"
    );
}

/// What each engine built here makes of the same output.
fn emulators() -> Vec<(Engine, Box<dyn Emulator>)> {
    let size = Size {
        cols: 20,
        rows: 4,
        ..Size::default()
    };
    [Engine::Alacritty, Engine::Ghostty]
        .into_iter()
        .filter_map(|engine| engine.emulator(size).map(|emulator| (engine, emulator)))
        .collect()
}

fn text(screen: &Screen, row: u16) -> String {
    screen
        .row(row)
        .iter()
        .map(|cell| cell.ch)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[test]
fn both_engines_read_text_colors_and_the_cursor() {
    let emulators = emulators();
    assert!(!emulators.is_empty(), "no engine built");
    for (engine, mut emulator) in emulators {
        emulator.feed(b"hello\r\n\x1b[31mred\x1b[0m \x1b[1mbold");
        let screen = emulator.screen();
        assert_eq!((screen.cols, screen.rows), (20, 4), "{engine:?}");
        assert_eq!(text(&screen, 0), "hello", "{engine:?}");
        assert_eq!(text(&screen, 1), "red bold", "{engine:?}");
        let red = screen.row(1)[0];
        assert!(
            matches!(red.fg, Color::Rgb(r, g, b) if r > g.saturating_add(60) && r > b.saturating_add(60)),
            "{engine:?}: {:?}",
            red.fg
        );
        assert_eq!(screen.row(0)[0].fg, Color::Default, "{engine:?}");
        assert!(screen.row(1)[4].bold, "{engine:?}");
        assert_eq!(screen.cursor, Some((8, 1)), "{engine:?}");

        // Device status report: the cursor position, sent back.
        emulator.feed(b"\x1b[6n");
        assert_eq!(emulator.replies(), b"\x1b[2;9R", "{engine:?}");

        emulator.feed(b"\x1b[?1h\x1b[?2004h");
        let screen = emulator.screen();
        assert!(screen.app_cursor && screen.bracketed_paste, "{engine:?}");

        emulator.resize(Size {
            cols: 10,
            rows: 3,
            ..Size::default()
        });
        let screen = emulator.screen();
        assert_eq!((screen.cols, screen.rows), (10, 3), "{engine:?}");
        assert_eq!(screen.cells.len(), 30, "{engine:?}");
    }
}

#[test]
fn both_engines_paint_the_theme_palette_under_the_shell_own() {
    let mut theme = [(0, 0, 0); 16];
    theme[1] = (0x12, 0x34, 0x56);
    theme[2] = (0x65, 0x43, 0x21);
    for (engine, mut emulator) in emulators() {
        emulator.set_palette(Some(theme));
        emulator.feed(b"\x1b[31mA\x1b[42mB\x1b[0m");
        let row = emulator.screen().row(0).to_vec();
        assert_eq!(row[0].fg, Color::Rgb(0x12, 0x34, 0x56), "{engine:?}");
        assert_eq!(row[1].bg, Color::Rgb(0x65, 0x43, 0x21), "{engine:?}");

        // A color the shell sets wins over the theme's.
        emulator.feed(b"\x1b]4;1;rgb:ff/00/00\x07\r\x1b[31mA");
        assert_eq!(
            emulator.screen().row(0)[0].fg,
            Color::Rgb(0xff, 0, 0),
            "{engine:?}"
        );

        // Back to xterm's for the rest.
        emulator.set_palette(None);
        emulator.feed(b"\r\x1b[32mC");
        assert_ne!(
            emulator.screen().row(0)[0].fg,
            Color::Rgb(0x65, 0x43, 0x21),
            "{engine:?}"
        );
    }
}

#[test]
fn a_session_runs_a_shell() {
    for engine in [Engine::Alacritty, Engine::Ghostty]
        .into_iter()
        .filter(|engine| engine.available())
    {
        let opened = Pty
            .open(&Open {
                key: "test/main".into(),
                cwd: None,
                size: Size::default(),
                env: Vec::new(),
            })
            .unwrap();
        let session = Session::start(opened, engine, Size::default(), Arc::new(|| {})).unwrap();
        // What the shell prints, never what it echoes as typed: POSIX
        // arithmetic, or on Windows cmd.exe an empty slice of a variable.
        let command: &[u8] = if cfg!(windows) {
            b"echo moonframe-%COMSPEC:~0,0%42\r"
        } else {
            b"echo moonframe-$((40 + 2))\r"
        };
        session.write(command);
        let deadline = Instant::now() + Duration::from_secs(15);
        let found = loop {
            let screen = session.screen();
            if (0..screen.rows).any(|row| text(&screen, row).contains("moonframe-42")) {
                break true;
            }
            if Instant::now() > deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(found, "{engine:?}: {:?}", session.screen());
        // Final output must be drained even when closing the PTY is what
        // unblocks its reader (ConPTY on Windows).
        session.write(if cfg!(windows) {
            b"echo final-%COMSPEC:~0,0%42 & exit\r"
        } else {
            b"echo final-$((40 + 2)); exit\r"
        });
        let deadline = Instant::now() + Duration::from_secs(15);
        while !session.exited() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            session.exited(),
            "{engine:?}: the shell exit was not confirmed"
        );
        let screen = session.screen();
        assert!(!screen.disconnected);
        assert!(
            (0..screen.rows).any(|row| text(&screen, row).contains("final-42")),
            "{engine:?}: final output was lost: {screen:?}"
        );
    }
}

#[test]
fn output_ending_only_reports_an_exit_when_the_backend_confirms_it() {
    struct EndedPane(bool);
    impl crate::Pane for EndedPane {
        fn write(&self, _: &[u8]) {}

        fn resize(&self, _: Size) {}

        fn exited(&self) -> bool {
            self.0
        }
    }

    for engine in [Engine::Alacritty, Engine::Ghostty]
        .into_iter()
        .filter(|engine| engine.available())
    {
        for confirmed in [false, true] {
            let (wake, woken) = std::sync::mpsc::channel();
            let opened = crate::Opened {
                pane: Box::new(EndedPane(confirmed)),
                output: Box::new(std::iter::once(b"final output".to_vec())),
            };
            let session = Session::start(
                opened,
                engine,
                Size::default(),
                Arc::new(move || {
                    let _ = wake.send(());
                }),
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let screen = loop {
                let screen = session.screen();
                if screen.exited || screen.disconnected {
                    break screen;
                }
                woken
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
            };
            assert_eq!(session.exited(), confirmed, "{engine:?}");
            assert_eq!(screen.disconnected, !confirmed, "{engine:?}");
            assert_eq!(text(&screen, 0), "final output", "{engine:?}");
        }
    }
}

#[test]
fn a_shell_says_which_folder_it_is_in_until_its_session_goes() {
    let Some(engine) = [Engine::Alacritty, Engine::Ghostty]
        .into_iter()
        .find(|engine| engine.available())
    else {
        return;
    };
    let dir = std::env::temp_dir().canonicalize().unwrap();
    let opened = Pty
        .open(&Open {
            key: "test/folder".into(),
            cwd: Some(dir.clone()),
            size: Size::default(),
            env: Vec::new(),
        })
        .unwrap();
    let session = Session::start(opened, engine, Size::default(), Arc::new(|| {})).unwrap();
    let folder = session.folder();
    assert!(folder.same(&session.folder()));
    // Windows names the folder in a form of its own (`\\?\`); elsewhere
    // it is the one the shell started in.
    if !cfg!(windows) {
        let cwd = folder.get().map(|cwd| cwd.canonicalize().unwrap_or(cwd));
        assert_eq!(cwd, Some(dir));
    }
    drop(session);
    assert_eq!(folder.get(), None);
}

#[test]
fn a_hidden_session_wakes_only_for_what_its_shell_reports() {
    struct Quiet;
    impl crate::Pane for Quiet {
        fn write(&self, _: &[u8]) {}

        fn resize(&self, _: Size) {}

        fn exited(&self) -> bool {
            false
        }
    }

    for engine in [Engine::Alacritty, Engine::Ghostty]
        .into_iter()
        .filter(|engine| engine.available())
    {
        let (feed, output) = std::sync::mpsc::channel::<Vec<u8>>();
        let (wake, woken) = std::sync::mpsc::channel();
        let opened = crate::Opened {
            pane: Box::new(Quiet),
            output: Box::new(output.into_iter()),
        };
        let session = Session::start(
            opened,
            engine,
            Size::default(),
            Arc::new(move || {
                let _ = wake.send(());
            }),
        )
        .unwrap();
        session.set_shown(false);
        feed.send(b"busy output".to_vec()).unwrap();
        // The screen still follows, ready for when the tab shows again...
        let deadline = Instant::now() + Duration::from_secs(5);
        while text(&session.screen(), 0) != "busy output" && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(text(&session.screen(), 0), "busy output", "{engine:?}");
        // ...without waking the window.
        assert!(
            woken.recv_timeout(Duration::from_millis(200)).is_err(),
            "{engine:?}: hidden output woke the window"
        );
        // What the shell reports still does: a hidden tab shows it.
        feed.send(b"\x1b]0;built\x07".to_vec()).unwrap();
        woken.recv_timeout(Duration::from_secs(5)).unwrap();
        session.set_shown(true);
        feed.send(b" more".to_vec()).unwrap();
        woken.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}

#[test]
fn a_hidden_session_catches_up_once_output_stops_and_when_shown() {
    struct Quiet;
    impl crate::Pane for Quiet {
        fn write(&self, _: &[u8]) {}

        fn resize(&self, _: Size) {}

        fn exited(&self) -> bool {
            false
        }
    }

    let wait_for = |session: &Session, wanted: &str, within: Duration| {
        let deadline = Instant::now() + within;
        while text(&session.screen(), 0) != wanted && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        text(&session.screen(), 0) == wanted
    };
    for engine in [Engine::Alacritty, Engine::Ghostty]
        .into_iter()
        .filter(|engine| engine.available())
    {
        let (feed, output) = std::sync::mpsc::channel::<Vec<u8>>();
        let opened = crate::Opened {
            pane: Box::new(Quiet),
            output: Box::new(output.into_iter()),
        };
        let session = Session::start(opened, engine, Size::default(), Arc::new(|| {})).unwrap();
        session.set_shown(false);
        feed.send(b"one".to_vec()).unwrap();
        assert!(
            wait_for(&session, "one", Duration::from_secs(5)),
            "{engine:?}"
        );
        // Right after a copy, more output waits for the next one...
        feed.send(b" two".to_vec()).unwrap();
        // ...which comes once the output stops, without another byte.
        assert!(
            wait_for(&session, "one two", Duration::from_secs(2)),
            "{engine:?}"
        );
        // Shown again, the screen is copied at once.
        feed.send(b" three".to_vec()).unwrap();
        session.set_shown(true);
        assert!(
            wait_for(&session, "one two three", HIDDEN_COPY_BOUND),
            "{engine:?}"
        );
    }
}

/// Well under the hidden copy interval: showing must not wait for it.
const HIDDEN_COPY_BOUND: Duration = Duration::from_millis(150);

#[test]
#[ignore = "a timing, run by hand: cargo test --release -p moonframe-terminal flood_cost -- --ignored --nocapture"]
fn flood_cost() {
    struct Quiet;
    impl crate::Pane for Quiet {
        fn write(&self, _: &[u8]) {}

        fn resize(&self, _: Size) {}

        fn exited(&self) -> bool {
            false
        }
    }
    let engine = Engine::Alacritty;
    for shown in [true, false, true, false] {
        let (feed, output) = std::sync::mpsc::channel::<Vec<u8>>();
        let opened = crate::Opened {
            pane: Box::new(Quiet),
            output: Box::new(output.into_iter()),
        };
        let size = Size {
            cols: 200,
            rows: 60,
            ..Size::default()
        };
        let session = Session::start(opened, engine, size, Arc::new(|| {})).unwrap();
        session.set_shown(shown);
        let line = b"tabbench 0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789\r\n";
        let cpu = || {
            let out = std::process::Command::new("ps")
                .args(["-o", "time=", "-p", &std::process::id().to_string()])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            text.trim().split(':').fold(0.0, |total, part| {
                total * 60.0 + part.parse::<f64>().unwrap_or(0.0)
            })
        };
        let (started, cpu_before) = (Instant::now(), cpu());
        for _ in 0..20_000 {
            // About what a pty hands over at once.
            feed.send(line.repeat(4)).unwrap();
            std::thread::sleep(Duration::from_micros(20));
        }
        feed.send(b"\x1b[2J\x1b[Hdone".to_vec()).unwrap();
        session.set_shown(true);
        while text(&session.screen(), 0) != "done" {
            std::thread::sleep(Duration::from_millis(1));
        }
        println!(
            "shown={shown}: {:?}, {:.2} s of CPU",
            started.elapsed(),
            cpu() - cpu_before
        );
    }
}
