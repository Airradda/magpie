use super::{MediaError, MediaResponse, MediaSession};
use std::io::Write;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error("media download exceeds the host byte limit")]
    Limit,
    #[error("expected partial content, received HTTP {0}")]
    Status(u16),
    #[error("invalid or inconsistent media byte range")]
    Range,
    #[error("multi-request download requires a stable strong ETag")]
    Validator,
    #[error("writing media download failed: {0}")]
    Write(#[from] std::io::Error),
}

impl MediaSession<'_> {
    /// Download a range-addressable file sequentially on the plugin owner thread.
    /// Use a temporary destination and discard it on failure. The caller owns
    /// flushing and publishing the completed output.
    pub fn download_to(
        &self,
        url: &str,
        max_bytes: u64,
        output: &mut impl Write,
    ) -> Result<u64, DownloadError> {
        if max_bytes == 0 {
            return Err(DownloadError::Limit);
        }
        let chunk = self.response_limit.min(1024 * 1024) as u64;
        let mut start = 0u64;
        let mut total = None;
        let mut validator = None;
        loop {
            let end = start
                .saturating_add(chunk - 1)
                .min(total.unwrap_or(max_bytes) - 1);
            let response = self.get(url, Some(&format!("bytes={start}-{end}")))?;
            let size = validate_range(&response, start, end)?;
            if size > max_bytes {
                return Err(DownloadError::Limit);
            }
            if total.is_some_and(|previous| previous != size) {
                return Err(DownloadError::Range);
            }
            let next = start + response.body.len() as u64;
            if start != 0 || next < size {
                let tag = strong_etag(&response).ok_or(DownloadError::Validator)?;
                if validator.get_or_insert_with(|| tag.to_owned()) != tag {
                    return Err(DownloadError::Validator);
                }
            }
            output.write_all(&response.body)?;
            if next == size {
                return Ok(size);
            }
            total = Some(size);
            start = next;
        }
    }
}

fn strong_etag(response: &MediaResponse) -> Option<&str> {
    let [tag] = response.headers.get("etag")?.as_slice() else {
        return None;
    };
    let opaque = tag.strip_prefix('"')?.strip_suffix('"')?;
    opaque
        .bytes()
        .all(|b| b == b'!' || (b'#'..=b'~').contains(&b))
        .then_some(tag)
}

fn validate_range(response: &MediaResponse, start: u64, end: u64) -> Result<u64, DownloadError> {
    use DownloadError::Range;
    if response.status != 206 {
        return Err(DownloadError::Status(response.status));
    }
    if let Some(encodings) = response.headers.get("content-encoding")
        && !matches!(encodings.as_slice(), [encoding] if encoding.eq_ignore_ascii_case("identity"))
    {
        return Err(Range);
    }
    let [header] = response
        .headers
        .get("content-range")
        .ok_or(Range)?
        .as_slice()
    else {
        return Err(Range);
    };
    let (unit, value) = header.split_once(' ').ok_or(Range)?;
    let (span, size) = value.split_once('/').ok_or(Range)?;
    let (first, last) = span.split_once('-').ok_or(Range)?;
    let number = |s: &str| {
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Range);
        }
        s.parse::<u64>().map_err(|_| Range)
    };
    let size = number(size)?;
    if !unit.eq_ignore_ascii_case("bytes")
        || size <= start
        || number(first)? != start
        || number(last)? != end.min(size - 1)
        || response.body.len() as u64 != end.min(size - 1) - start + 1
    {
        return Err(Range);
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn partial() -> MediaResponse {
        MediaResponse {
            status: 206,
            url: String::new(),
            headers: [("content-range".into(), vec!["bytes 3-5/8".into()])].into(),
            body: vec![3, 4, 5],
        }
    }

    #[test]
    fn rejects_ignored_ambiguous_compressed_and_truncated_ranges() {
        let mut response = partial();
        response.status = 200;
        assert!(matches!(
            validate_range(&response, 3, 5),
            Err(DownloadError::Status(200))
        ));
        for range in [
            "bytes 0-2/8",
            "bytes 3-4/8",
            "bytes 3-5/*",
            "bytes 3-5/5",
            "bytes 3-5/0",
            "items 3-5/8",
            "bytes +3-5/8",
        ] {
            let mut response = partial();
            response
                .headers
                .insert("content-range".into(), vec![range.into()]);
            assert!(validate_range(&response, 3, 5).is_err(), "{range}");
        }
        let mut response = partial();
        response
            .headers
            .get_mut("content-range")
            .unwrap()
            .push("bytes 3-5/8".into());
        assert!(validate_range(&response, 3, 5).is_err());
        let mut response = partial();
        response
            .headers
            .insert("content-encoding".into(), vec!["gzip".into()]);
        assert!(validate_range(&response, 3, 5).is_err());
        let mut response = partial();
        response.body.pop();
        assert!(validate_range(&response, 3, 5).is_err());
    }

    #[test]
    fn rejects_missing_weak_and_conflicting_validators() {
        let mut response = partial();
        assert_eq!(strong_etag(&response), None);
        for values in [
            vec!["W/\"weak\""],
            vec!["unquoted"],
            vec!["\"a\"", "\"b\""],
            vec!["\"a\", \"b\""],
        ] {
            response.headers.insert(
                "etag".into(),
                values.into_iter().map(String::from).collect(),
            );
            assert_eq!(strong_etag(&response), None);
        }
    }
}
