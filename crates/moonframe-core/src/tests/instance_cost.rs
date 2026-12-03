//! What switching between tabs costs the workspace, each tab a mounted
//! instance as a tabbed app has: a timing, run by hand.

use {super::*, std::time::Instant};

#[test]
#[ignore = "a timing, run by hand: cargo test --release -p moonframe-core instance_cost -- --ignored --nocapture"]
fn switching_tabs_of_instances() {
    let bench = r#"
return mod {
  view = function(_, app)
    local tab = app.tab or 1
    local strip = {}
    for i = 1, 10 do
      table.insert(strip, ui.button { `{i}`, msg = { pick = i } })
    end
    return ui.column {
      ui.row(strip),
      ui.mount { "pane", id = `t{tab}`, props = { tab = tab } },
    }
  end,
}"#;
    let pane = r#"
return mod {
  init = function(previous) return previous or { opened = 0 } end,
  view = function(state, _, props)
    return ui.column { ui.text(`tab {props and props.tab or 0}`) }
  end,
}"#;
    let dir = app(&[("bench", bench), ("pane", pane)]);
    let mut workspace = Workspace::open(dir.path(), false);
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let mut times = Vec::new();
    let rounds: usize = std::env::var("ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(20);
    for round in 0..rounds {
        for tab in 1..=10_i64 {
            let started = Instant::now();
            workspace.set_host("tab", Data::Integer(tab));
            if round > 0 {
                times.push(started.elapsed());
            }
        }
    }
    times.sort();
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
    println!(
        "switch: p50 {:?}, p99 {:?}, max {:?}",
        at(0.5),
        at(0.99),
        at(1.0)
    );
}

#[test]
#[ignore = "a timing, run by hand: cargo test --release -p moonframe-core opening_the_starter -- --ignored --nocapture"]
fn opening_the_starter_app() {
    let starter = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app");
    let fastest = |open: &dyn Fn() -> Workspace| {
        (0..5)
            .map(|_| {
                let started = Instant::now();
                drop(open());
                started.elapsed()
            })
            .min()
            .unwrap_or_default()
    };
    let headless = fastest(&|| Workspace::open(starter.as_path(), false));
    let window =
        fastest(&|| Workspace::open_for_window(starter.as_path(), false, None, Default::default()));
    println!("open, fastest of 5: with demos {headless:?}, for a window {window:?}");
}
