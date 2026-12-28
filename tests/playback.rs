//! Native GStreamer test, separate from the QuickJS-only compatibility harness.
use gpui_video_player::gst;
use gst::prelude::*;
use magpie::{
    http::{HttpOptions, HttpPackage},
    runtime::PluginRuntime,
};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

fn test_pattern() -> Vec<u8> {
    gst::init().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.webm");
    let pipeline = gst::parse::launch(
        "videotestsrc num-buffers=25 ! video/x-raw,width=64,height=48,framerate=10/1 ! vp8enc deadline=1 ! webmmux ! filesink name=encoded"
    ).unwrap().downcast::<gst::Pipeline>().unwrap();
    pipeline
        .by_name("encoded")
        .unwrap()
        .set_property("location", path.to_str().unwrap());
    pipeline.set_state(gst::State::Playing).unwrap();
    let message = pipeline.bus().unwrap().timed_pop_filtered(
        gst::ClockTime::from_seconds(10),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    pipeline.set_state(gst::State::Null).unwrap();
    assert_eq!(message.unwrap().type_(), gst::MessageType::Eos);
    std::fs::read(path).unwrap()
}

#[test]
fn modified_webm_decodes_after_runtime_teardown() {
    let bytes = test_pattern();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/original", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("fixture accept failed {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut buf = [0; 512];
        while !request.ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 0 && request.len() + n <= 16384);
            request.extend_from_slice(&buf[..n]);
        }
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /modified http/1.1\r\n"));
        assert!(request.contains("\r\nx-test: playback\r\n"));
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: video/webm\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
        stream.write_all(&bytes).unwrap();
    });
    let mut runtime = PluginRuntime::load(
        "video",
        r#"
        source.enable = source.disable = () => {};
        source.clip = () => new VideoUrlSource({requestModifier:{
            modifyRequest(url, headers) {
                headers["X-Test"]="playback";
                return {url:url.replace("/original","/modified"),headers};
            }
        }});
    "#,
        &json!({}),
    )
    .unwrap();
    runtime.enable().unwrap();
    let package = HttpPackage::new("video", HttpOptions::new(["127.0.0.1"])).unwrap();
    let media = package
        .media_session(&runtime, &runtime.call_source("clip", &[]).unwrap())
        .unwrap();
    let video = media.play_webm(&url).unwrap();
    server.join().unwrap();
    drop(media);
    runtime.unload().unwrap();
    video.take_frame_ready();
    video.seek(Duration::from_secs(1), true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !video.take_frame_ready() || video.position() < Duration::from_millis(900) {
        assert!(Instant::now() < deadline, "no decoded frame");
        thread::sleep(Duration::from_millis(10));
    }
    let (frame, width, height) = video.current_frame_data().unwrap();
    assert_eq!((width, height), (64, 48));
    assert_eq!(frame.len(), 64 * 48 * 3 / 2);
    assert!(frame.iter().any(|byte| *byte != 0));
    let pipeline = video.pipeline();
    drop(video);
    assert_eq!(pipeline.current_state(), gst::State::Null);
}
