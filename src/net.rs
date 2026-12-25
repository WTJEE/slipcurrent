//! HTTP: JSON helpers, a progressively cached stream and resumable-free downloads.

use crate::paths;
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::{Condvar, Mutex};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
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
        ureq::Error::StatusCode(c) => anyhow!("The server returned error {c}"),
        ureq::Error::HostNotFound => anyhow!("Server not found"),
        ureq::Error::Timeout(_) => anyhow!("The server isn't responding"),
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed => anyhow!("Can't connect to the server"),
        _ => anyhow!("Connection error"),
    }
}

pub fn json(url: &str) -> Result<serde_json::Value> {
    let mut r = AGENT.get(url).call().map_err(clean)?;
    r.body_mut()
        .with_config()
        .limit(32 << 20)
        .read_json()
        .map_err(|_| anyhow!("The server sent an invalid response"))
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
        let mut out = File::create(&part).context("Can't save the file")?;
        let mut body = r.body_mut().as_reader();
        let mut hash = md5::Context::new();
        let mut buf = vec![0; 128 << 10];
        let mut done = 0;
        loop {
            if cancel.load(Relaxed) {
                bail!("Cancelled");
            }
            let n = body.read(&mut buf).context("The connection was lost")?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).context("Can't save the file (disk full?)")?;
            hash.consume(&buf[..n]);
            done += n as u64;
            progress(done, total);
        }
        if total.is_some_and(|t| t != done) {
            bail!("The file is incomplete");
        }
        if let Some(want) = md5
            && !want.eq_ignore_ascii_case(&format!("{:x}", hash.finalize()))
        {
            bail!("The checksum doesn't match");
        }
        out.sync_all()?;
        drop(out);
        paths::settle(&part, dest).context("Can't save the file")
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
            bail!("The server didn't return an audio file")
        }
        _ => Ok(()),
    }
}

/// A file on its way here. Whoever wants to hear it joins the same download, so a song that was
/// fetched ahead of a click starts with what has already arrived.
struct Live {
    state: Mutex<Progress>,
    changed: Condvar,
    part: PathBuf,
}

#[derive(Default)]
struct Progress {
    /// The server has answered, and said this much is coming.
    open: Option<Option<u64>>,
    written: u64,
    done: bool,
    failed: Option<String>,
    readers: usize,
    /// Without a reader the download goes on until this moment, up to so many bytes.
    hold: Option<(Instant, u64)>,
}

static LIVE: LazyLock<Mutex<HashMap<PathBuf, Arc<Live>>>> = LazyLock::new(Default::default);

const DROPPED: &str = "cancelled";

impl Live {
    /// The download of `url`, begun now unless it is already running.
    fn join(all: &mut HashMap<PathBuf, Arc<Live>>, url: &str, dest: &Path) -> Arc<Live> {
        if let Some(l) = all.get(dest) {
            return l.clone();
        }
        static N: AtomicU64 = AtomicU64::new(0);
        let part = dest.with_extension(format!("{}-{}.part", std::process::id(), N.fetch_add(1, Relaxed)));
        let live = Arc::new(Live { state: Default::default(), changed: Condvar::new(), part });
        all.insert(dest.into(), live.clone());
        let (l, url, dest) = (live.clone(), url.to_string(), dest.to_path_buf());
        std::thread::spawn(move || {
            let (end, mut all, mut st) = loop {
                let end = l.fetch(&url).and_then(|_| paths::settle(&l.part, &dest).context("Can't write the cache"));
                let (all, mut st) = (LIVE.lock(), l.state.lock());
                if end.as_ref().is_err_and(|e| e.to_string() == DROPPED) && st.readers > 0 {
                    // Someone came just as it was given up.
                    (st.open, st.written) = (None, 0);
                    continue;
                }
                break (end, all, st);
            };
            match end {
                Ok(()) => {}
                Err(e) => {
                    std::fs::remove_file(&l.part).ok();
                    st.failed = Some(e.to_string());
                }
            }
            st.done = true;
            all.remove(&dest);
            l.changed.notify_all();
        });
        live
    }

    /// Waits while nobody listens and enough is here. False once nobody will.
    fn wanted(&self) -> bool {
        let mut st = self.state.lock();
        while st.readers == 0 {
            match st.hold {
                Some((until, most)) if Instant::now() < until => {
                    if st.written < most {
                        return true;
                    }
                    self.changed.wait_until(&mut st, until);
                }
                _ => return false,
            }
        }
        true
    }

    fn fetch(&self, url: &str) -> Result<()> {
        let mut out = File::create(&self.part).context("Can't write the cache")?;
        let (mut written, mut len, mut tries) = (0u64, None, 0);
        let mut buf = vec![0; 64 << 10];
        loop {
            let ask = AGENT.get(url);
            let mut r = if written > 0 { ask.header("Range", format!("bytes={written}-")).call() } else { ask.call() }.map_err(clean)?;
            reject_error_document(&r)?;
            if written == 0 {
                len = r.body().content_length();
                self.state.lock().open = Some(len);
                self.changed.notify_all();
            } else if r.status() != 206 {
                bail!("the connection was lost");
            }
            let mut body = r.body_mut().as_reader();
            loop {
                if !self.wanted() {
                    bail!(DROPPED);
                }
                match body.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        out.write_all(&buf[..n]).context("Can't write the cache")?;
                        written += n as u64;
                        tries = 0;
                        self.state.lock().written = written;
                        self.changed.notify_all();
                    }
                }
            }
            match len {
                Some(l) if l == written => return Ok(()),
                // Without a length the end can't be told from a broken connection.
                None => return Ok(()),
                _ if tries >= 3 => bail!("the connection was lost"),
                _ => {
                    // Carry on where it broke off.
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(300 * tries));
                }
            }
        }
    }
}

