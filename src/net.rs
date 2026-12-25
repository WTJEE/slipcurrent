//! HTTP: JSON helpers, a progressively cached stream and resumable-free downloads.

use crate::paths;
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::{Condvar, Mutex};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use symphonia::core::io::MediaSource;

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(12)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .user_agent(concat!("Slipcurrent/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
});

pub fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// Request errors can carry the URL, and server URLs carry credentials: report the kind only.
fn clean(e: ureq::Error) -> anyhow::Error {
    match e {
        ureq::Error::StatusCode(c) => anyhow!("Serwer odpowiedział błędem {c}"),
        ureq::Error::HostNotFound => anyhow!("Nie znaleziono serwera"),
        ureq::Error::Timeout(_) => anyhow!("Serwer nie odpowiada"),
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed => anyhow!("Brak połączenia z serwerem"),
        _ => anyhow!("Błąd połączenia"),
    }
}

pub fn json(url: &str) -> Result<serde_json::Value> {
    let mut r = AGENT.get(url).call().map_err(clean)?;
    r.body_mut()
        .with_config()
        .limit(32 << 20)
        .read_json()
        .map_err(|_| anyhow!("Nieprawidłowa odpowiedź serwera"))
}

pub fn bytes(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut r = AGENT.get(url).call().map_err(clean)?;
    r.body_mut().with_config().limit(limit).read_to_vec().map_err(clean)
}

/// Downloads to `dest` through a `.part` file. Verifies length and, if known, MD5.
pub fn download(
    url: &str,
    dest: &Path,
    md5: Option<&str>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    let mut r = AGENT.get(url).call().map_err(clean)?;
    reject_error_document(&r)?;
    let total = r.body().content_length();
    let part = dest.with_extension("part");
    let result = (|| {
        let mut out = File::create(&part).context("Nie można zapisać pliku")?;
        let mut body = r.body_mut().as_reader();
        let mut hash = md5::Context::new();
        let mut buf = vec![0; 128 << 10];
        let mut done = 0;
        loop {
            if cancel.load(Relaxed) {
                bail!("Anulowano");
            }
            let n = body.read(&mut buf).context("Połączenie przerwane")?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).context("Nie można zapisać pliku (brak miejsca?)")?;
            hash.consume(&buf[..n]);
            done += n as u64;
            progress(done, total);
        }
        if total.is_some_and(|t| t != done) {
            bail!("Plik niekompletny");
        }
        if let Some(want) = md5
            && !want.eq_ignore_ascii_case(&format!("{:x}", hash.finalize()))
        {
            bail!("Suma kontrolna się nie zgadza");
        }
        out.sync_all()?;
        drop(out);
        std::fs::rename(&part, dest).context("Nie można zapisać pliku")
    })();
    if result.is_err() {
        std::fs::remove_file(&part).ok();
    }
    result
}

/// Subsonic reports failures as HTTP 200 with a JSON/XML document.
fn reject_error_document(r: &ureq::http::Response<ureq::Body>) -> Result<()> {
    match r.body().mime_type() {
        Some(m) if m.contains("json") || m.contains("xml") || m.contains("html") => {
            bail!("Serwer nie zwrócił pliku audio")
        }
        _ => Ok(()),
    }
}

#[derive(Default)]
struct Progress {
    written: u64,
    done: bool,
    failed: bool,
}

struct Shared {
    state: Mutex<Progress>,
    changed: Condvar,
    cancel: Arc<AtomicBool>,
}

/// Reads a file that is still being downloaded, waiting for bytes that have not arrived yet.
pub struct StreamReader {
    file: File,
    pos: u64,
    len: Option<u64>,
    shared: Arc<Shared>,
}

/// Where a stream is kept once it has been fetched completely.
pub fn cached_path(url: &str, ext: &str) -> PathBuf {
    // Drop per-request auth parameters so that the same song maps to the same file.
    let key: String = url
        .split(['?', '&'])
        .filter(|p| !["t=", "s=", "u="].iter().any(|k| p.starts_with(k)))
        .collect::<Vec<_>>()
        .join("&");
    paths::cache("stream").join(format!("{:x}.{}", md5::compute(key), paths::safe_name(ext)))
}

pub fn stream(url: &str, ext: &str, cancel: Arc<AtomicBool>) -> Result<StreamReader> {
    let dest = cached_path(url, ext);
    if let Ok(file) = File::open(&dest) {
        let len = file.metadata()?.len();
        let state = Progress { written: len, done: true, failed: false };
        let shared = Arc::new(Shared { state: state.into(), changed: Condvar::new(), cancel });
        return Ok(StreamReader { file, pos: 0, len: Some(len), shared });
    }
    let mut r = AGENT.get(url).call().map_err(clean)?;
    reject_error_document(&r)?;
    let len = r.body().content_length();
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let part = dest.with_extension(format!("{}-{}.part", std::process::id(), N.fetch_add(1, Relaxed)));
    let mut out = File::create(&part).context("Nie można zapisać bufora")?;
    let file = File::open(&part)?;
    let shared = Arc::new(Shared { state: Default::default(), changed: Condvar::new(), cancel });
    let s = shared.clone();
    std::thread::Builder::new().name("stream".into()).spawn(move || {
        let mut body = r.body_mut().as_reader();
        let mut buf = vec![0; 64 << 10];
        let mut written = 0u64;
        let ok = loop {
            if s.cancel.load(Relaxed) {
                break false;
            }
            match body.read(&mut buf) {
                Ok(0) => break len.is_none_or(|l| l == written),
                Ok(n) if out.write_all(&buf[..n]).is_ok() => {
                    written += n as u64;
                    s.state.lock().written = written;
                    s.changed.notify_all();
                }
                _ => break false,
            }
        };
        drop(out);
        if ok {
            std::fs::rename(&part, &dest).ok();
        } else {
            std::fs::remove_file(&part).ok();
        }
        let mut st = s.state.lock();
        st.done = true;
        st.failed = !ok;
        s.changed.notify_all();
    })?;
    Ok(StreamReader { file, pos: 0, len, shared })
}

impl Read for StreamReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.len.is_some_and(|l| self.pos >= l) {
            return Ok(0);
        }
        let available = {
            let mut st = self.shared.state.lock();
            loop {
                if self.shared.cancel.load(Relaxed) {
                    return Err(io::Error::other("anulowano"));
                }
                if st.written > self.pos {
                    break st.written - self.pos;
                }
                if st.failed {
                    return Err(io::Error::other("połączenie przerwane"));
                }
                if st.done {
                    return Ok(0);
                }
                self.shared.changed.wait_for(&mut st, Duration::from_millis(200));
            }
        };
        let n = buf.len().min(available as usize);
        let n = self.file.read(&mut buf[..n])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => self.len.ok_or_else(|| io::Error::other("nieznana długość"))? as i64 + d,
        };
        if target < 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.pos = self.file.seek(SeekFrom::Start(target as u64))?;
        Ok(self.pos)
    }
}

impl MediaSource for StreamReader {
    fn is_seekable(&self) -> bool {
        self.len.is_some()
    }
    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

/// Keeps the stream cache below `max` bytes, oldest files first.
pub fn trim_cache(max: u64) {
    let Ok(dir) = std::fs::read_dir(paths::cache("stream")) else { return };
    let mut files: Vec<_> = dir
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            if e.path().extension().is_some_and(|x| x == "part") {
                std::fs::remove_file(e.path()).ok();
                return None;
            }
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, len, path) in files {
        if total <= max {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}
