//! Bounded direct-file playback. GStreamer receives bytes, never a provider URL.
use crate::http::media::MediaSession;
use anyhow::{Context, Result, ensure};
use gpui_video_player::{Video, gst};
use gst::prelude::*;
use gstreamer_app::{AppSink, AppSrc, AppSrcCallbacks, AppStreamType};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

impl MediaSession<'_> {
    /// Fetch a complete WebM through the retained modifier and start playback.
    /// Call on the plugin owner thread, off the UI thread. The returned player
    /// owns the bytes independently of the plugin runtime.
    pub fn play_webm(&self, url: &str) -> Result<Video> {
        let response = self.get(url, None)?;
        ensure!(
            response.status == 200 && !response.headers.contains_key("content-range"),
            "expected a complete media response, received HTTP {}",
            response.status
        );
        ensure!(
            response.body.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]),
            "missing WebM EBML header"
        );
        play(response.body)
    }
}

fn play(bytes: Vec<u8>) -> Result<Video> {
    gst::init()?;
    let sink_bin = gst::parse::bin_from_description(
        "videoconvert ! videoscale ! video/x-raw,format=NV12,pixel-aspect-ratio=1/1,width=(int)[4,16384,4],height=(int)[2,16384,2] ! appsink name=gpui_video drop=true max-buffers=3 enable-last-sample=false",
        true,
    )?;
    let sink = sink_bin
        .by_name("gpui_video")
        .and_then(|s| s.downcast::<AppSink>().ok())
        .context("missing player appsink")?;
    let pipeline = gst::ElementFactory::make("playbin")
        .property("uri", "appsrc://")
        .property("video-sink", &sink_bin)
        .build()?
        .downcast::<gst::Pipeline>()
        .ok()
        .context("playbin is not a pipeline")?;
    let data = gst::Buffer::from_mut_slice(bytes);
    pipeline.connect("source-setup", false, move |args| {
        if let Ok(src) = args[1].get::<AppSrc>() {
            install_source(&src, data.clone());
        }
        None
    });
    Ok(Video::from_gst_pipeline(pipeline, sink, None)?)
}

fn install_source(src: &AppSrc, data: gst::Buffer) {
    let size = data.size();
    src.set_caps(Some(&gst::Caps::builder("video/webm").build()));
    src.set_format(gst::Format::Bytes);
    src.set_size(size as i64);
    src.set_stream_type(AppStreamType::Seekable);
    let cursor = Arc::new(AtomicUsize::new(0));
    let seek = cursor.clone();
    src.set_callbacks(
        AppSrcCallbacks::builder()
            .seek_data(move |_, offset| {
                if offset > size as u64 {
                    return false;
                }
                seek.store(offset as usize, Ordering::SeqCst);
                true
            })
            .need_data(move |src, length| {
                let start = cursor.load(Ordering::SeqCst);
                if start == size || length == 0 {
                    let _ = src.end_of_stream();
                    return;
                }
                let end = start.saturating_add(length as usize).min(size);
                let Ok(buffer) = data.copy_region(gst::BufferCopyFlags::MEMORY, start..end) else {
                    let _ = src.end_of_stream();
                    return;
                };
                if src.push_buffer(buffer).is_ok() {
                    cursor.store(end, Ordering::SeqCst);
                }
            })
            .build(),
    );
}
