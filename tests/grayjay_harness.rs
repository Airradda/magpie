//! Headless public-API contract tests. The script is synthetic, not a provider.
use magpie::{
    http::{HttpOptions, HttpPackage},
    runtime::{PluginError, PluginRuntime, PluginState},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

const SCRIPT: &str = include_str!("fixtures/synthetic.js");

fn result(runtime: &PluginRuntime, value: &magpie::runtime::PluginValue<'_>) -> Value {
    runtime.value_to_json(value).unwrap()
}

#[test]
fn lifecycle_search_and_paging() {
    let mut runtime = PluginRuntime::load("synthetic", SCRIPT, &json!({"name":"fixture"})).unwrap();
    assert_eq!(runtime.state(), PluginState::Loaded);
    assert!(matches!(
        runtime.call_source("history", &[]),
        Err(PluginError::NotEnabled { .. })
    ));
    runtime
        .enable_with_state(&json!({"language":"en"}), Some("saved"))
        .unwrap();
    assert_eq!(
        result(&runtime, &runtime.call_source("history", &[]).unwrap()),
        json!(["fixture", "en", "saved"])
    );
    let query = runtime.value_from_json(&json!("bird")).unwrap();
    let pager = runtime.call_source("search", &[query]).unwrap();
    let first = result(&runtime, &pager);
    assert_eq!(first["plugin_type"], "ContentPager");
    assert_eq!(first["results"], json!(["robin", "raven"]));
    let handle = runtime.create_handle(&pager).unwrap();
    drop(pager);
    runtime.collect_garbage();
    assert_eq!(
        result(
            &runtime,
            &runtime.call_handle(handle, "hasMorePagers", &[]).unwrap()
        ),
        true
    );
    let next = result(
        &runtime,
        &runtime.call_handle(handle, "nextPage", &[]).unwrap(),
    );
    assert_eq!(
        next,
        json!({"plugin_type":"ContentPager", "results":["sparrow"],
        "hasMore":false, "context":{"query":"bird"}})
    );
    runtime.dispose_handle(handle).unwrap();
    assert!(matches!(
        runtime.get_handle(handle),
        Err(PluginError::DisposedHandle { .. })
    ));
    runtime.disable().unwrap();
    assert_eq!(runtime.state(), PluginState::Loaded);
    runtime.unload().unwrap();
}

#[test]
fn http_uses_loopback_fixture() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "fixture received no request");
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("accept failed {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut buf = [0; 512];
        while !request.ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut buf).unwrap();
            assert_ne!(n, 0);
            assert!(request.len() + n <= 16384);
            request.extend_from_slice(&buf[..n]);
        }
        let body = "<article><h1>Birds &amp; nests</h1></article>";
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        String::from_utf8(request).unwrap()
    });
    let mut options = HttpOptions::new(["127.0.0.1"]);
    options.request_timeout = Duration::from_secs(5);
    let package = HttpPackage::new("synthetic-http", options).unwrap();
    let mut runtime = PluginRuntime::load_with_packages(
        "synthetic-http",
        SCRIPT,
        &json!({"packages":["Utilities"]}),
        &[&package],
    )
    .unwrap();
    runtime.enable().unwrap();
    let base = runtime
        .value_from_json(&json!(format!("http://{address}")))
        .unwrap();
    let response = result(
        &runtime,
        &runtime.call_source("getContentDetails", &[base]).unwrap(),
    );
    assert_eq!(response["code"], 200);
    assert_eq!(response["title"], "Birds & nests");
    assert_eq!(response["token"], "QUI");
    assert!(
        server
            .join()
            .unwrap()
            .starts_with("GET /fixture HTTP/1.1\r\n")
    );
    runtime.unload().unwrap();
}