/// Reads a file that is still being downloaded, waiting for bytes that have not arrived yet.
pub struct StreamReader {
    file: File,
    pos: u64,
    len: Option<u64>,
    /// None once the whole file is here.
    live: Option<Arc<Live>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for StreamReader {
    fn drop(&mut self) {
        if let Some(l) = &self.live {
            l.state.lock().readers -= 1;
            l.changed.notify_all();
        }
    }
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

/// Fetches a song that is likely to be wanted soon: `most` bytes of it, kept for `secs`.
pub fn warm(url: &str, ext: &str, most: u64, secs: u64) {
    let dest = cached_path(url, ext);
    let mut all = LIVE.lock();
    if all.contains_key(&dest) || !dest.exists() {
        let live = Live::join(&mut all, url, &dest);
        let mut st = live.state.lock();
        let until = Instant::now() + Duration::from_secs(secs);
        let old = st.hold.unwrap_or((until, 0));
        st.hold = Some((until.max(old.0), most.max(old.1)));
        live.changed.notify_all();
    }
}

pub fn stream(url: &str, ext: &str, cancel: Arc<AtomicBool>) -> Result<StreamReader> {
    let dest = cached_path(url, ext);
    let live = {
        let mut all = LIVE.lock();
        // While it is in the list, what lies there may not be complete.
        if !all.contains_key(&dest)
            && let Ok(file) = File::open(&dest)
        {
            let len = Some(file.metadata()?.len());
            return Ok(StreamReader { file, pos: 0, len, live: None, cancel });
        }
        let live = Live::join(&mut all, url, &dest);
        live.state.lock().readers += 1;
        live
    };
    let len = {
        let mut st = live.state.lock();
        loop {
            if let Some(len) = st.open {
                break Ok(len);
            }
            if let Some(e) = &st.failed {
                break Err(anyhow!(e.clone()));
            }
            if cancel.load(Relaxed) {
                break Err(anyhow!("cancelled"));
            }
            live.changed.wait_for(&mut st, Duration::from_millis(50));
        }
    };
    // It may have been completed, and so renamed, in the meantime.
    let file = len.and_then(|len| Ok((File::open(&live.part).or_else(|_| File::open(&dest))?, len)));
    match file {
        Ok((file, len)) => Ok(StreamReader { file, pos: 0, len, live: Some(live), cancel }),
        Err(e) => {
            live.state.lock().readers -= 1;
            live.changed.notify_all();
            Err(e)
        }
    }
}

impl Read for StreamReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.len.is_some_and(|l| self.pos >= l) {
            return Ok(0);
        }
        let mut n = buf.len();
        if let Some(live) = &self.live {
            let mut st = live.state.lock();
            loop {
                if self.cancel.load(Relaxed) {
                    return Err(io::Error::other("cancelled"));
                }
                if st.written > self.pos {
                    n = n.min((st.written - self.pos) as usize);
                    break;
                }
                if st.failed.is_some() {
                    return Err(io::Error::other("the connection was lost"));
                }
                if st.done {
                    return Ok(0);
                }
                live.changed.wait_for(&mut st, Duration::from_millis(200));
            }
        }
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
            SeekFrom::End(d) => self.len.ok_or_else(|| io::Error::other("unknown length"))? as i64 + d,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    /// Serves `body`, breaking off the first answer after `cut` bytes. Counts the requests.
    fn server(body: Vec<u8>, cut: usize) -> (String, Arc<AtomicU64>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (url, asked) = (format!("http://{}/song", l.local_addr().unwrap()), Arc::new(AtomicU64::new(0)));
        let count = asked.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let (mut s, mut from) = (s.unwrap(), 0);
                for line in BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()) {
                    if let Some(r) = line.to_lowercase().strip_prefix("range: bytes=") {
                        from = r.trim_end_matches('-').parse().unwrap();
                    }
                }
                let first = count.fetch_add(1, Relaxed) == 0;
                let rest = &body[from..];
                write!(s, "HTTP/1.1 {}\r\nContent-Type: audio/flac\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", if from > 0 { "206 Partial Content" } else { "200 OK" }, rest.len()).unwrap();
                s.write_all(if first { &rest[..cut.min(rest.len())] } else { rest }).ok();
            }
        });
        (url, asked)
    }

    #[test]
    fn a_song_fetched_ahead_is_joined_and_survives_a_broken_connection() {
        let body: Vec<u8> = (0..900_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let (url, asked) = server(body.clone(), 300_000);
        warm(&url, "flac", 1 << 30, 20);
        let read = || {
            let mut all = vec![];
            stream(&url, "flac", Default::default()).unwrap().read_to_end(&mut all).unwrap();
            all
        };
        assert!(read() == body, "every byte, in order");
        assert_eq!(asked.load(Relaxed), 2, "one download, continued once");
        // Now it comes from the cache.
        for _ in 0..100 {
            if cached_path(&url, "flac").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(read() == body, "again");
        assert_eq!(asked.load(Relaxed), 2, "from the cache");
        std::fs::remove_file(cached_path(&url, "flac")).ok();
    }

    #[test]
    fn what_nobody_listens_to_is_dropped() {
        let (url, _) = server(vec![1; 3_000_000], usize::MAX);
        warm(&url, "mp3", 200_000, 0);
        for _ in 0..200 {
            if !LIVE.lock().contains_key(&cached_path(&url, "mp3")) {
                return assert!(!cached_path(&url, "mp3").exists());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("still being fetched");
    }
}
