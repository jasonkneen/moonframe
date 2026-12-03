//! The command line every app on Moonframe takes: the window, `--check`,
//! `--catalogue`, and the `mod`, `app`, `init` and `bundle` commands.

use {
    crate::{
        app::MoonframeApp,
        backends::Backends,
        launch::{AppSource, Moonframe},
        packages,
        paths::{self, Folders},
        profiles,
    },
    gpui_kit::{
        AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions,
        component::{ActiveTheme as _, Root},
        point, px, size,
    },
    moonframe_core::{AppLayer, Chrome, Roots, Titlebar, Workspace},
    std::{
        fs,
        path::{Path, PathBuf},
        process::ExitCode,
        sync::{Arc, atomic::Ordering},
    },
};

const USAGE: &str = "\
moonframe: a window laid out by Luau modules

Usage: moonframe [OPTIONS] [DIR]
       moonframe [--user DIR] [--profile NAME] mod <COMMAND>
                                         install and share mods; see `mod help`
       moonframe [--user DIR] app <COMMAND>
                                         install whole apps as profiles; see `app help`
       moonframe [--user DIR] [--profile NAME] history [COMMAND]
                                         undo and redo changes to your folder;
                                         see `history help`
       moonframe [--user DIR] [--profile NAME] doctor [--fix | --rollback]
                                         find what in your folder breaks the app,
                                         and move it aside; see `doctor help`
       moonframe [--profile NAME] mockup check|render|page|open|close FILE
                                         draw ideas for a UI with the app's own
                                         components; see `mockup help`
       moonframe [--profile NAME] variants new|check|draw|page|open|watch|try|apply DIR
                                         versions of the whole app side by side, each
                                         drawn as the real app; see `variants help`
       moonframe init [DIR] [--name NAME] [--path CHECKOUT]
                                         start an app of your own on the Moonframe
                                         library, or add one to a crate; see `init help`
       moonframe [--profile NAME] pane new [--agent NAME] [--cwd DIR] [PROMPT...]
                                         open a terminal tab in the running window,
                                         with an agent in it; see `pane help`
       moonframe bundle [--dist DIR] [OUT]
                                         build this app's bundle (for apps on the
                                         library; the starter's is `just bundle`)

  DIR           the built-in app folder: main.luau, style.luau, mods/, providers/
                (default: Contents/Resources/app in the bundle, else app
                beside the executable, else ./app)

The user's folder goes over it: a mod or provider there replaces the
built-in one of the same name, a main.luau replaces the shell, and a
style.luau is merged over the built-in one. Packages installed with
`moonframe mod install` go between the two.

