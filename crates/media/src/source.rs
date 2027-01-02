//! The file to play: one on the disk, or a download that goes away with the player.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use crate::MAX_BYTES;

/// How long the other side may say nothing. A slow connection takes long for a large file, and that is fine.
const SILENCE: Duration = Duration::from_secs(30);

pub(crate) enum MediaSource {
    Local(PathBuf),
    Temp(tempfile::NamedTempFile),
}

impl MediaSource {
    pub fn path(&self) -> &Path {
        match self {
            Self::Local(path) => path,
            Self::Temp(file) => file.path(),
        }
    }

    /// `all` is the time that a download may take, and `stop` is asked between its parts.
    pub fn open(url: &str, all: Option<Duration>, stop: impl Fn() -> bool) -> Result<Self, String> {
        if url.starts_with("file://") {
            let path = file_path_from_url(url).ok_or("its address is wrong")?;
            return if path.is_file() { Ok(Self::Local(path)) } else { Err("the file isn't on disk".into()) };
        }
        if !url.starts_with("https://") {
            return Err("its address can't be opened".into());
        }
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .timeout_global(all)
            .timeout_resolve(Some(SILENCE))
            .timeout_connect(Some(SILENCE))
            .timeout_per_read(Some(SILENCE))
            .max_redirects(5)
            .build();
        let agent = ureq::Agent::new_with_config(config);
        let response = agent.get(url).call().map_err(|_| "it couldn't be downloaded")?;
        let mut file = tempfile::NamedTempFile::new().map_err(|_| "a temporary file couldn't be created")?;
        let mut reader = response.into_body().into_reader();
        let (mut part, mut total) = (vec![0; 64 << 10], 0);
        loop {
            if stop() {
                return Err("canceled".into());
            }
            let n = reader.read(&mut part).map_err(|_| "the download broke off")?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > MAX_BYTES {
                return Err("it is larger than 100 MB".into());
            }
            file.write_all(&part[..n]).map_err(|_| "it couldn't be saved")?;
        }
        file.flush().map_err(|_| "it couldn't be saved")?;
        Ok(Self::Temp(file))
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let (mut bytes, mut out) = (text.bytes(), Vec::with_capacity(text.len()));
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let mut digit = || (bytes.next()? as char).to_digit(16);
            (digit()? << 4 | digit()?) as u8
        } else {
            byte
        };
        if byte == 0 {
            return None;
        }
        out.push(byte);
    }
    String::from_utf8(out).ok()
}

fn file_path_from_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let path = percent_decode(rest.strip_prefix("localhost").unwrap_or(rest))?;
    if !path.starts_with('/') {
        return None;
    }
    // `/C:/Users` on Windows.
    let drive = cfg!(windows) && path.as_bytes().get(2) == Some(&b':') && path.as_bytes()[1].is_ascii_alphabetic();
    Some(PathBuf::from(if drive { &path[1..] } else { &path }))
}

#[test]
fn file_addresses_are_decoded_and_others_refused() {
    let path = |url| file_path_from_url(url);
    assert!(path("file:///tmp/my%20video.mp4").unwrap().to_string_lossy().ends_with("my video.mp4"));
    assert!(path("file://localhost/tmp/a.mp4").unwrap().to_string_lossy().ends_with("a.mp4"));
    for wrong in
        ["file:///tmp/a%00.mp4", "file:///tmp/a%2", "file:///tmp/a%zz", "file://server/a.mp4", "https://x.y/a.mp4"]
    {
        assert!(path(wrong).is_none(), "{wrong}");
    }
    for wrong in
        ["ftp://example.com/a.mp4", "http://example.com/a.mp4", "javascript:alert(1)", "file:///none/at/all.mp4"]
    {
        assert!(MediaSource::open(wrong, None, || false).is_err(), "{wrong}");
    }
}
