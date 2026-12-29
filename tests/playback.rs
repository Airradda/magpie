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

fn test_pattern(hls: bool) -> Vec<(String, Vec<u8>)> {
    gst::init().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.webm");
    let pipeline = gst::parse::launch(if hls {
        "videotestsrc num-buffers=35 ! video/x-raw,width=64,height=48,framerate=10/1,format=I420 ! openh264enc gop-size=10 ! h264parse ! mpegtsmux ! hlssink name=encoded target-duration=1"
    } else {
        "videotestsrc num-buffers=25 ! video/x-raw,width=64,height=48,framerate=10/1 ! vp8enc deadline=1 ! webmmux ! filesink name=encoded"
    }).unwrap().downcast::<gst::Pipeline>().unwrap();
    let sink = pipeline.by_name("encoded").unwrap();
    if hls {
        sink.set_property(
            "location",
            dir.path().join("segment%05d.ts").to_str().unwrap(),
        );
        sink.set_property(
            "playlist-location",
            dir.path().join("playlist.m3u8").to_str().unwrap(),
        );
    } else {
        sink.set_property("location", path.to_str().unwrap());
    }
    pipeline.set_state(gst::State::Playing).unwrap();
    let message = pipeline.bus().unwrap().timed_pop_filtered(
        gst::ClockTime::from_seconds(10),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    pipeline.set_state(gst::State::Null).unwrap();
    assert_eq!(message.unwrap().type_(), gst::MessageType::Eos);
    if !hls {
        return vec![("/modified".into(), std::fs::read(path).unwrap())];
    }
    let playlist = std::fs::read_to_string(dir.path().join("playlist.m3u8")).unwrap();
    let master = b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000\nlarge.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=400000\nmedium/list.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=100000\nsmall.m3u8\n";
    let mut resources = vec![
        ("/modified/master.m3u8".into(), master.to_vec()),
        (
            "/modified/medium/list.m3u8".into(),
            playlist.as_bytes().to_vec(),
        ),
    ];
    for name in playlist.lines().filter(|l| l.starts_with("segment")) {
        resources.push((
            format!("/modified/medium/{name}"),
            std::fs::read(dir.path().join(name)).unwrap(),
        ));
    }
    assert!(resources.len() >= 4);
    resources
}

#[test]
fn modified_webm_decodes_after_runtime_teardown() {
    playback(false);
}

#[test]
fn modified_hls_playlist_and_segments_decode_after_teardown() {
    playback(true);
}

fn playback(hls: bool) {
    let mut resources = test_pattern(hls);
    resources.push((
        "/modified/captions.vtt".into(),
        "WEBVTT\n\n00:00:00.200 --> 00:00:01.000\nFirst\n\n00:00:01.000 --> 00:00:03.500\nCafé"
            .as_bytes()
            .to_vec(),
    ));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let url = format!(
        "http://{}/original{}",
        address,
        if hls { "/master.m3u8" } else { "" }
    );
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        for (index, (path, bytes)) in resources.into_iter().enumerate() {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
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
            assert!(request.starts_with(&format!("get {path} http/1.1\r\n")));
            assert!(request.contains(&format!("\r\nx-test: playback-{index}\r\n")));
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
            stream.write_all(&bytes).unwrap();
        }
    });
    let mut runtime = PluginRuntime::load(
        "video",
        r#"
        source.enable = source.disable = () => {};
        source.clip = () => new VideoUrlSource({requestModifier:{
            count: 0, modifyRequest(url, headers) {
                headers["X-Test"]="playback-" + this.count++;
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
    let video = if hls {
        media.play_hls_master_vod(&url, 500_000)
    } else {
        media.play_webm(&url)
    }
    .unwrap();
    let captions = media
        .load_webvtt(&format!("http://{address}/original/captions.vtt"))
        .unwrap();
    server.join().unwrap();
    drop(media);
    runtime.unload().unwrap();
    assert_eq!(captions.at(Duration::ZERO).count(), 0);
    assert_eq!(
        captions.at(Duration::from_secs(1)).collect::<Vec<_>>(),
        ["Café"]
    );
    assert_eq!(
        captions.at(Duration::from_millis(200)).collect::<Vec<_>>(),
        ["First"]
    );
    assert_eq!(captions.at(Duration::from_millis(3500)).count(), 0);
    video.take_frame_ready();
    if !hls {
        video.seek(Duration::from_secs(1), true).unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let minimum = Duration::from_millis(if hls { 2100 } else { 900 });
    while !video.take_frame_ready() || video.position() < minimum {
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