Options:
  --user DIR    the user's folder (default: $XDG_CONFIG_HOME/moonframe,
                or ~/.config/moonframe)
  --no-user     the built-in app alone
  --profile NAME
                run the profile NAME: another app, kept in profiles/NAME in
                the user's folder, often one installed with `moonframe app
                install`. Its packages and mods are its own; only your
                style.luau and theme follow you into it
  --check       load every module, report problems, and exit without a window
  --release     Developer Mode off for this run: no Components…, Inspect
                Element, or Reload Modules (Developer Mode in the app menu
                switches it, and is kept)
  --dev         Developer Mode on for this run
  --background  open the window without bringing the app forward (for
                screenshots and scripts while someone is working)
  --component NAME
                open the components window on NAME as well
  --preview-only
                with --component, show only NAME's preview, filling the
                components window (for screenshots of it)
  --catalogue   print the component catalogue (markdown) and exit; fails if a
                component is broken or says nothing of when to use it
  -h, --help    show this help";

struct Args {
    folders: Folders,
    /// The host's selected source checkout, never its embedded-file cache.
    checkout: Option<PathBuf>,
    check: bool,
    /// Open without activating the app or focusing its window.
    background: bool,
    /// The components window shows the chosen preview alone.
    preview_only: bool,
    /// `--release`, or `--dev` (`Some(false)`); else as the bundle says.
    release: Option<bool>,
    catalogue: bool,
    component: Option<String>,
    /// The words after `mod`, for the package manager.
    packages: Option<Vec<String>>,
    /// The words after `app`, for profiles.
    apps: Option<Vec<String>>,
    /// The words after `history`, to undo changes to the folder.
    history: Option<Vec<String>>,
    /// The words after `doctor`, to find broken files in the folder.
    doctor: Option<Vec<String>>,
    /// The words after `mockup`, to draw ideas from the components.
    mockup: Option<Vec<String>>,
    /// The words after `variants`, to compare versions of the whole app.
    variants: Option<Vec<String>>,
    /// The words after `init`, to start an app on the library.
    init: Option<Vec<String>>,
    /// The words after `bundle`, to bundle an app on the library.
    bundle: Option<Vec<String>>,
    /// The words after `pane`, for the running window.
    panes: Option<Vec<String>>,
}

fn usage() -> &'static str {
    if cfg!(feature = "sealed") {
        "Usage: moonframe [--check] [--no-user | --user DIR] [--background]\n\n\
         This sealed executable runs only its bundled app. Settings and state\n\
         persist, but user source overlays and development tools are unavailable.\n\
         Rebuild the app to add capabilities removed from this executable."
    } else {
        USAGE
    }
}

fn parse_args(
    host: Option<&AppSource>,
    keep: &[String],
    project: Option<&Path>,
) -> Result<Option<Args>, String> {
    let mut builtin = None;
    let mut user = paths::user();
    let bundled = paths::bundled();
    let mut check = false;
    let mut catalogue = false;
    let mut background = false;
    let mut preview_only = false;
    let mut release = None;
    let mut component = None;
    let mut packages = None;
    let mut apps = None;
    let mut init = None;
    let mut history = None;
    let mut doctor = None;
    let mut mockup = None;
    let mut variants = None;
    let mut child = crate::variants::Child::default();
    let mut bundle = None;
    let mut panes = None;
    let mut profile = None;
    let mut args = std::env::args().skip(1).collect::<Vec<_>>().into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--catalogue" => catalogue = true,
            "--background" => background = true,
            "--preview-only" => preview_only = true,
            "--release" => release = Some(true),
            "--dev" => release = Some(false),
            "--component" => component = Some(args.next().ok_or("--component needs a name")?),
            "--user" => {
                user = Some(PathBuf::from(args.next().ok_or("--user needs a folder")?));
            },
            "--no-user" => user = None,
            "--profile" => {
                let name = args.next().ok_or("--profile needs a name")?;
                if !packages::valid_name(&name) {
                    return Err(format!(
                        "`{name}` is not a profile name: use a-z, 0-9, - and _"
                    ));
                }
                profile = Some(name);
            },
            "-h" | "--help" => return Ok(None),
            flag if crate::variants::Child::owns(flag) => {
                child.take(flag, args.next())?;
            },
            flag if flag.starts_with('-') => return Err(format!("unknown option: {flag}")),
            "mod" | "mods" if builtin.is_none() => {
                packages = Some(args.by_ref().collect());
            },
            "history" if builtin.is_none() => history = Some(args.by_ref().collect()),
            "doctor" if builtin.is_none() => doctor = Some(args.by_ref().collect()),
            // Like `app`, a folder's name too: the command only before its words.
            "mockup" | "mockups" if builtin.is_none() => {
                let rest: Vec<String> = args.by_ref().collect();
                if rest
                    .first()
                    .is_some_and(|word| crate::mockup::COMMANDS.contains(&word.as_str()))
                {
                    mockup = Some(rest);
                } else {
                    builtin = Some(PathBuf::from(&arg));
                    args = rest.into_iter();
                }
            },
            // Like `app`, a folder's name too: the command only before its words.
            "variants" | "variant" if builtin.is_none() => {
                let rest: Vec<String> = args.by_ref().collect();
                if rest
                    .first()
                    .is_some_and(|word| crate::variants::COMMANDS.contains(&word.as_str()))
                {
                    variants = Some(rest);
                } else {
                    builtin = Some(PathBuf::from(&arg));
                    args = rest.into_iter();
                }
            },
            // After DIR, as an agent runs it with the check command's
            // folders: `moonframe --user U DIR variants open X`.
            "variants" | "variant" if variants.is_none() => {
                let rest: Vec<String> = args.by_ref().collect();
                if !rest
                    .first()
                    .is_some_and(|word| crate::variants::COMMANDS.contains(&word.as_str()))
                {
                    return Err(format!("unexpected argument: {arg}"));
                }
                variants = Some(rest);
            },
            "init" if builtin.is_none() => init = Some(args.by_ref().collect()),
            "bundle" if builtin.is_none() => bundle = Some(args.by_ref().collect()),
            "pane" | "panes" if builtin.is_none() => panes = Some(args.by_ref().collect()),
            // `app` is also the app folder's usual name (`moonframe app`),
            // so it is the command only before one of its words.
            "app" | "apps" if builtin.is_none() => {
                let rest: Vec<String> = args.by_ref().collect();
                if rest
                    .first()
                    .is_some_and(|word| profiles::COMMANDS.contains(&word.as_str()))
                {
                    apps = Some(rest);
                } else {
                    builtin = Some(PathBuf::from(&arg));
                    args = rest.into_iter();
                }
            },
            path if builtin.is_none() => builtin = Some(PathBuf::from(path)),
            extra => return Err(format!("unexpected argument: {extra}")),
        }
    }
    if cfg!(feature = "sealed") {
        if bundle.is_some() {
            return Err("a sealed executable cannot build app bundles".to_owned());
        }
        let app = bundled
            .as_ref()
            .ok_or("a sealed executable must run inside its app bundle")?;
        if builtin.is_some() || profile.as_ref().is_some_and(|name| name != &app.name) {
            return Err("a sealed executable only runs its bundled app".to_owned());
        }
    }
    if !cfg!(feature = "studio")
        && (init.is_some()
            || apps.is_some()
            || packages.is_some()
            || history.is_some()
            || doctor.is_some()
            || mockup.is_some()
            || variants.is_some()
            || catalogue
            || component.is_some()
            || preview_only
            || release == Some(false))
    {
        return Err(
            "this build does not include development tools or package installation".to_owned(),
        );
    }
    child.start();
    // An app on the library: DIR is its own folder, over the toolbox.
    let (builtin, host, checkout) = match host {
        Some(source) => {
            let selected = builtin.or_else(|| paths::resources().map(|dir| dir.join("app")));
            let checkout = crate::branch_bar::host_dir(source, selected.as_deref(), project);
            let app = selected.unwrap_or_else(|| crate::embed::host_app(source));
            (
                crate::embed::toolbox_folder(),
                Some(AppLayer {
                    path: app,
                    keep: keep.to_vec(),
                }),
                checkout,
            )
        },
        None => (builtin.unwrap_or_else(crate::embed::builtin), None, None),
    };
    Ok(Some(Args {
        checkout,
        folders: Folders {
            builtin,
            host,
            user,
            profile: profile.or_else(|| bundled.as_ref().map(|bundle| bundle.name.clone())),
            bundled,
        },
        check,
        catalogue,
        background,
        preview_only,
        release,
        component,
        packages,
        apps,
        history,
        doctor,
        mockup,
        variants,
        init,
        bundle,
        panes,
    }))
}

/// Runs `run` with the stack views are read on: 8 MiB, the main thread's
/// on macOS and Linux. Windows gives its main thread 1 MiB, which a debug
/// build's frames reading a deep view (an example app, in CI) outgrow.
fn on_a_view_stack(run: impl FnOnce() -> ExitCode + Send + 'static) -> ExitCode {
    std::thread::Builder::new()
        .name("check".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(run)
        .ok()
        .and_then(|thread| thread.join().ok())
        .unwrap_or(ExitCode::FAILURE)
}

/// Each problem loading `roots`, with what it is in.
pub(crate) fn problems(roots: Roots) -> Vec<(String, String)> {
    let workspace = crate::capabilities::open(roots.clone(), false, None);
    problems_in(&workspace, &roots)
}

fn problems_in(workspace: &Workspace, roots: &Roots) -> Vec<(String, String)> {
    problems_with(
        workspace,
        roots,
        &moonframe_providers::Capabilities::default(),
    )
}

fn problems_with(
    workspace: &Workspace,
    roots: &Roots,
    capabilities: &moonframe_providers::Capabilities,
) -> Vec<(String, String)> {
    let mut problems: Vec<(String, String)> = workspace
        .problems()
        .into_iter()
        .map(|(name, error)| (name.to_owned(), error.to_string()))
        .collect();
    problems.extend(
        moonframe_providers::check_with(roots, capabilities)
            .into_iter()
            .map(|(name, error)| (format!("provider {name}"), error.to_string())),
    );
    problems
}

/// Loads every module headlessly: what an agent runs after an edit.
fn check(roots: Roots, capabilities: moonframe_providers::Capabilities) -> ExitCode {
    let workspace = crate::capabilities::open(roots.clone(), false, None);
    let mut problems = problems_with(&workspace, &roots, &capabilities);
    // What the open window hit drawing with its real state and data, which
    // this headless load cannot see.
    let seen = crate::live::seen(&roots);
    problems.extend(
        seen.problems
            .iter()
            .map(|problem| match problem.split_once(": ") {
                Some((name, error)) => (name.to_owned(), error.to_owned()),
                None => (problem.clone(), String::new()),
            }),
    );
    if seen.behind > 0 {
        eprintln!(
            "note: the open window has not reloaded the newest edit yet; run the check again"
        );
    }
    if problems.is_empty() {
        let mods = workspace.mod_names().collect::<Vec<_>>();
        let providers = moonframe_providers::names(&roots);
        let components: Vec<&str> = workspace
            .components()
            .iter()
            .map(|component| component.name.as_str())
            .collect();
        println!(
            "ok: {} (shell + {} mods: {}; {} providers: {}; {} components: {})",
            workspace.roots(),
            mods.len(),
            mods.join(", "),
            providers.len(),
            providers.join(", "),
            components.len(),
            components.join(", ")
        );
        if seen.windows > 0 {
            println!("ok: the open window draws it with its real state and data, without problems");
        }
        return ExitCode::SUCCESS;
    }
    for (name, error) in problems {
        eprintln!("{name}: {error}");
    }
    ExitCode::FAILURE
}

/// Prints the catalogue the `moonframe-components` skill is made of.
fn catalogue(roots: Roots) -> ExitCode {
    let workspace = crate::capabilities::open(roots, false, None);
    let components = workspace.components();
    let mut failed = false;
    for component in components {
        if let Err(error) = &component.preview {
            eprintln!("components/{}: {error}", component.path_name());
            failed = true;
        }
        if component.when.is_empty() {
            eprintln!(
                "components/{}: say `when` to use it, for the catalogue",
                component.path_name()
            );
            failed = true;
        }
    }
    if failed {
        return ExitCode::FAILURE;
    }
    print!("{}", moonframe_core::catalogue(components));
    ExitCode::SUCCESS
}

/// The window's frame for what the shell asks. GPUI takes it only when it
/// opens a window, so a change to the shell's `window` waits for a restart.
///
/// A hidden title bar puts the layout under the transparent title bar with
/// the traffic lights over it on macOS, and drops the system frame on
/// Windows and Linux (client-side decorations, where the compositor allows:
/// gpui-component's `Root` then draws the resize edges and shadow). The
/// layout moves the window from its `drag = true` stacks, so AppKit must
/// not take the title bar's clicks for itself.
pub(crate) fn framed(chrome: Chrome) -> WindowOptions {
    let hidden = chrome.titlebar == Titlebar::Hidden;
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: None,
            appears_transparent: hidden,
            traffic_light_position: chrome
                .traffic_lights
                .filter(|_| hidden)
                .map(|(x, y)| point(px(x), px(y))),
        }),
        window_decorations: hidden.then_some(WindowDecorations::Client),
        app_owns_titlebar_drag: hidden,
        ..Default::default()
    }
}

/// What `Moonframe::run` does.
pub(crate) fn main(mut launch: Moonframe) -> ExitCode {
    // An MCP server speaks on stdout: before anything else can print.
    if let Some(code) = crate::mcp::run_if_asked() {
        return code;
    }
    #[cfg(all(feature = "diagram", any(feature = "acp", feature = "chat")))]
    crate::mcp::offer();
    {
        use tracing_subscriber::{
            Layer as _, layer::SubscriberExt as _, util::SubscriberInitExt as _,
        };
        // `RUST_LOG` (else the app's filter) says what reaches stderr; the
        // app's own layers see every event and filter for themselves.
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(&launch.log));
        // An empty list of layers tells tracing its most verbose level is
        // OFF, which turns every event off, the perf log's included: add
        // the app's layers only when it has some.
        let layers = std::mem::take(&mut launch.log_layers);
        tracing_subscriber::registry()
            .with((!layers.is_empty()).then_some(layers))
            .with(
                tracing_subscriber::fmt::layer()
                    .with_writer(std::io::stderr)
                    .with_filter(filter),
            )
            .init();
    }
    // The app's tokio runtime, else the one `run` is called in
    // (`#[tokio::main]`), for async providers and views.
    #[cfg(feature = "tokio")]
    if let Some(runtime) = launch
        .runtime
        .clone()
        .or_else(|| moonframe_providers::tokio::runtime::Handle::try_current().ok())
        && !moonframe_providers::set_runtime(runtime)
    {
        tracing::warn!(
            "a current-thread tokio runtime would never run beside the window; using one of Moonframe's own"
        );
    }
    let name = &launch.identity.name;
    if !packages::valid_name(name) {
        eprintln!("`{name}` cannot name an app: use a-z, 0-9, - and _");
        return ExitCode::from(2);
    }
    let _ = crate::IDENTITY.set(launch.identity.clone());
    // Embedded miniapps wait for the cache, which the identity names.
    let unwritten = launch.entries.set_files_dir(paths::cache().join("entries"));
    if !unwritten.is_empty() {
        for error in unwritten {
            eprintln!("{error}");
        }
        return ExitCode::FAILURE;
    }
    if let Ok(dir) = std::env::current_dir() {
        // Terminals start here, and the explorer shows its project.
        moonframe_providers::set_launch_dir(&dir);
    }
    if let Some(resources) = paths::resources() {
        moonframe_providers::set_payload(&resources.join("payload"));
    }
    let host = launch.app.as_ref().filter(|_| launch.identity.hosted);
    if launch.identity.hosted && host.is_none() {
        eprintln!("{name}: the app names no folder: call `Moonframe::app_dir` or `embedded_app`");
        return ExitCode::from(2);
    }
    let args = match parse_args(host, &launch.keep, launch.project.as_deref()) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{}", branded(usage()));
            return ExitCode::SUCCESS;
        },
        Err(message) => {
            eprintln!("{message}\n\n{}", branded(usage()));
            return ExitCode::from(2);
        },
    };
    if cfg!(feature = "studio")
        && let Some(words) = &args.init
    {
        return crate::init::run(words);
    }
    // Packaging copies this executable, so hosts without developer tools
    // must be able to bundle themselves too.
    if !cfg!(feature = "sealed")
        && let Some(words) = &args.bundle
    {
        return crate::bundle::run(&args.folders, words);
    }
    let folders = args.folders;
    let editable_entries = crate::agent_entries::selected(&launch.entries, folders.user.as_deref());
    paths::set_user_folder(folders.user.clone());
    let _ =
        crate::CRASH_DIR.set(paths::state(folders.profile.as_deref()).with_extension("crashes"));
    if cfg!(feature = "crash") {
        crate::crash::install(
            crate::crash_dir(),
            format!("{} {}", launch.identity.title, launch.identity.version),
        );
    }
    if cfg!(feature = "studio")
        && let Some(words) = &args.apps
    {
        let Some(user) = &folders.user else {
            eprintln!(
                "{} app: profiles go in the user's folder; drop --no-user",
                paths::name()
            );
            return ExitCode::from(2);
        };
        return profiles::run(user, words);
    }
    if let (Some(name), Some(user), None) = (&folders.profile, &folders.user, &folders.bundled)
        && !paths::profile(user, name).is_dir()
    {
        eprintln!(
            "{app}: no profile `{name}` in {}; `{app} app list` shows them, \
             `{app} app install` adds one",
            user.display(),
            app = paths::name(),
        );
        return ExitCode::from(2);
    }
    if let Some(words) = &args.panes {
        // A window without the user's folder takes no requests.
        let Some(user) = &folders.user else {
            eprintln!(
                "{} pane: panes open in a window with the user's folder; drop --no-user",
                paths::name()
            );
            return ExitCode::from(2);
        };
        return crate::panes::run(user, folders.profile.as_deref(), &folders.title(), words);
    }
    if cfg!(feature = "studio")
        && let Some(words) = &args.packages
    {
        let Some(own) = folders.own() else {
            eprintln!(
                "{} mod: packages go in the user's folder; drop --no-user",
                paths::name()
            );
            return ExitCode::from(2);
        };
        return packages::run(&own, words);
    }
    if cfg!(feature = "studio")
        && let Some(words) = &args.history
    {
        let paths = editable_entries
            .iter()
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>();
        return crate::history::run(&folders, &paths, words);
    }
    if cfg!(feature = "studio")
        && let Some(words) = args.doctor
    {
        let entries = launch.entries.clone();
        let paths = editable_entries
            .iter()
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>();
        return on_a_view_stack(move || crate::doctor::run(&folders, &entries, &paths, &words));
    }
    if cfg!(feature = "studio")
        && let Some(words) = args.mockup
    {
        let roots = launch.entries.apply(folders.roots());
        let own = folders.own();
        return on_a_view_stack(move || crate::mockup::run(&roots, own.as_deref(), &words));
    }
    if cfg!(feature = "studio")
        && let Some(words) = args.variants
    {
        let roots = launch.entries.apply(folders.roots());
        return crate::variants::run(&roots, folders.own().as_deref(), &words);
    }
    if args.check {
        let roots = launch.entries.apply(folders.roots());
        return on_a_view_stack(move || check(roots, launch.providers.capabilities));
    }
    if cfg!(feature = "studio") && args.catalogue {
        let roots = folders.roots();
        return on_a_view_stack(move || catalogue(roots));
    }

    crate::branch_bar::init(launch.identity.hosted, args.checkout.as_deref());

    // The user's folder, or the bundled app's profile in it, exists from
    // the first run, so it is watched and easy to find.
    if let Some(own) = folders.own()
        && let Err(error) = fs::create_dir_all(&own)
    {
        tracing::warn!("cannot create {}: {error}", own.display());
    }
    // Developer Mode (Components, Inspect Element, the Developer tools,
    // Reload Modules) is on until the user turns it off in the app menu,
    // in every build: changing the app as it runs is what Moonframe is
    // for. `--release` and `--dev` override the choice for this run. An
    // app that must never show the tools leaves out the `studio` feature.
    let developer_file =
        paths::state(folders.profile.as_deref()).with_file_name(match &folders.profile {
            Some(profile) => format!("developer-{profile}"),
            None => "developer".to_owned(),
        });
    let chosen = crate::developer_choice(&developer_file).map(|on| !on);
    let _ = crate::DEVELOPER_FILE.set(developer_file);
    crate::RELEASE.store(
        args.release.or(chosen).unwrap_or_default(),
        Ordering::Relaxed,
    );
    let _ = crate::TITLE.set(crate::variants::title(folders.title()));
    #[cfg(feature = "updates")]
    {
        let _ = crate::update::SOURCE.set(folders.updates());
        crate::update::load_beta(folders.profile.as_deref());
    }
    crate::dock::set_name(&crate::title());
    tracing::info!(
        "starting {} ({}{}) on {}",
        crate::title(),
        folders.app_id(),
        if crate::release() {
            ", release"
        } else {
            ""
        },
        folders.roots()
    );
    let icon = folders.icon();
    let background = args.background;
    crate::BACKGROUND.store(background, Ordering::Relaxed);
    crate::PREVIEW_ONLY.store(args.preview_only, Ordering::Relaxed);
    let _ = crate::RUNNING_ID.set(folders.app_id());
    if let Some(installed) = folders.installed() {
        moonframe_providers::set_installed(installed);
    }
    let hints = std::mem::take(&mut launch.agent);
    let mut editable = folders.editable(hints.guide, hints.check);
    crate::agent_entries::append(&mut editable, &editable_entries);
    moonframe_providers::set_editable(editable);
    if let Some(profile) = &folders.profile {
        moonframe_providers::set_profile(profile);
    }
    let component = args.component.filter(|_| !crate::release());
    let (natives, views) = (launch.natives, launch.views);
    let panel = launch.panel.take();
    // Where the main window was, read before the window opens; only with
    // the user's folder, as the rest of what the app keeps.
    let placement = folders
        .user
        .as_ref()
        .filter(|_| !crate::variants::running())
        .map(|_| {
            let path = crate::placement::file(folders.profile.as_deref());
            let saved = crate::placement::load(&path);
            (path, saved)
        });
    let application =
        gpui_kit::application().with_assets(crate::assets::Assets::new(launch.assets));
    crate::app::links::listen(&application, folders.schemes());
    if panel.is_some() {
        crate::panel::listen(&application);
    }
    application.run(move |cx| {
        crate::app::list_fonts_ahead(cx);
        gpui_kit::init(cx);
        crate::actions::bind_keys(cx);
        crate::variants::start(cx);
        crate::host_menus::install(&[], cx);
        // A panel app has no Dock icon, from before its window opens.
        if let Some(owner) = &panel {
            crate::panel::start(owner, cx);
        }
        let panel = crate::panel::on();
        cx.on_action(|_: &crate::actions::Quit, cx| crate::app::guard::quit(cx));
        cx.on_window_closed(|cx, id| {
            crate::video::window_closed(id);
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        // Each mod's state and the topics come back from the last run:
        // from herdr-core when it runs here, else SQLite, each profile
        // its own. Only with the user's folder: `--no-user` runs
        // (checks, screenshots) start fresh and keep nothing.
        // A variant run (`moonframe variants`) keeps nothing, and its
        // terminals are its own shells, never the app's kept ones.
        let namespace = paths::namespace(folders.profile.as_deref());
        let backends = Arc::new(if crate::variants::running() {
            Backends::local(&namespace)
        } else {
            Backends::for_app(&namespace)
        });
        let persist = folders
            .user
            .as_ref()
            .filter(|_| !crate::variants::running())
            .and_then(|_| crate::persist::open(&backends, folders.profile.as_deref()));
        // The shell says what window it wants, so it loads first.
        let mut workspace = crate::capabilities::open(
            launch.entries.apply(folders.roots()),
            cx.theme().is_dark(),
            persist,
        );
        workspace.set_host("renderer", moonframe_core::Data::from("gpui"));
        if let Some(report) = &launch.providers.on_entry_status {
            workspace.on_entry_status(report.clone());
        }
        if let Some(report) = &launch.view_diagnostics {
            workspace.on_view_diagnostic(report.clone());
        }
        workspace.share_views(launch.entries.clone());
        let mut provider_options = launch.providers.clone();
        provider_options.state_dir = folders
            .user
            .as_ref()
            .map(|_| paths::state(folders.profile.as_deref()).with_file_name("entry-providers"));
        // The hosts mods granted providers' `http`, kept beside them, and
        // the capabilities turned off as packages were installed.
        if folders.user.is_some() {
            provider_options.http_grants = moonframe_providers::HttpGrants::open(
                paths::state(folders.profile.as_deref()).with_file_name("http-grants.json"),
            );
        }
        if let Some(own) = folders.own() {
            provider_options.capability_choices =
                moonframe_providers::CapabilityChoices::in_folder(&own)
                    .with_packages(packages::package_folders(&own));
            // Providers' `storage`, and `secrets` where there is no keyring.
            provider_options.data_dir =
                Some(paths::state(folders.profile.as_deref()).with_file_name("provider-data"));
        }
        let chrome = workspace.chrome();
        // What every main window shares: the providers first.
        crate::app::Hub::install(
            &workspace,
            natives,
            crate::app::Launch {
                entries: launch.entries.clone(),
                view_diagnostics: launch.view_diagnostics.clone(),
                providers: provider_options,
                folders: folders.clone(),
                backends: backends.clone(),
                views: views.clone(),
                chrome,
                windows: launch.windows.clone(),
            },
            cx,
        );
        // A panel hangs under its item: no place to remember.
        let placement = placement.filter(|_| chrome.remember && !panel);
        // The shell's size if it asks, kept within the screen.
        let (width, height) = crate::variants::size_asked()
            .or(chrome.size)
            .unwrap_or((1280., 820.));
        let screen = cx.primary_display().map(|display| display.bounds().size);
        let (width, height) = match screen {
            Some(screen) => (
                width.min(f32::from(screen.width) - 40.),
                height.min(f32::from(screen.height) - 60.),
            ),
            None => (width, height),
        };
        // A live variant's cell in the grid; else where the window last
        // was, if it still fits a screen; else the shell's size, centered.
        let cell =
            crate::variants::place(cx.primary_display().map(|display| display.visible_bounds()));
        let (window_bounds, display_id) = match cell {
            Some(cell) => (WindowBounds::Windowed(cell), None),
            None => placement
                .as_ref()
                .and_then(|(_, saved)| crate::placement::reopen(saved.as_ref()?, cx))
                .map_or_else(
                    || {
                        let size = size(px(width), px(height));
                        (
                            WindowBounds::Windowed(Bounds::centered(None, size, cx)),
                            None,
                        )
                    },
                    |(bounds, display)| (bounds, Some(display)),
                ),
        };
        // A live variant's cell can be smaller than an app window may be.
        let smallest = if cell.is_some() {
            (160., 100.)
        } else {
            (640., 400.)
        };
        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            display_id,
            window_min_size: Some(size(px(smallest.0), px(smallest.1))),
            app_id: Some(crate::app_id()),
            focus: !background && !panel,
            show: !panel && !crate::variants::hidden(),
            ..framed(chrome)
        };
        let opened = cx.open_window(options, |window, cx| {
            if panel {
                crate::panel::attach(window, cx);
            }
            let view = cx.new(|cx| {
                let mut app = MoonframeApp::new(
                    workspace,
                    chrome,
                    folders.clone(),
                    backends,
                    views,
                    window,
                    cx,
                );
                if let Some(name) = &component {
                    app.show_component(name, cx);
                }
                app
            });
            let kept = placement.map(|(path, _)| path);
            let view = cx.new(|cx| crate::app::MainWindow::new(view, kept, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        });
        if let Err(error) = opened {
            eprintln!("{}: unable to open a window: {error}", paths::name());
            cx.quit();
        }
        if !background && !panel {
            cx.activate(true);
        }
        // After the window: nothing waits for it, and it takes a while.
        if let Err(problem) = crate::dock::set_icon(icon.as_deref()) {
            tracing::warn!("{problem}");
        }
    });
    ExitCode::SUCCESS
}

/// `text` for this app: its command and folders by its own name.
pub(crate) fn branded(text: &str) -> String {
    let name = paths::name();
    if name == "moonframe" {
        return text.to_owned();
    }
    text.replace("Usage: moonframe", &format!("Usage: {name}"))
        .replace("moonframe: a window", &format!("{name}: a window"))
        .replace("       moonframe ", &format!("       {name} "))
        .replace("`moonframe ", &format!("`{name} "))
        .replace("config/moonframe", &format!("config/{name}"))
        .replace("cache/moonframe", &format!("cache/{name}"))
}
