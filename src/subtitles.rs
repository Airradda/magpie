//! Offline, plain-text WebVTT cues for a selected media session.
use crate::http::media::MediaSession;
use anyhow::{Context, Result, bail, ensure};
use gpui_video_player::gst::{self, prelude::*};
use gstreamer_app::{AppSink, AppSrc};
use std::time::Duration;

#[derive(Debug)]
struct Cue {
    start: Duration,
    end: Duration,
    text: String,
}

/// Owned timed text. Lookup is independent of the plugin and playback direction.
#[derive(Debug)]
pub struct SubtitleTrack(Vec<Cue>);

impl SubtitleTrack {
    /// All active plain-text cues, including overlaps. End times are exclusive.
    pub fn at(&self, position: Duration) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(move |cue| cue.start <= position && position < cue.end)
            .map(|cue| cue.text.as_str())
    }
}

impl MediaSession<'_> {
    /// Fetch one complete sidecar through this source's request modifier.
    pub fn load_webvtt(&self, url: &str) -> Result<SubtitleTrack> {
        let response = self.get(url, None)?;
        ensure!(
            response.status == 200 && !response.headers.contains_key("content-range"),
            "expected complete subtitle response, received HTTP {}",
            response.status
        );
        parse(response.body)
    }
}

fn parse(bytes: Vec<u8>) -> Result<SubtitleTrack> {
    ensure!(bytes.len() <= 1024 * 1024, "WebVTT exceeds 1 MiB");
    let mut text = String::from_utf8(bytes)?;
    // Give header validation and subparse the same WebVTT line boundaries.
    if text.contains('\r') {
        text = text.replace("\r\n", "\n").replace('\r', "\n");
    }
    let header = text
        .strip_prefix('\u{feff}')
        .unwrap_or(&text)
        .lines()
        .next()
        .unwrap_or_default();
    ensure!(
        header == "WEBVTT" || header.starts_with("WEBVTT ") || header.starts_with("WEBVTT\t"),
        "missing WebVTT header"
    );
    ensure!(!text.contains('\0'), "NUL in WebVTT");
    // Finish the final cue even when the file ends without a blank line.
    let mut bytes = text.into_bytes();
    bytes.extend_from_slice(b"\n\n");
    gst::init()?;
    let pipeline = gst::parse::launch(
        "appsrc name=input caps=application/x-subtitle-vtt ! subparse ! text/x-raw,format=utf8 ! appsink name=cues sync=false wait-on-eos=false"
    )?.downcast::<gst::Pipeline>().ok().context("missing WebVTT pipeline")?;
    let source = pipeline
        .by_name("input")
        .and_then(|e| e.downcast::<AppSrc>().ok())
        .context("missing WebVTT source")?;
    let sink = pipeline
        .by_name("cues")
        .and_then(|e| e.downcast::<AppSink>().ok())
        .context("missing WebVTT sink")?;
    let result = collect(&pipeline, &source, &sink, bytes);
    pipeline.set_state(gst::State::Null)?;
    result
}

fn collect(
    pipeline: &gst::Pipeline,
    source: &AppSrc,
    sink: &AppSink,
    bytes: Vec<u8>,
) -> Result<SubtitleTrack> {
    let bus = pipeline.bus().context("missing WebVTT bus")?;
    pipeline.set_state(gst::State::Playing)?;
    source.push_buffer(gst::Buffer::from_mut_slice(bytes))?;
    source.end_of_stream()?;
    let message = bus
        .timed_pop_filtered(
            gst::ClockTime::from_seconds(5),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
        .context("WebVTT parser timed out")?;
    if let gst::MessageView::Error(err) = message.view() {
        bail!("WebVTT parser failed: {}", err.error());
    }
    let mut cues = Vec::new();
    while let Some(sample) = sink.try_pull_sample(gst::ClockTime::ZERO) {
        let buffer = sample.buffer().context("missing cue data")?;
        let start = Duration::from_nanos(buffer.pts().context("missing cue start")?.nseconds());
        let duration = Duration::from_nanos(
            buffer
                .duration()
                .context("missing cue duration")?
                .nseconds(),
        );
        let map = buffer.map_readable()?;
        let text = std::str::from_utf8(map.as_slice())?.to_owned();
        cues.push(Cue {
            start,
            end: start + duration,
            text,
        });
    }
    ensure!(!cues.is_empty(), "no usable WebVTT cues");
    Ok(SubtitleTrack(cues))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_all_webvtt_line_endings() {
        for ending in ["\r", "\n", "\r\n"] {
            let input = ["WEBVTT", "", "00:00:01.000 --> 00:00:03.000", "Hello", ""].join(ending);
            let track = parse(input.into_bytes()).unwrap();
            assert_eq!(
                track.at(Duration::from_secs(1)).collect::<Vec<_>>(),
                ["Hello"]
            );
        }
    }

    #[test]
    fn overlapping_cues_survive_backward_seeks() {
        let track=parse(b"WEBVTT\r\n\r\n00:00:01.000 --> 00:00:03.000\r\nOne\r\n\r\n00:00:02.000 --> 00:00:04.000\r\nTwo".to_vec()).unwrap();
        assert_eq!(
            track.at(Duration::from_secs(3)).collect::<Vec<_>>(),
            ["Two"]
        );
        assert_eq!(
            track.at(Duration::from_secs(2)).collect::<Vec<_>>(),
            ["One", "Two"]
        );
    }

    #[test]
    fn rejects_non_webvtt_and_excessive_input() {
        for bytes in [
            b"WEBVTTwrong\n".to_vec(),
            b"<html>".to_vec(),
            b"WEBVTT\n\n\xff".to_vec(),
            vec![0; 1024 * 1024 + 1],
        ] {
            assert!(parse(bytes).is_err());
        }
    }
}
