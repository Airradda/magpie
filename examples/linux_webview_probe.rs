//! Linux-only evidence probe for the private CE-to-Wry bridge.
//!
//! The probe owns a Wry child until its asynchronous WebKitGTK callbacks have
//! finished. It intentionally exposes no browser types through Magpie's public
//! browser-domain API. Run it under X11 or XWayland; a CE Wayland window is
//! reported as unsupported before GTK or Wry embedding is attempted.

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("linux_webview_probe only runs on Linux with GTK3 and WebKitGTK 4.1");
    std::process::ExitCode::from(2)
}

#[cfg(target_os = "linux")]
mod linux {

    use std::{
        borrow::Cow,
        cell::{Cell, RefCell},
        io,
        rc::Rc,
        sync::atomic::{AtomicU8, Ordering},
        time::Duration,
    };

    use gpui::{
        App, AppContext as _, AsyncApp, Bounds, Context, Render, Window, WindowBounds,
        WindowOptions, div, prelude::*, px, rgb, size,
    };
    use javascriptcore::ValueExt as _;
    use webkit2gtk::{
        CookieManagerExt as _, LoadEvent, WebViewExt as _, WebsiteDataManagerExt as _,
    };
    use wry::{
        Rect, WebView, WebViewBuilder, WebViewExtUnix as _,
        dpi::{PhysicalPosition, PhysicalSize},
        http::{Response, header::CONTENT_TYPE},
        raw_window_handle::{
            HandleError, HasWindowHandle, RawWindowHandle, WindowHandle, XlibWindowHandle,
        },
    };

    const FIRST_URL: &str = "magpie-probe://localhost/one.html";
    const SECOND_URL: &str = "magpie-probe://localhost/two.html";
    const COOKIE_URL: &str = "http://magpie-probe.test/";
    const GLIB_POLL_INTERVAL: Duration = Duration::from_millis(8);
    const PROBE_TIMEOUT: Duration = Duration::from_secs(12);

    const FIRST_FIXTURE: &[u8] = include_bytes!("../probes/linux-webview/fixtures/one.html");
    const SECOND_FIXTURE: &[u8] = include_bytes!("../probes/linux-webview/fixtures/two.html");

    // Nonzero until every asynchronous probe stage completes successfully.
    static EXIT_STATUS: AtomicU8 = AtomicU8::new(1);

    type NativeSlot = Rc<RefCell<Option<NativeProbe>>>;

    struct NativeProbe {
        webview: WebView,
    }

    impl Drop for NativeProbe {
        fn drop(&mut self) {
            // Wry destroys the X11 child here. No JavaScript is evaluated during cleanup.
            println!("probe: destroying Wry child before closing the GPUI window");
        }
    }

    struct ProbeWindow {
        _native: NativeSlot,
    }

    impl ProbeWindow {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let native: NativeSlot = Rc::new(RefCell::new(None));
            window.on_window_should_close(cx, {
                let native = native.clone();
                move |_, _| {
                    if native.borrow_mut().take().is_some() {
                        println!("probe: parent closed before probe completion");
                    }
                    true
                }
            });
            cx.observe_window_bounds(window, {
                let native = native.clone();
                move |_, window, cx| {
                    if let Some(probe) = native.borrow().as_ref() {
                        let bounds = window.viewport_size();
                        if let Err(error) = probe.webview.set_bounds(Rect {
                            position: wry::dpi::LogicalPosition::new(0.0, 0.0).into(),
                            size: wry::dpi::LogicalSize::new(
                                f64::from(f32::from(bounds.width)),
                                f64::from(f32::from(bounds.height)),
                            )
                            .into(),
                        }) {
                            complete(
                                &cx.to_async(),
                                &native,
                                format!("parent resize failed: {error}"),
                            );
                        }
                    }
                }
            })
            .detach();

            match X11Parent::from_gpui_window(window) {
                Ok(parent) => {
                    if let Err(error) = initialize_gtk_and_pump(cx) {
                        println!("probe: GTK setup failed: {error}");
                        schedule_quit(cx);
                    } else if let Err(error) = start_probe(parent, native.clone(), cx) {
                        println!("probe: Wry child creation failed: {error}");
                        schedule_quit(cx);
                    }
                }
                Err(error) => {
                    EXIT_STATUS.store(2, Ordering::Relaxed);
                    println!("probe: unsupported CE window handle: {error}");
                    println!("probe: no WebView was created; see the handle error above");
                    schedule_quit(cx);
                }
            }

