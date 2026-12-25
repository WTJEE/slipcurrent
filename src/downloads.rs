//! Background download queue, two at a time.

use crate::model::*;
use crate::{library, net, paths, sources};
use crossbeam_channel::{Receiver, Sender, unbounded};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Waiting,
    Running(f32),
    Done(PathBuf),
    Failed(String),
}

#[derive(Clone)]
pub struct Job {
    pub track: Track,
    pub state: JobState,
    cancel: Arc<AtomicBool>,
}

type Work = (Track, Option<ServerLogin>, PathBuf, Arc<AtomicBool>);

pub struct Downloads {
    pub jobs: Arc<Mutex<Vec<Job>>>,
    tx: Sender<Work>,
    /// Finished files, ready to be added to the library.
    pub finished: Receiver<Track>,
}

impl Downloads {
    pub fn new() -> Self {
        let (tx, rx) = unbounded::<Work>();
        let (done_tx, finished) = unbounded();
        let jobs: Arc<Mutex<Vec<Job>>> = Default::default();
        for _ in 0..2 {
            let (rx, jobs, done_tx) = (rx.clone(), jobs.clone(), done_tx.clone());
            std::thread::spawn(move || {
                for (track, server, root, cancel) in rx {
                    let set = |state: JobState| {
                        if let Some(j) = jobs.lock().iter_mut().find(|j| j.track.id == track.id) {
                            j.state = state;
                        }
                    };
                    if cancel.load(Relaxed) {
                        continue;
                    }
                    set(JobState::Running(0.0));
                    let r = fetch(&track, server.as_ref(), &root, &cancel, |p| set(JobState::Running(p)));
                    match r {
                        Ok(path) => {
                            let mut local = library::read_track(&path);
                            local.cover = local.cover.or_else(|| {
                                sources::fetch_cover(track.cover.as_deref()?, server.as_ref())
                            });
                            local.added = now();
                            set(JobState::Done(path));
                            let _ = done_tx.send(local);
                        }
                        Err(_) if cancel.load(Relaxed) => {}
                        Err(e) => set(JobState::Failed(e.to_string())),
                    }
                }
            });
        }
        Self { jobs, tx, finished }
    }

    pub fn add(&self, track: Track, server: Option<ServerLogin>, root: PathBuf) {
        if track.is_local() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut jobs = self.jobs.lock();
            if let Some(i) = jobs.iter().position(|j| j.track.id == track.id) {
                if !matches!(jobs[i].state, JobState::Failed(_)) {
                    return;
                }
                jobs.remove(i);
            }
            jobs.push(Job { track: track.clone(), state: JobState::Waiting, cancel: cancel.clone() });
        }
        let _ = self.tx.send((track, server, root, cancel));
    }

    pub fn cancel(&self, id: &str) {
        self.jobs.lock().retain(|j| {
            if j.track.id == id {
                j.cancel.store(true, Relaxed);
            }
            j.track.id != id
        });
    }

    pub fn clear_finished(&self) {
        self.jobs.lock().retain(|j| matches!(j.state, JobState::Waiting | JobState::Running(_)));
    }

    pub fn state(&self, id: &str) -> Option<JobState> {
        self.jobs.lock().iter().find(|j| j.track.id == id).map(|j| j.state.clone())
    }

    pub fn active(&self) -> usize {
        self.jobs.lock().iter().filter(|j| matches!(j.state, JobState::Waiting | JobState::Running(_))).count()
    }
}

fn fetch(t: &Track, server: Option<&ServerLogin>, root: &std::path::Path, cancel: &AtomicBool, progress: impl Fn(f32)) -> anyhow::Result<PathBuf> {
    let dir = root.join(paths::safe_name(&t.album_artist)).join(paths::safe_name(&t.album));
    std::fs::create_dir_all(&dir)?;
    let name = format!("{:02} {}", t.no, t.title);
    let dest = dir.join(format!("{}.{}", paths::safe_name(&name), paths::safe_name(&t.ext)));
    if dest.is_file() {
        return Ok(dest);
    }
    let md5 = match &t.source {
        Source::Archive { md5, .. } => md5.as_deref(),
        _ => None,
    };
    let mut shown = 0.0;
    net::download(&t.url(server)?, &dest, md5, cancel, |done, total| {
        let p = total.map_or(0.0, |t| done as f32 / t.max(1) as f32);
        if p - shown > 0.005 {
            shown = p;
            progress(p);
        }
    })?;
    // A file that cannot be tagged is still a good file.
    library::write_tags(&dest, t).ok();
    Ok(dest)
}
