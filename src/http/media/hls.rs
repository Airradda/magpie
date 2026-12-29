//! A deliberately narrow HLS subset for bounded, continuous MPEG-TS VOD.
use super::{MediaResponse, MediaSession, parse_allowed_url};
use anyhow::{Context, Result, bail, ensure};
use url::Url;

const MAX_SEGMENTS: usize = 256;

impl MediaSession<'_> {
    pub(crate) fn hls_variant(&self, url: &str, limit: u64) -> Result<Url> {
        ensure!(limit > 0, "bandwidth limit must be positive");
        let master = self.get(url, None)?;
        complete(&master)?;
        ensure!(
            master.body.len() <= 1024 * 1024,
            "master playlist exceeds 1 MiB"
        );
        select_variant(
            std::str::from_utf8(&master.body)?,
            &Url::parse(&master.url)?,
            &self.allowed,
            limit,
        )
    }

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

fn resource_url(base: &Url, line: &str, allowed: &[String]) -> Result<Url> {
    ensure!(
        !line.is_empty() && !line.contains(char::is_whitespace),
        "invalid HLS URI"
    );
    let url = base.join(line)?;
    ensure!(url.as_str().len() <= 16384, "excessive HLS URL length");
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && (base.scheme() != "https" || url.scheme() == "https")
            && parse_allowed_url(url.as_str(), allowed).is_ok(),
        "disallowed HLS URL"
    );
    Ok(url)
}

// Quoted CODECS values can contain commas. Only peak BANDWIDTH determines
// eligibility, regardless of attribute order or AVERAGE-BANDWIDTH.
fn bandwidth(mut attrs: &str) -> Result<u64> {
    let mut peak = None;
    let mut names = std::collections::BTreeSet::new();
    loop {
        let (key, rest) = attrs
            .split_once('=')
            .context("missing HLS attribute value")?;
        ensure!(
            !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
                && names.insert(key),
            "invalid or duplicate attribute"
        );
        let quoted = rest.starts_with('"');
        let (value, tail) = if let Some(rest) = rest.strip_prefix('"') {
            rest.split_once('"').context("unterminated HLS attribute")?
        } else {
            rest.split_at(rest.find(',').unwrap_or(rest.len()))
        };
        ensure!(!value.is_empty(), "empty HLS attribute");
        match key {
            "BANDWIDTH" => {
                ensure!(
                    !quoted && value.bytes().all(|b| b.is_ascii_digit()),
                    "invalid bandwidth"
                );
                peak = Some(value.parse::<u64>()?);
            }
            "AUDIO" | "VIDEO" | "SUBTITLES" => bail!("external HLS renditions are unsupported"),
            "CLOSED-CAPTIONS" if value != "NONE" || quoted => bail!("unsupported caption group"),
            _ => {}
        }
        if tail.is_empty() {
            break;
        }
        attrs = tail
            .strip_prefix(',')
            .context("invalid HLS attribute separator")?;
    }
    peak.filter(|p| *p > 0).context("missing or zero bandwidth")
}

fn select_variant(text: &str, base: &Url, allowed: &[String], limit: u64) -> Result<Url> {
    let mut lines = text.lines();
    ensure!(lines.next() == Some("#EXTM3U"), "missing HLS header");
    let mut best = None;
    let mut best_rate = 0;
    let mut pending = None;
    for line in lines {
        if line.is_empty() || (line.starts_with('#') && !line.starts_with("#EXT")) {
            continue;
        }
        if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            ensure!(pending.is_none(), "variant URI missing");
            pending = Some(bandwidth(attrs)?);
        } else if line == "#EXT-X-INDEPENDENT-SEGMENTS" || line.starts_with("#EXT-X-VERSION:") {
            ensure!(pending.is_none(), "variant URI missing");
        } else {
            ensure!(
                !line.starts_with('#'),
                "unsupported master playlist directive"
            );
            let rate = pending.take().context("unexpected variant URI")?;
            if rate <= limit && rate > best_rate {
                best = Some(line);
                best_rate = rate;
            }
        }
    }
    ensure!(pending.is_none(), "variant URI missing");
    resource_url(
        base,
        best.context("no HLS variant within the bandwidth limit")?,
        allowed,
    )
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
                pending && segments.len() < MAX_SEGMENTS,
                "invalid or excessive HLS segments"
            );
            segments.push(resource_url(base, line, allowed)?);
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

#[cfg(test)]
mod master_tests {
    use super::*;
    fn select(body: &str, limit: u64) -> Result<Url> {
        select_variant(
            &format!("#EXTM3U\n{body}"),
            &Url::parse("https://cdn.test/path/master.m3u8")?,
            &["cdn.test".into()],
            limit,
        )
    }

    #[test]
    fn peak_cap_is_inclusive_and_ties_keep_the_first_variant() {
        let variants = "#EXT-X-STREAM-INF:CODECS=\"avc1,mp4a\",BANDWIDTH=500\n../first.m3u8?x=1\n#EXT-X-STREAM-INF:BANDWIDTH=500\ntie\n#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=90,BANDWIDTH=800\nlarge\n#EXT-X-STREAM-INF:BANDWIDTH=200\nsmall";
        assert_eq!(
            select(variants, 500).unwrap().as_str(),
            "https://cdn.test/first.m3u8?x=1"
        );
        assert_eq!(select(variants, 499).unwrap().path(), "/path/small");
        assert!(select(variants, 199).is_err());
    }

    #[test]
    fn rejects_invalid_or_unsafe_masters() {
        for attrs in [
            "BANDWIDTH=0",
            "BANDWIDTH=1,BANDWIDTH=2",
            "AVERAGE-BANDWIDTH=1",
            "BANDWIDTH=1,AUDIO=\"group\"",
            "CODECS=\"bad,BANDWIDTH=1",
            "BANDWIDTH=18446744073709551616",
        ] {
            assert!(select(&format!("#EXT-X-STREAM-INF:{attrs}\nlist"), 10).is_err());
        }
        for uri in [
            "",
            "http://cdn.test/list",
            "//other.test/list",
            "file:///list",
            "list\n#EXT-X-ENDLIST",
            "list\n#EXT-X-STREAM-INF:BANDWIDTH=2",
        ] {
            assert!(select(&format!("#EXT-X-STREAM-INF:BANDWIDTH=1\n{uri}"), 10).is_err());
        }
    }
}
