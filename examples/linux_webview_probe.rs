//! CE drives a separate native Wayland GTK window for the WebView.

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
        rc::Rc,
        sync::atomic::{AtomicU8, Ordering},
        time::Duration,
    };

    use gpui::{
        App, AppContext as _, AsyncApp, Bounds, Context, Render, Window, WindowBounds,
        WindowOptions, div, prelude::*, px, rgb, size,
    };
    use gtk::prelude::{ContainerExt as _, GtkWindowExt as _, WidgetExt as _};
    use javascriptcore::ValueExt as _;
    use magpie::browser::{BrowserProfile, PluginProfileId, ProfileLease, ProfileStorage};
    use webkit2gtk::{
        CookieManagerExt as _, LoadEvent, WebViewExt as _, WebsiteDataManagerExt as _,
    };
    use wry::{
        WebView, WebViewBuilder, WebViewBuilderExtUnix as _, WebViewExtUnix as _,
        http::{Response, header::CONTENT_TYPE},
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

    struct Phase {
        root: std::path::PathBuf,
        id: &'static str,
        reopen: bool,
    }
    static PHASE: std::sync::OnceLock<Phase> = std::sync::OnceLock::new();

    fn verify_profiles() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let exe = std::env::current_exe()?;
        for action in ["seed", "reopen"] {
            for id in ["alpha", "beta"] {
                println!("probe: {action} {id}");
                let status = std::process::Command::new(&exe)
                    .args(["--profile-phase", action, id])
                    .arg(root.path())
                    .status()?;
                anyhow::ensure!(status.success(), "{action} {id} failed: {status}");
            }
        }
        Ok(())
    }

    type NativeSlot = Rc<RefCell<Option<NativeProbe>>>;

    struct NativeProbe {
        _one_shot: Rc<RefCell<Option<magpie::browser::linux::RequestHeaderObserver>>>,
        _observer: Option<magpie::browser::linux::RequestHeaderObserver>,
        webview: WebView,
        content: gtk::Box,
        _host: HostWindow,
        _context: wry::WebContext,
        _lease: ProfileLease,
        _temp: tempfile::TempDir,
        _server: Option<soup::Server>,
    }

    // Field drop order releases Wry before closing its GTK container.
    struct HostWindow(gtk::Window);
    impl Drop for HostWindow {
        fn drop(&mut self) {
            self.0.close();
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
                    let probe = native.borrow_mut().take();
                    if probe.is_some() {
                        println!("probe: parent closed before probe completion");
                    }
                    true
                }
            });
            if let Err(error) = initialize_gtk_and_pump(cx) {
                eprintln!("probe: Wayland GTK setup failed: {error}");
                schedule_quit(cx);
            } else if let Err(error) = start_probe(native.clone(), cx) {
                eprintln!("probe: Wry creation failed: {error}");
                schedule_quit(cx);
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
                .child("Linux WebView probe runs in a separate Wayland window")
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ProbeStage {
        FirstNavigation,
        SecondNavigation,
        JavaScript,
        Resize,
        Cookies,
        Failed,
    }

    fn initialize_gtk_and_pump(cx: &mut Context<ProbeWindow>) -> Result<(), String> {
        if !gtk::is_initialized_main_thread() {
            gtk::gdk::set_allowed_backends("wayland");
            gtk::init().map_err(|error| error.to_string())?;
        }

        if let Some(screen) = gtk::gdk::Screen::default() {
            // An unset GDK resolution (-1) can produce negative WebKit CSS dimensions.
            if screen.resolution() <= 0.0 {
                screen.set_resolution(96.0);
            }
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

    fn start_probe(native: NativeSlot, cx: &mut Context<ProbeWindow>) -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = BrowserProfile {
            plugin_id: PluginProfileId(PHASE.get().map_or("fixture", |p| p.id).into()),
            storage: ProfileStorage::Persistent {
                root_dir: PHASE
                    .get()
                    .map_or(temp.path(), |p| p.root.as_path())
                    .join("profiles"),
            },
        };
        const AGENT: &str = "MagpieFixture/1.0";
        let verify_headers =
            std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--verify-headers"));
        let lease = ProfileLease::acquire(&profile)?
            .ok_or_else(|| anyhow::anyhow!("expected persistent profile"))?;
        let mut context = wry::WebContext::new(Some(lease.path().to_owned()));
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_custom_protocol("magpie-probe".into(), fixture_response)
            .with_url(FIRST_URL);
        let builder = if verify_headers {
            // Validate plan construction without navigating to the synthetic HTTPS URL.
            let plan = magpie::browser::LoginPlan::prepare(profile.clone(), &serde_json::json!({
                "loginUrl":"https://fixture.invalid/login", "userAgent":AGENT, "headersToFind":["Authorization"]
            }), |url| url.as_str()=="https://fixture.invalid/login").ok_or_else(|| anyhow::anyhow!("invalid fixture login plan"))?;
            builder.with_user_agent(
                plan.user_agent()
                    .ok_or_else(|| anyhow::anyhow!("missing fixture user agent"))?,
            )
        } else {
            builder
        };
        let host = HostWindow(gtk::Window::new(gtk::WindowType::Toplevel));
        host.0.set_default_size(480, 280);
        host.0.set_title("Magpie WebView probe");
        // Some compositors suppress the default GTK titlebar even with CSD requested.
        if std::env::var("GTK_CSD").as_deref() == Ok("1") {
            let header = gtk::HeaderBar::builder()
                .title("Magpie WebView probe")
                .show_close_button(true)
                .visible(true)
                .build();
            host.0.set_titlebar(Some(&header));
        }
        // GtkWindow includes client-side decorations. Only the content box
        // is available to the WebView, including its test margins.
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        host.0.add(&content);
        let webview = builder.build_gtk(&content)?;
        let weak_native = Rc::downgrade(&native);
        let close_app = cx.to_async();
        host.0.connect_delete_event(move |_, _| {
            if let Some(slot) = weak_native.upgrade()
                && slot.borrow().is_some()
            {
                complete(
                    &close_app,
                    &slot,
                    "GTK window closed before completion".into(),
                );
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });

        let raw_webview = webview.webview();
        use soup::prelude::{ServerExt as _, ServerExtManual as _};
        let mut second = SECOND_URL.to_owned();
        let server = if verify_headers {
            let server: soup::Server = gtk::glib::Object::new();
            server.add_handler(None, |_, msg, path, _| {
                if msg
                    .request_headers()
                    .and_then(|h| h.one("User-Agent"))
                    .as_deref()
                    != Some(AGENT)
                {
                    return msg.set_status(400, None);
                }
                let body: &[u8] = match path {
                    "/two.html" => include_bytes!("../probes/linux-webview/fixtures/headers.html"),
                    "/headers"
                        if msg
                            .request_headers()
                            .and_then(|h| h.one("X-Unrequested"))
                            .as_deref()
                            == Some("ignored") =>
                    {
                        b"ok"
                    }
                    _ => return msg.set_status(404, None),
                };
                msg.set_status(200, None);
                msg.set_response(Some("text/html"), soup::MemoryUse::Copy, body);
            });
            server.listen_local(0, soup::ServerListenOptions::IPV4_ONLY)?;
            second = format!(
                "http://127.0.0.1:{}/two.html?fixture=1",
                server.uris()[0].port()
            );
            Some(server)
        } else {
            None
        };
        // Bits 0 and 1 mark the expected fields. Any higher bit fails the probe.
        let observed = Rc::new(Cell::new(0u8));
        let one_shot = Rc::new(RefCell::new(None));
        let deliveries = Rc::new(Cell::new(0usize));
        let observer = if verify_headers {
            use magpie::browser::{RequestHeaderScope, linux::RequestHeaderObserver};
            let owner = profile.plugin_id.clone();
            let approved = url::Url::parse(&second)?;
            let config = serde_json::json!({
                "headersToFind": ["Authorization"],
                "domainHeadersToFind": {"127.0.0.1": ["X-Probe"], "other.invalid": ["X-Unrequested"]}
            });
            let make_scope = || {
                RequestHeaderScope::from_authentication(owner.clone(), &approved, &config)
                    .ok_or_else(|| anyhow::anyhow!("invalid fixture scope"))
            };
            let stale = observed.clone();
            drop(RequestHeaderObserver::attach(
                &webview,
                owner.clone(),
                make_scope()?,
                move |_, _| stale.set(255),
            ));
            // Cancel inside the first callback while WebKit is still enumerating fields.
            let slot = Rc::downgrade(&one_shot);
            let count = deliveries.clone();
            one_shot.replace(Some(RequestHeaderObserver::attach(
                &webview,
                owner.clone(),
                make_scope()?,
                move |_, _| {
                    count.set(count.get() + 1);
                    if let Some(slot) = slot.upgrade() {
                        slot.borrow_mut().take();
                    }
                },
            )));
            let fields = observed.clone();
            Some(RequestHeaderObserver::attach(
                &webview,
                owner.clone(),
                make_scope()?,
                move |name, value| {
                    let flag = match (name.to_ascii_lowercase().as_str(), value) {
                        ("authorization", "Bearer synthetic") => 1,
                        ("x-probe", "fixture") => 2,
                        _ => 4,
                    };
                    fields.set(fields.get() | flag);
                },
            ))
        } else {
            None
        };
        let stage = Rc::new(Cell::new(ProbeStage::FirstNavigation));
        let app = cx.to_async();

        raw_webview.connect_load_failed({
            let native = native.clone();
            let app = app.clone();
            let stage = stage.clone();
            move |_, _, uri, error| {
                stage.set(ProbeStage::Failed);
                complete(
                    &app,
                    &native,
                    format!("navigation failed for {uri}: {error}"),
                );
                true
            }
        });
        raw_webview.connect_load_changed({
            let native = native.clone();
            let app = app.clone();
            move |view, event| {
                if event != LoadEvent::Finished || native.borrow().is_none() {
                    return;
                }
                let uri = view.uri().unwrap_or_default();
                let expected = match (stage.get(), uri.as_str()) {
                    (ProbeStage::FirstNavigation, FIRST_URL) => "first fixture",
                    (ProbeStage::SecondNavigation, url) if url == second => "second fixture",
                    _ => return,
                };
                stage.set(ProbeStage::JavaScript);
                if expected == "second fixture" && verify_headers && deliveries.get() != 1 {
                    complete(&app, &native, format!("one-shot observer received {} fields", deliveries.get()));
                    return;
                }
                if expected == "second fixture" && verify_headers && observed.get() != 3 {
                    complete(&app, &native, "unexpected header selection or observer lifetime".into());
                    return;
                }
                let stage = stage.clone();
                let native = native.clone();
                let app = app.clone();
                let second = second.clone();
                let mut script = "({fixture: document.querySelector('#fixture').textContent, value: 21 * 2})".to_owned();
                if let Some(phase) = PHASE.get().filter(|_| expected == "first fixture") {
                    let prior = if phase.reopen { format!("'{}'",phase.id) } else { "null".into() };
                    script = format!("(() => {{ if (localStorage.getItem('probe') !== {prior}) return false; localStorage.setItem('probe', '{}'); return {script}; }})()",phase.id);
                }
                view.run_javascript(
                    &script,
                    None::<&gtk::gio::Cancellable>,
                    move |result| {
                        if stage.get() != ProbeStage::JavaScript || native.borrow().is_none() {
                            return;
                        }
                        let value = result
                            .ok()
                            .and_then(|result| result.js_value())
                            .and_then(|value| value.to_json(0))
                            .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok());
                        if value != Some(serde_json::json!({"fixture":expected,"value":42})) {
                            complete(
                                &app,
                                &native,
                                format!("unexpected result for {expected}: {value:?}"),
                            );
                            return;
                        }
                        println!("probe: validated {expected}");
                        if expected == "first fixture" {
                            stage.set(ProbeStage::SecondNavigation);
                            if let Some(probe) = native.borrow().as_ref()
                                && let Err(error) = probe.webview.load_url(&second)
                            {
                                complete(
                                    &app,
                                    &native,
                                    format!("second navigation failed: {error}"),
                                );
                            }
                        } else {
                            stage.set(ProbeStage::Resize);
                            check_viewport(app, native, stage, None);
                        }
                    },
                );
            }
        });

        host.0.show_all();
        native.replace(Some(NativeProbe {
            webview,
            content,
            _host: host,
            _context: context,
            _lease: lease,
            _temp: temp,
            _server: server,
            _one_shot: one_shot,
            _observer: observer,
        }));
        schedule_timeout(cx.to_async(), native);
        Ok(())
    }

    // A tiling compositor may ignore top-level size requests. Change the
    // child allocation instead and wait for WebKit's asynchronous layout.
    fn check_viewport(
        app: AsyncApp,
        native: NativeSlot,
        stage: Rc<Cell<ProbeStage>>,
        before: Option<(i32, i32)>,
    ) {
        if stage.get() != ProbeStage::Resize {
            return;
        }
        let Some(view) = native.borrow().as_ref().map(|p| p.webview.webview()) else {
            return;
        };
        let webview = view.clone();
        view.run_javascript(
            "[window.innerWidth, window.innerHeight, window.devicePixelRatio]",
            None::<&gtk::gio::Cancellable>,
            move |result| {
                if stage.get() != ProbeStage::Resize || native.borrow().is_none() {
                    return;
                }
                let Some((width, height, ratio)) = result
                    .ok()
                    .and_then(|v| v.js_value())
                    .and_then(|v| v.to_json(0))
                    .and_then(|v| serde_json::from_str::<(i32, i32, f64)>(&v).ok())
                else {
                    complete(&app, &native, "invalid WebKit viewport result".into());
                    return;
                };
                // Compare in GTK logical pixels, allowing CSS rounding.
                let scale = ratio / f64::from(webview.scale_factor());
                let matches = |css: i32, gtk: i32| {
                    css > 0
                        && gtk > 0
                        && scale > 0.0
                        && (f64::from(css) * scale - f64::from(gtk)).abs() <= scale
                };
                let allocated = (webview.allocated_width(), webview.allocated_height());
                let content = native
                    .borrow()
                    .as_ref()
                    .map(|p| (p.content.allocated_width(), p.content.allocated_height()))
                    .unwrap();
                let (dx, dy) = if before.is_some() { (48, 32) } else { (0, 0) };
                let mut before = before;
                if allocated == (content.0 - dx, content.1 - dy)
                    && matches(width, allocated.0)
                    && matches(height, allocated.1)
                {
                    if let Some(initial) = before {
                        if initial != allocated {
                            println!(
                                "probe: WebKit viewport resized from {initial:?} to {allocated:?}"
                            );
                            stage.set(ProbeStage::Cookies);
                            begin_cookie_probe(&app, &native, &webview);
                            return;
                        }
                    } else {
                        before = Some(allocated);
                        webview.set_margin_end(48);
                        webview.set_margin_bottom(32);
                    }
                }
                gtk::glib::timeout_add_local_once(Duration::from_millis(50), move || {
                    check_viewport(app, native, stage, before);
                });
            },
        );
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

        if let Some(phase) = PHASE.get() {
            let app = app.clone();
            let native = native.clone();
            let store = manager.clone();
            manager.cookies(COOKIE_URL, None::<&gtk::gio::Cancellable>, move |result| {
                let Ok(mut cookies) = result else {
                    return complete(&app, &native, "initial cookie read failed".into());
                };
                let values: Vec<_> = cookies
                    .iter_mut()
                    .filter_map(|c| {
                        (c.name().as_deref() == Some("magpie_probe")).then(|| c.value())
                    })
                    .collect();
                if values.len() != usize::from(phase.reopen)
                    || (phase.reopen && values[0].as_deref() != Some(phase.id))
                {
                    return complete(&app, &native, "unexpected initial profile cookie".into());
                }
                write_control(&app, &native, store);
            });
        } else {
            write_control(app, native, manager);
        }
    }

    fn write_control(app: &AsyncApp, native: &NativeSlot, manager: webkit2gtk::CookieManager) {
        let mut excluded = soup::Cookie::new(
            "magpie_excluded",
            "private",
            "magpie-probe.test",
            "/private",
            600,
        );
        let app = app.clone();
        let native = native.clone();
        manager.add_cookie(&mut excluded, None::<&gtk::gio::Cancellable>, {
            let manager = manager.clone();
            move |result| match result {
                Err(error) => complete(
                    &app,
                    &native,
                    format!("control cookie write failed: {error}"),
                ),
                Ok(()) => check_cookie_filter(&app, &native, &manager),
            }
        });
    }

    fn check_cookie_filter(
        app: &AsyncApp,
        native: &NativeSlot,
        manager: &webkit2gtk::CookieManager,
    ) {
        let mut cookie = soup::Cookie::new(
            "magpie_probe",
            PHASE.get().map_or("native-cookie-ok", |p| p.id),
            "magpie-probe.test",
            "/",
            600,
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
                                    && cookie.value().as_deref()
                                        == Some(PHASE.get().map_or("native-cookie-ok", |p| p.id))
                            });
                            if cookies
                                .iter_mut()
                                .any(|cookie| cookie.name().as_deref() == Some("magpie_excluded"))
                            {
                                complete(
                                    &app,
                                    &native,
                                    "URL filter returned an out-of-scope cookie".into(),
                                );
                            } else if found {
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
                let probe = native.borrow_mut().take();
                if probe.is_some() {
                    drop(probe);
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
        if gpui::guess_compositor() != "Wayland" {
            eprintln!("probe: a native Wayland session is required");
            return 2;
        }
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        match args.as_slice() {
            [] => (),
            [flag] if flag == "--verify-headers" => (),
            [flag] if flag == "--verify-profiles" => {
                return match verify_profiles() {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!("probe: {error}");
                        1
                    }
                };
            }
            [flag, action, id, root]
                if flag == "--profile-phase" && (action == "seed" || action == "reopen") =>
            {
                let id = match id.to_str() {
                    Some("alpha") => "alpha",
                    Some("beta") => "beta",
                    _ => return 2,
                };
                PHASE.get_or_init(|| Phase {
                    root: root.into(),
                    id,
                    reopen: action == "reopen",
                });
            }
            _ => return 2,
        }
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
