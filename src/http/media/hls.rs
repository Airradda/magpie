//! A deliberately narrow HLS subset for bounded, continuous MPEG-TS VOD.
use super::{MediaResponse, MediaSession, parse_allowed_url};
use anyhow::{Context, Result, bail, ensure};
use url::Url;

const MAX_SEGMENTS: usize = 256;

impl MediaSession<'_> {
    pub(crate) fn hls_transport_stream(&self, url: &str) -> Result<Vec<u8>> {
        let playlist = self.get(url, None)?;
        complete(&playlist)?;
        let base = Url::parse(&playlist.url)?;
        let segments = parse(std::str::from_utf8(&playlist.body)?, &base, &self.allowed)?;
        let mut stream = Vec::new();
        for segment in segments {
            let response = self.get(segment.as_str(), None)?;
            complete(&response)?;
            ensure!(
                response.body.len() <= self.response_limit - stream.len(),
                "HLS exceeds the media byte limit"
            );
            ensure!(
                !response.body.is_empty()
                    && response.body.len().is_multiple_of(188)
                    && response
                        .body
                        .chunks_exact(188)
                        .all(|packet| packet[0] == 0x47),
                "expected 188-byte MPEG-TS packets"
            );
            stream.extend_from_slice(&response.body);
        }
        Ok(stream)
    }
}

fn complete(response: &MediaResponse) -> Result<()> {
    ensure!(
        response.status == 200 && !response.headers.contains_key("content-range"),
        "expected complete HLS resource, received HTTP {}",
        response.status
    );
    Ok(())
}

// Validate the entire playlist before making any segment requests.
fn parse(text: &str, base: &Url, allowed: &[String]) -> Result<Vec<Url>> {
    let mut lines = text.lines();
    ensure!(lines.next() == Some("#EXTM3U"), "missing HLS header");
    let mut segments = Vec::new();
    let mut pending = false;
    let mut ended = false;
    let mut target = false;
    for line in lines {
        if line.is_empty() || (line.starts_with('#') && !line.starts_with("#EXT")) {
            continue;
        }
        ensure!(!ended, "unexpected content after ENDLIST");
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let (duration, _) = info.split_once(',').context("missing EXTINF comma")?;
            let seconds = duration.parse::<f64>()?;
            ensure!(
                !pending && seconds.is_finite() && seconds > 0.,
                "invalid segment duration"
            );
            pending = true;
        } else if let Some(duration) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            ensure!(
                !target && duration.parse::<u64>()? > 0,
                "invalid target duration"
            );
            target = true;
        } else if line == "#EXT-X-ENDLIST" {
            ended = true;
        } else if line == "#EXT-X-PLAYLIST-TYPE:VOD" || line == "#EXT-X-INDEPENDENT-SEGMENTS" {
            continue;
        } else if let Some(n) = line
            .strip_prefix("#EXT-X-VERSION:")
            .or_else(|| line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:"))
        {
            n.parse::<u64>()?;
        } else if line.starts_with('#') {
            bail!("unsupported HLS directive");
        } else {
            ensure!(
                pending && segments.len() < MAX_SEGMENTS && !line.contains(char::is_whitespace),
                "invalid or excessive HLS segments"
            );
            let url = base.join(line)?;
            ensure!(url.as_str().len() <= 16384, "excessive segment URL length");
            ensure!(
                url.username().is_empty()
                    && url.password().is_none()
                    && (base.scheme() != "https" || url.scheme() == "https")
                    && parse_allowed_url(url.as_str(), allowed).is_ok(),
                "disallowed segment URL"
            );
            segments.push(url);
            pending = false;
        }
    }
    ensure!(
        target && ended && !pending && !segments.is_empty(),
        "incomplete HLS media playlist"
    );
    Ok(segments)
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n";
    fn playlist(body: &str) -> Result<Vec<Url>> {
        parse(
            &format!("{HEADER}{body}"),
            &Url::parse("https://cdn.test/path/list.m3u8")?,
            &["cdn.test".into()],
        )
    }
    #[test]
    fn resolves_relative_segments_and_preserves_queries() {
        let urls = playlist("#EXTINF:1.5,\r\n../a.ts?q=1\r\n#EXT-X-ENDLIST").unwrap();
        assert_eq!(urls[0].as_str(), "https://cdn.test/a.ts?q=1");
    }
    #[test]
    fn rejects_unsupported_or_incomplete_playlists() {
        for tag in [
            "#EXT-X-STREAM-INF:BANDWIDTH=10",
            "#EXT-X-KEY:METHOD=AES-128",
            "#EXT-X-MAP:URI=x",
            "#EXT-X-DISCONTINUITY",
            "#EXT-X-BYTERANGE:20",
        ] {
            assert!(playlist(&format!("{tag}\n#EXTINF:1,\na.ts\n#EXT-X-ENDLIST")).is_err());
        }
        for uri in [
            "http://cdn.test/a",
            "//other.test/a",
            "https://user@cdn.test/a",
            "file:///a",
        ] {
            assert!(playlist(&format!("#EXTINF:1,\n{uri}\n#EXT-X-ENDLIST")).is_err());
        }
        assert!(playlist("#EXTINF:1,\na.ts").is_err());
        assert!(playlist("#EXTINF:1,\n#EXT-X-ENDLIST").is_err());
        assert!(
            playlist(&format!(
                "{}#EXT-X-ENDLIST",
                "#EXTINF:1,\na.ts\n".repeat(MAX_SEGMENTS + 1)
            ))
            .is_err()
        );
    }
}
