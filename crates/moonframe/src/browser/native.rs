//! The platform's web view for a page: built as a child of the window, then
//! moved and shown where the element laid out.
//!
//! - **macOS:** a WKWebView inside a view of its own that clips it, so a
//!   page in a scrolled box or a sliding pane shows only what the layout
//!   shows of it. Both lie above GPUI's view, which cannot draw over them.
//! - **Windows:** a WebView2 child window. WebView2 builds through callbacks
//!   that wry waits for in a nested message pump, which must not run while
//!   GPUI holds the App, so the page is built in a foreground task.
//! - **Elsewhere:** nothing. wry has no working GPUI child-view backend on
//!   Linux yet, so the element shows its address and opens it in the system
//!   browser instead.

#[cfg(all(feature = "browser", any(target_os = "macos", windows)))]
pub(crate) use platform::*;
#[cfg(not(all(feature = "browser", any(target_os = "macos", windows))))]
pub(crate) use unsupported::*;

#[cfg(all(feature = "browser", any(target_os = "macos", windows)))]
mod platform {
    use {
        super::super::{Build, Control, Event, Outbox, Page, Serve, folder, sealed},
        gpui_kit::{App, Bounds, Pixels, Window},
        moonframe_core::is_web_url,
        std::{
            borrow::Cow,
            cell::Cell,
            rc::Rc,
            sync::{
                Arc,
                atomic::{AtomicBool, AtomicUsize, Ordering},
                mpsc::{self, TrySendError},
            },
        },
        wry::{
            NewWindowResponse, PageLoadEvent, Rect, RequestAsyncResponder, WebViewBuilder,
            dpi::{LogicalPosition, LogicalSize},
        },
    };

    /// This platform shows pages.
    pub(crate) const SUPPORTED: bool = true;

    pub(crate) struct Native {
        view: wry::WebView,
        /// The view that clips the page to what the layout shows of it.
        #[cfg(target_os = "macos")]
        clip: objc2::rc::Retained<objc2_app_kit::NSView>,
        shown: Cell<bool>,
        /// Where it was last put, whole and as much as shows.
        placed: Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>,
        zoom: Cell<f32>,
    }

    /// The page as the user may take it: web addresses, file addresses
    /// while the page shows a file (`local`, so a web page cannot reach the
    /// machine's files), and the blank and inline documents pages make.
    /// Anything else, such as `mailto:` or an app's own scheme, stays
    /// unopened rather than reaching the OS.
    fn navigable(url: &str, local: bool) -> bool {
        if moonframe_core::is_file_url(url) {
            return local && is_web_url(url);
        }
        url == "about:blank"
            || url.starts_with("about:srcdoc")
            || url.starts_with("blob:")
            || is_web_url(url)
    }