            Self { _native: native }
        }
    }

    impl Render for ProbeWindow {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(0x202020))
                .text_color(rgb(0xffffff))
                .child("Linux WebView probe runs in the native child window")
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ProbeStage {
        FirstNavigation,
        SecondNavigation,
        JavaScript,
        Cookies,
    }

    /// Converts CE's XCB handle into the Xlib handle Wry's GTK/X11 implementation expects.
    /// The GPUI window outlives `NativeProbe`, which is dropped before application shutdown.
    struct X11Parent(XlibWindowHandle);

    impl X11Parent {
        fn from_gpui_window(window: &Window) -> wry::Result<Self> {
            match HasWindowHandle::window_handle(window)?.as_raw() {
                RawWindowHandle::Xcb(handle) => {
                    let mut xlib = XlibWindowHandle::new(handle.window.get().into());
                    xlib.visual_id = handle.visual_id.map_or(0, |id| id.get().into());
                    Ok(Self(xlib))
                }
                RawWindowHandle::Xlib(handle) => Ok(Self(handle)),
                RawWindowHandle::Wayland(_) => Err(wry::Error::Io(io::Error::other(
                    "GPUI selected Wayland; Wry 0.57.0 requires build_gtk with a GTK container",
                ))),
                other => Err(wry::Error::Io(io::Error::other(format!(
                    "unsupported CE raw window handle: {other:?}"
                )))),
            }
        }
    }

    impl HasWindowHandle for X11Parent {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY: `NativeProbe` is explicitly dropped before the CE parent window closes.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Xlib(self.0)) })
        }
    }

    fn initialize_gtk_and_pump(cx: &mut Context<ProbeWindow>) -> Result<(), String> {
        if !gtk::is_initialized_main_thread() {
            gtk::gdk::set_allowed_backends("x11");
            gtk::init().map_err(|error| error.to_string())?;
        }

        let timer = cx.background_executor().clone();
        cx.spawn(async move |_, _cx| {
            loop {
                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }
                timer.timer(GLIB_POLL_INTERVAL).await;
            }
        })
        .detach();

        Ok(())
    }

    fn start_probe(
        parent: X11Parent,
        native: NativeSlot,
        cx: &mut Context<ProbeWindow>,
    ) -> wry::Result<()> {
        let builder = WebViewBuilder::new()
            .with_custom_protocol("magpie-probe".into(), fixture_response)
            .with_url(FIRST_URL);
        let webview = builder.build_as_child(&parent)?;

        // Linux/X11 has no automatic Wry child resize. Exercise both the initial
        // placement and a subsequent resize before the first page completes.
        webview.set_bounds(Rect {
            position: PhysicalPosition::new(0, 0).into(),
            size: PhysicalSize::new(480, 280).into(),
        })?;
        webview.set_bounds(Rect {
            position: PhysicalPosition::new(12, 10).into(),
            size: PhysicalSize::new(456, 260).into(),
        })?;
        println!("probe: created and resized Wry X11 child");

        let raw_webview = webview.webview();
        let stage = Rc::new(Cell::new(ProbeStage::FirstNavigation));
        let app = cx.to_async();

        raw_webview.connect_load_changed({
        let native = native.clone();
        let stage = stage.clone();
        let app = app.clone();
        move |webkit_webview, event| {
            if event != LoadEvent::Finished || native.borrow().is_none() {
                return;
            }

            let url = webkit_webview.uri().unwrap_or_default();
            match (stage.get(), url.as_str()) {
                (ProbeStage::FirstNavigation, FIRST_URL) => {
                    stage.set(ProbeStage::SecondNavigation);
                    println!("probe: first local navigation finished");
                    if let Some(probe) = native.borrow().as_ref()
                        && let Err(error) = probe.webview.load_url(SECOND_URL)
                    {
                        complete(
                            &app,
                            &native,
                            format!("second Wry navigation failed: {error}"),
                        );
                    }
                }
                (ProbeStage::SecondNavigation, SECOND_URL) => {
                    stage.set(ProbeStage::JavaScript);
                    println!("probe: second local navigation finished");
                    let native = native.clone();
                    let app = app.clone();
                    let stage = stage.clone();
                    let native_webview = webkit_webview.clone();
                    let callback_webview = native_webview.clone();
                    native_webview.run_javascript(
                        "JSON.stringify({fixture: document.querySelector('#fixture').textContent, value: 21 * 2})",
                        None::<&gtk::gio::Cancellable>,
                        move |result| {
                            let value = result
                                .ok()
                                .and_then(|result| result.js_value())
                                .and_then(|value| value.to_json(0))
                                .map(|value| value.to_string());
                            let Some(value) = value else {
                                complete(&app, &native, "JavaScript result was unavailable".into());
                                return;
                            };
                            if !value.contains("second fixture") || !value.contains("42") {
                                complete(&app, &native, format!("unexpected JavaScript result: {value}"));
                                return;
                            }
                            println!("probe: asynchronous JavaScript completed: {value}");
                            stage.set(ProbeStage::Cookies);
                            begin_cookie_probe(&app, &native, &callback_webview);
                        },
                    );
                }
                _ => {}
            }
        }
    });

        native.replace(Some(NativeProbe { webview }));
        schedule_timeout(cx.to_async(), native);
        Ok(())
    }

    fn fixture_response(
        _id: wry::WebViewId,
        request: wry::http::Request<Vec<u8>>,
    ) -> Response<Cow<'static, [u8]>> {
        let body = match request.uri().path() {
            "/one.html" => FIRST_FIXTURE,
            "/two.html" => SECOND_FIXTURE,
            _ => b"not found",
        };
        let status = if body == b"not found" { 404 } else { 200 };
        Response::builder()
            .header(CONTENT_TYPE, "text/html; charset=utf-8")
            .status(status)
            .body(Cow::Borrowed(body))
            .expect("static probe response is valid")
    }

    fn begin_cookie_probe(
        app: &AsyncApp,
        native: &NativeSlot,
        webkit_webview: &webkit2gtk::WebView,
    ) {
        let Some(manager) = webkit_webview
            .website_data_manager()
            .and_then(|manager| manager.cookie_manager())
        else {
            complete(
                app,
                native,
                "WebKitGTK did not provide a cookie manager".into(),
            );
            return;
        };

        let mut cookie = soup::Cookie::new(
            "magpie_probe",
            "native-cookie-ok",
            "magpie-probe.test",
            "/",
            60,
        );
        manager.add_cookie(&mut cookie, None::<&gtk::gio::Cancellable>, {
            let manager = manager.clone();
            let native = native.clone();
            let app = app.clone();
            move |result| match result {
                Err(error) => complete(
                    &app,
                    &native,
                    format!("native cookie write failed: {error}"),
                ),
                Ok(()) => manager.cookies(
                    COOKIE_URL,
                    None::<&gtk::gio::Cancellable>,
                    move |result| match result {
                        Err(error) => complete(
                            &app,
                            &native,
                            format!("URL-filtered native cookie query failed: {error}"),
                        ),
                        Ok(mut cookies) => {
                            let found = cookies.iter_mut().any(|cookie| {
                                cookie.name().as_deref() == Some("magpie_probe")
                                    && cookie.value().as_deref() == Some("native-cookie-ok")
                            });
                            if found {
                                println!(
                                    "probe: asynchronous URL-filtered native cookie query completed"
                                );
                                complete(&app, &native, "success".into());
                            } else {
                                complete(
                                    &app,
                                    &native,
                                    "URL-filtered native cookie query omitted the test cookie"
                                        .into(),
                                );
                            }
                        }
                    },
                ),
            }
        });
    }

    fn complete(app: &AsyncApp, native: &NativeSlot, outcome: String) {
        if native.borrow().is_none() {
            return;
        }

        let native = native.clone();
        app.spawn(move |cx: &mut AsyncApp| {
            let app = cx.clone();
            async move {
                if native.borrow_mut().take().is_some() {
                    EXIT_STATUS.store(if outcome == "success" { 0 } else { 1 }, Ordering::Relaxed);
                    println!("probe: {outcome}");
                    app.update(|cx| cx.quit());
                }
            }
        })
        .detach();
    }

    fn schedule_timeout(app: AsyncApp, native: NativeSlot) {
        let timer = app.background_executor().clone();
        app.spawn(move |cx: &mut AsyncApp| {
            let app = cx.clone();
            async move {
                timer.timer(PROBE_TIMEOUT).await;
                complete(
                    &app,
                    &native,
                    "timed out before all callbacks completed".into(),
                );
            }
        })
        .detach();
    }

    fn schedule_quit(cx: &mut Context<ProbeWindow>) {
        cx.spawn(async move |_, cx| cx.update(|cx| cx.quit()))
            .detach();
    }

    pub fn run() -> u8 {
        println!("probe: CE display selection: {}", gpui::guess_compositor());
        gpui_ce_platform::application().run(|cx: &mut App| {
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(480.0), px(280.0)), cx);
            if let Err(error) = cx.open_window(
                WindowOptions::new()
                    .app_id(Some("dev.airradda.magpie.webview-probe".into()))
                    .window_bounds(Some(WindowBounds::Windowed(bounds))),
                |window, cx| cx.new(|cx| ProbeWindow::new(window, cx)),
            ) {
                eprintln!("probe: could not open CE window: {error}");
                cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
                return;
            }
            cx.activate(true);
        });
        EXIT_STATUS.load(Ordering::Relaxed)
    }
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(linux::run())
}