    /// The builder for a page going to `url`, reporting to `outbox`; `local`
    /// says whether the page shows a file.
    fn builder(url: String, outbox: Outbox, local: Arc<AtomicBool>) -> WebViewBuilder<'static> {
        let (title, load, open) = (outbox.clone(), outbox.clone(), outbox);
        WebViewBuilder::new()
            .with_url(url)
            // Built hidden and unfocused: it shows where the layout puts it,
            // and takes keys once clicked.
            .with_visible(false)
            .with_focused(false)
            .with_bounds(Rect::default())
            .with_navigation_handler(move |url| navigable(&url, local.load(Ordering::Relaxed)))
            .with_new_window_req_handler(move |url, _| {
                open.report(Event::Open(url));
                NewWindowResponse::Deny
            })
            // Nothing a page offers is saved to disk.
            .with_download_started_handler(|_, _| false)
            .with_document_title_changed_handler(move |text| title.report(Event::Title(text)))
            .with_on_page_load_handler(move |event, url| {
                load.report(match event {
                    PageLoadEvent::Started => Event::Started(url),
                    PageLoadEvent::Finished => Event::Finished(url),
                });
            })
    }

    /// The builder for a `ui.document`'s page, reporting to `outbox`: its
    /// scripts off but the host's, a session that keeps nothing, and no
    /// navigation but the document's own load. It loads the document once
    /// sealed ([`seal`]).
    fn sealed_builder(outbox: Outbox) -> WebViewBuilder<'static> {
        let (load, reports) = (outbox.clone(), outbox);
        WebViewBuilder::new()
            .with_visible(false)
            .with_focused(false)
            .with_bounds(Rect::default())
            .with_javascript_disabled()
            .with_incognito(true)
            .with_initialization_script_for_main_only(sealed::SCRIPT, true)
            .with_ipc_handler(move |request| {
                if let Some(reported) = sealed::read(request.body()) {
                    reports.report(Event::Document(reported));
                }
            })
            .with_navigation_handler(|url| url == sealed::BLANK)
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_on_page_load_handler(move |event, url| {
                if matches!(event, PageLoadEvent::Finished) {
                    load.report(Event::Finished(url));
                }
            })
    }

    /// Maximum queued custom-protocol requests per folder view before excess
    /// requests are shed with `429 Too Many Requests`.
    const MAX_PENDING_REQUESTS: usize = 32;
    /// Maximum response bytes in flight waiting to be delivered to the web view
    /// per folder app.
    const MAX_IN_FLIGHT_BYTES: usize = 64 * 1024 * 1024;

    /// Releases reserved in-flight response bytes once delivery completes or is
    /// dropped.
    struct ByteBudget {
        bytes: usize,
        in_flight: Arc<AtomicUsize>,
    }

    impl Drop for ByteBudget {
        fn drop(&mut self) {
            self.in_flight.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }

    fn folder_response(answer: folder::Answer) -> wry::http::Response<Cow<'static, [u8]>> {
        let mut response = wry::http::Response::builder()
            .status(answer.status)
            .header("Content-Type", answer.mime);
        for (name, value) in folder::headers() {
            response = response.header(name, value);
        }
        response
            .body(Cow::Owned(answer.body))
            .unwrap_or_else(|_| wry::http::Response::new(Cow::Owned(Vec::new())))
    }

    fn deliver_folder_response(
        responder: RequestAsyncResponder,
        answer: folder::Answer,
        in_flight: &Arc<AtomicUsize>,
    ) {
        let bytes = answer.body.len();
        in_flight.fetch_add(bytes, Ordering::AcqRel);
        let budget = ByteBudget {
            bytes,
            in_flight: in_flight.clone(),
        };
        let response = folder_response(answer);
        #[cfg(target_os = "macos")]
        dispatch2::DispatchQueue::main().exec_async(move || {
            responder.respond(response);
            drop(budget);
        });
        #[cfg(windows)]
        {
            responder.respond(response);
            drop(budget);
        }
    }

    /// The builder for a folder app ([`folder`]), reporting to `outbox`: its
    /// pages answered from its folder off the main thread under the folder
    /// policy once the runtime opaque-origin probe passes, a session that keeps
    /// nothing, the host's storage standing in, and no navigation out of the
    /// folder.
    fn folder_builder(serve: Serve, outbox: Outbox) -> WebViewBuilder<'static> {
        let Serve { root, keeper, gate } = serve;
        let reports = keeper.clone();
        let (gate_ipc, gate_title) = (gate.clone(), gate.clone());
        let (title, load, probe_outbox) = (outbox.clone(), outbox.clone(), outbox);
        let (requests_tx, requests_rx) =
            mpsc::sync_channel::<(String, String, RequestAsyncResponder)>(MAX_PENDING_REQUESTS);
        let in_flight = Arc::new(AtomicUsize::new(0));
        let requests = std::thread::Builder::new()
            .name("folder-app-files".to_owned())
            .spawn(move || {
                while let Ok((method, path, responder)) = requests_rx.recv() {
                    if in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT_BYTES {
                        deliver_folder_response(
                            responder,
                            folder::Answer {
                                status: 429,
                                mime: "text/plain",
                                body: Vec::new(),
                            },
                            &in_flight,
                        );
                        continue;
                    }
                    let root = root.lock().map(|root| root.clone()).unwrap_or_default();
                    let answer = gate.serve(&root, &keeper, &method, &path);
                    deliver_folder_response(responder, answer, &in_flight);
                }
            })
            .map(|_| requests_tx)
            .map_err(|error| tracing::warn!("folder app files: {error}"))
            .ok();
        WebViewBuilder::new()
            .with_url(folder::probe_url())
            .with_visible(false)
            .with_focused(false)
            .with_bounds(Rect::default())
            .with_incognito(true)
            .with_initialization_script_for_main_only(folder::storage::script(), true)
            .with_asynchronous_custom_protocol(
                folder::SCHEME.to_owned(),
                move |_, request, responder| {
                    let method = request.method().as_str().to_owned();
                    let path = request.uri().path().to_owned();
                    let Some(tx) = &requests else {
                        responder.respond(folder_response(folder::Answer {
                            status: 503,
                            mime: "text/plain",
                            body: Vec::new(),
                        }));
                        return;
                    };
                    if let Err(
                        TrySendError::Full((_, _, responder))
                        | TrySendError::Disconnected((_, _, responder)),
                    ) = tx.try_send((method, path, responder))
                    {
                        responder.respond(folder_response(folder::Answer {
                            status: 429,
                            mime: "text/plain",
                            body: Vec::new(),
                        }));
                    }
                },
            )
            // Probe messages are short-circuited by prefix; storage reports are
            // only swapped in, read and saved off this turn.
            .with_ipc_handler(move |request| {
                let body = request.into_body();
                match folder::storage::probe(&body) {
                    Some(folder::storage::Probe::Opaque) => {
                        if gate_ipc.verify() {
                            probe_outbox.control(Control::Verified);
                        }
                    },
                    Some(folder::storage::Probe::Unboxed(origin)) => {
                        let reason =
                            format!("folder app did not run in an opaque origin ({origin})");
                        if gate_ipc.refuse(&reason) {
                            probe_outbox.control(Control::Failed(reason));
                        }
                    },
                    None => reports.report(body),
                }
            })
            .with_navigation_handler(|url: String| folder::navigable(&url))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            // Downloads require explicit confirmation via the host's Save panel.
            .with_download_started_handler(|_, destination| confirm_download(destination))
            .with_document_title_changed_handler(move |text| {
                if gate_title.verified() {
                    title.report(Event::Title(text));
                }
            })
            .with_on_page_load_handler(move |event, url| {
                if folder::is_probe(&url) {
                    return;
                }
                load.report(match event {
                    PageLoadEvent::Started => Event::Started(url),
                    PageLoadEvent::Finished => Event::Finished(url),
                });
            })
    }

    fn confirm_download(destination: &mut std::path::PathBuf) -> bool {
        #[cfg(target_os = "macos")]
        {
            macos::confirm_download(destination)
        }
        #[cfg(windows)]
        {
            windows::confirm_download(destination)
        }
    }

    /// Builds `page`'s view on a later turn, outside this frame, and hands it
    /// to the page; the window draws again to place it.
    pub(crate) fn start(
        page: Rc<Page>,
        build: Build,
        outbox: Outbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let sealed = matches!(build, Build::Sealed);
        let builder = match build {
            Build::Sealed => sealed_builder(outbox),
            Build::Web { url, local } => builder(url, outbox, local),
            Build::Folder(serve) => folder_builder(serve, outbox),
        };
        window
            .spawn(cx, async move |cx| {
                #[cfg(target_os = "macos")]
                let _ = cx.update(|window, _| {
                    page.built(macos::build(builder, window));
                    if sealed {
                        macos::seal(page.clone());
                    }
                    window.refresh();
                });
                #[cfg(windows)]
                {
                    let parent = match cx.update(|window, _| windows::parent(window)) {
                        Ok(parent) => parent,
                        Err(_) => return,
                    };
                    let built = match parent {
                        Ok(parent) => builder
                            .build_as_child_async(&parent)
                            .await
                            .map_err(|error| error.to_string())
                            .map(Native::new),
                        Err(error) => Err(error),
                    };
                    let _ = cx.update(|window, _| {
                        page.built(built);
                        // WebView2 has no content rules: the document's
                        // policy and the refused navigations hold it.
                        if sealed {
                            page.sealed();
                        }
                        window.refresh();
                    });
                }
            })
            .detach();
    }

    impl Native {
        pub(crate) fn load(&self, url: &str) {
            if let Err(error) = self.view.load_url(url) {
                tracing::debug!(%error, "browser navigation failed");
            }
        }

        pub(crate) fn reload(&self) {
            if let Err(error) = self.view.reload() {
                tracing::debug!(%error, "browser reload failed");
            }
        }

        /// Runs one of the host's own scripts, never one a mod wrote.
        pub(crate) fn script(&self, script: &'static str) {
            if let Err(error) = self.view.evaluate_script(script) {
                tracing::debug!(%error, "browser script failed");
            }
        }

        /// Shows `html`, a sealed document, in place of what it showed.
        pub(crate) fn load_html(&self, html: &str) {
            if let Err(error) = self.view.load_html(html) {
                tracing::debug!(%error, "document load failed");
            }
        }

        /// Calls `function` of the host's document script with `argument`,
        /// data written as JSON, which no mod's text can make code of.
        pub(crate) fn call(&self, function: &'static str, argument: &serde_json::Value) {
            let script = format!(
                "window.__moonframeDocument && window.__moonframeDocument.{function}({argument})"
            );
            if let Err(error) = self.view.evaluate_script(&script) {
                tracing::debug!(%error, "document call failed");
            }
        }

        /// Looks dark or light, as the app does: what `color-scheme` and a
        /// page's `prefers-color-scheme` follow.
        pub(crate) fn set_dark(&self, dark: bool) {
            #[cfg(target_os = "macos")]
            macos::appearance(&self.view, dark);
            #[cfg(windows)]
            {
                use wry::WebViewExtWindows as _;
                let theme = if dark {
                    wry::Theme::Dark
                } else {
                    wry::Theme::Light
                };
                if let Err(error) = self.view.set_theme(theme) {
                    tracing::debug!(%error, "document theme failed");
                }
            }
        }

        /// Where the page is now.
        pub(crate) fn url(&self) -> Option<String> {
            self.view.url().ok()
        }

        /// Whether the page can go back, and forward; None where the
        /// platform can't say.
        pub(crate) fn history(&self) -> Option<(bool, bool)> {
            #[cfg(target_os = "macos")]
            return Some(macos::history(&self.view));
            #[cfg(windows)]
            None
        }

        /// Draws the page at `factor`; only a change reaches the platform.
        pub(crate) fn zoom(&self, factor: f32) {
            if self.zoom.get() == factor {
                return;
            }
            match self.view.zoom(f64::from(factor)) {
                Ok(()) => self.zoom.set(factor),
                Err(error) => tracing::debug!(%error, "browser zoom failed"),
            }
        }

        pub(crate) fn show(&self) {
            if !self.shown.replace(true) {
                let _ = self.view.set_visible(true);
                #[cfg(target_os = "macos")]
                self.clip.setHidden(false);
            }
        }

        /// Hides the page, first taking the keyboard back from it: a hidden
        /// view would go on taking keys.
        pub(crate) fn hide(&self) {
            if self.shown.replace(false) {
                self.blur();
                let _ = self.view.set_visible(false);
                #[cfg(target_os = "macos")]
                macos::park(&self.clip);
                self.placed.set(None);
            }
        }

        /// Hands the keyboard back to the window, if the page holds it.
        pub(crate) fn blur(&self) {
            if self.holds_keyboard() {
                let _ = self.view.focus_parent();
            }
        }

        fn holds_keyboard(&self) -> bool {
            #[cfg(target_os = "macos")]
            return macos::holds_keyboard(&self.view);
            // Windows moves its focus to the parent itself when asked.
            #[cfg(windows)]
            true
        }

        /// Puts the page at `bounds`, showing only `visible` of it, both in
        /// the window's points.
        pub(crate) fn place(&self, bounds: Bounds<Pixels>, visible: Bounds<Pixels>) {
            if self.placed.replace(Some((bounds, visible))) == Some((bounds, visible)) {
                return;
            }
            #[cfg(target_os = "macos")]
            let bounds = {
                macos::frame(&self.clip, visible);
                // Inside the clip, from its top left.
                Bounds::new(bounds.origin - visible.origin, bounds.size)
            };
            let _ = self.view.set_bounds(Rect {
                position: LogicalPosition::new(
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                )
                .into(),
                size: LogicalSize::new(f32::from(bounds.size.width), f32::from(bounds.size.height))
                    .into(),
            });
        }
    }

    impl Drop for Native {
        fn drop(&mut self) {
            self.hide();
            // wry takes the page's own view out as it drops.
            #[cfg(target_os = "macos")]
            self.clip.removeFromSuperview();
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code, reason = "reading a view's superview; see SAFETY")]
    mod macos {
        use {
            super::Native,
            gpui_kit::{Bounds, Pixels, Window},
            objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained},
            objc2_app_kit::{
                NSApplication, NSAutoresizingMaskOptions, NSModalResponseOK, NSSavePanel, NSView,
            },
            objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSURL},
            std::{cell::Cell, path::PathBuf},
            wry::{WebViewExtMacOS as _, raw_window_handle::HasWindowHandle},
        };

        /// Far outside any window, where a hidden page takes no drags.
        const AWAY: NSPoint = NSPoint::new(-100_000., -100_000.);

        /// Builds the page as a child of GPUI's view, then moves it into a
        /// clipping view of its own there.
        pub(super) fn build(
            builder: wry::WebViewBuilder<'static>,
            window: &Window,
        ) -> Result<Native, String> {
            let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
            // Window has an inherent `window_handle` of its own.
            let handle =
                HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
            // wry brings the app to the front as it builds a page; one
            // running in the background (`--background`) stays there.
            let app = NSApplication::sharedApplication(mtm);
            let active = app.isActive();
            let built = builder.build_as_child(&handle);
            if !active {
                app.deactivate();
            }
            let view = built.map_err(|error| error.to_string())?;
            let page: Retained<NSView> = Retained::into_super(Retained::into_super(view.webview()));
            // SAFETY: a property read on a view wry just added to GPUI's, on
            // the main thread.
            let gpui = unsafe { page.superview() }.ok_or("the page has no parent view")?;
            let clip = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
            clip.setClipsToBounds(true);
            clip.setHidden(true);
            // Pinned to the window's top as it resizes, as wry pins pages.
            clip.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin);
            gpui.addSubview(&clip);
            page.removeFromSuperview();
            clip.addSubview(&page);
            super::super::super::keys::install();
            Ok(Native {
                view,
                clip,
                shown: Cell::new(false),
                placed: Cell::new(None),
                zoom: Cell::new(1.0),
            })
        }

        /// Puts `clip` at `visible`, in the window's points from its top left.
        pub(super) fn frame(clip: &NSView, visible: Bounds<Pixels>) {
            // SAFETY: a property read on this view, on the main thread.
            let Some(parent) = (unsafe { clip.superview() }) else {
                return;
            };
            let top = f64::from(visible.origin.y);
            let size = NSSize::new(
                f64::from(visible.size.width),
                f64::from(visible.size.height),
            );
            let y = if parent.isFlipped() {
                top
            } else {
                parent.bounds().size.height - top - size.height
            };
            let frame = NSRect::new(NSPoint::new(f64::from(visible.origin.x), y), size);
            if clip.frame() != frame {
                clip.setFrame(frame);
            }
        }

        /// Hides `clip` and moves it out of the window: AppKit goes on
        /// finding a hidden view under the pointer during a drag.
        pub(super) fn park(clip: &NSView) {
            clip.setHidden(true);
            clip.setFrameOrigin(AWAY);
        }

        /// Gives `page`'s view WebKit's content rules for a document, which
        /// block every load but `about:` and `data:`, then lets it load. A
        /// view the rules cannot reach shows nothing.
        pub(super) fn seal(page: std::rc::Rc<super::super::super::Page>) {
            let Some(main) = MainThreadMarker::new() else {
                return;
            };
            crate::pdf::macos::with_rules(0, main, move |rules| {
                let rules = match rules {
                    Ok(rules) => rules,
                    Err(error) => {
                        tracing::warn!("document: {error}");
                        return;
                    },
                };
                let sealed = page.native.borrow().as_ref().is_some_and(|native| {
                    let view: Retained<objc2_web_kit::WKWebView> =
                        Retained::into_super(native.view.webview());
                    // SAFETY: the view's own content controller, shared by its
                    // configuration's copies, on the main thread.
                    unsafe {
                        view.configuration()
                            .userContentController()
                            .addContentRuleList(&rules);
                    }
                    true
                });
                if sealed {
                    page.sealed();
                }
            });
        }

        /// Gives the page the dark or the light look.
        pub(super) fn appearance(view: &wry::WebView, dark: bool) {
            use objc2_app_kit::{
                NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua,
                NSAppearanceNameDarkAqua,
            };
            // SAFETY: AppKit's own appearance names.
            let name = unsafe {
                if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                }
            };
            let page: Retained<NSView> = Retained::into_super(Retained::into_super(view.webview()));
            page.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
        }

        /// Whether the page can go back, and forward.
        pub(super) fn history(view: &wry::WebView) -> (bool, bool) {
            let page = view.webview();
            // SAFETY: property reads on the page's view, on the main thread.
            unsafe { (page.canGoBack(), page.canGoForward()) }
        }

        /// Whether the page is its window's first responder, which takes keys.
        pub(super) fn holds_keyboard(view: &wry::WebView) -> bool {
            let page: Retained<NSView> = Retained::into_super(Retained::into_super(view.webview()));
            page.window()
                .and_then(|window| window.firstResponder())
                .is_some_and(|responder| std::ptr::addr_eq(&*responder, &*page))
        }

        /// Asks the user where to save a folder app's download: nothing is
        /// written to disk without an explicit confirmation in the system's
        /// Save panel, and background instances refuse downloads outright.
        pub(super) fn confirm_download(destination: &mut PathBuf) -> bool {
            let Some(mtm) = MainThreadMarker::new() else {
                return false;
            };
            if !NSApplication::sharedApplication(mtm).isActive() {
                return false;
            }
            let panel = NSSavePanel::savePanel(mtm);
            if let Some(folder) = destination.parent().and_then(|path| path.to_str()) {
                let dir = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(folder), true);
                panel.setDirectoryURL(Some(&dir));
            }
            if let Some(name) = destination.file_name().and_then(|name| name.to_str()) {
                panel.setNameFieldStringValue(&NSString::from_str(name));
            }
            if panel.runModal() != NSModalResponseOK {
                return false;
            }
            let Some(chosen) = panel.URL().and_then(|url| url.path()) else {
                return false;
            };
            *destination = PathBuf::from(chosen.to_string());
            true
        }
    }

    #[cfg(windows)]
    #[allow(unsafe_code, reason = "a window handle a future can hold; see SAFETY")]
    mod windows {
        use {
            super::Native,
            gpui_kit::Window,
            std::{cell::Cell, path::PathBuf},
            wry::raw_window_handle::{
                HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
            },
        };

        /// Refuses unconfirmed downloads on Windows until a host Save dialog
        /// is wired, rather than silently dropping page-controlled files into
        /// Downloads.
        pub(super) fn confirm_download(_destination: &mut PathBuf) -> bool {
            false
        }

        impl Native {
            pub(super) fn new(view: wry::WebView) -> Self {
                Self {
                    view,
                    shown: Cell::new(false),
                    placed: Cell::new(None),
                    zoom: Cell::new(1.0),
                }
            }
        }

        pub(super) fn parent(window: &Window) -> Result<Parent, String> {
            // Window has an inherent `window_handle` of its own.
            match HasWindowHandle::window_handle(window)
                .map_err(|error| error.to_string())?
                .as_raw()
            {
                RawWindowHandle::Win32(handle) => Ok(Parent(handle)),
                _ => Err("not a Win32 window".to_owned()),
            }
        }

        /// The window's HWND, as the handle wry builds a child of: a GPUI
        /// window's own handle borrows the window, which an awaiting future
        /// cannot hold.
        pub(super) struct Parent(Win32WindowHandle);

        impl HasWindowHandle for Parent {
            fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
                // SAFETY: the HWND was read from the open window in the poll
                // in which wry makes its child of it, before the build first
                // waits. Windows checks an HWND on every use, so a window
                // that closes meanwhile fails the build's later calls.
                Ok(unsafe { WindowHandle::borrow_raw(self.0.into()) })
            }
        }
    }
}

#[cfg(not(all(feature = "browser", any(target_os = "macos", windows))))]
mod unsupported {
    use {
        super::super::{Build, Outbox, Page},
        gpui_kit::{App, Bounds, Pixels, Window},
        std::rc::Rc,
    };

    /// This platform has no web view; the element offers the system browser.
    pub(crate) const SUPPORTED: bool = false;

    /// Never built.
    pub(crate) enum Native {}

    pub(crate) fn start(page: Rc<Page>, _: Build, _: Outbox, _: &mut Window, _: &mut App) {
        page.built(Err("this platform has no web view".to_owned()));
    }

    impl Native {
        pub(crate) fn load(&self, _: &str) {}

        pub(crate) fn reload(&self) {}

        pub(crate) fn script(&self, _: &'static str) {}

        pub(crate) fn load_html(&self, _: &str) {}

        pub(crate) fn call(&self, _: &'static str, _: &serde_json::Value) {}

        pub(crate) fn set_dark(&self, _: bool) {}

        pub(crate) fn url(&self) -> Option<String> {
            None
        }

        pub(crate) fn history(&self) -> Option<(bool, bool)> {
            None
        }

        pub(crate) fn zoom(&self, _: f32) {}

        pub(crate) fn show(&self) {}

        pub(crate) fn hide(&self) {}

        pub(crate) fn blur(&self) {}

        pub(crate) fn place(&self, _: Bounds<Pixels>, _: Bounds<Pixels>) {}
    }
}
