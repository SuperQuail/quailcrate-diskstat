use super::{Analysis, PAGE, Result, SESSION, Session, WIDGETS};
use crate::ops::{recycle, shell};
use crate::scanner::{self, ScanProgress};
use serde_json::json;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

impl Session {
    fn spawn(&mut self, work: impl FnOnce() + Send + 'static) {
        for index in (0..self.jobs.len()).rev() {
            if self.jobs[index].is_finished() {
                let _ = self.jobs.swap_remove(index).join();
            }
        }
        self.jobs.push(thread::spawn(work));
    }

    pub(super) fn refresh(&mut self) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        self.spawn(|| {
            let result = shell::drives();
            let mut session = SESSION.lock();
            session.refreshing = false;
            if session.stopped {
                return;
            }
            match result {
                Ok(drives) => session.drives = drives,
                Err(err) => session.error = err,
            }
            let scanning = session.progress.is_some();
            drop(session);
            crate::notify(WIDGETS);
            if !scanning {
                crate::notify(PAGE);
            }
        });
    }

    pub(super) fn pick(&mut self) -> Result<()> {
        if self.picking || self.cleaning.is_some() {
            return Err("A shell operation is still running".into());
        }
        self.picking = true;
        let ticket = self.generation;
        self.spawn(move || {
            let result = shell::pick_folder();
            let mut s = SESSION.lock();
            s.picking = false;
            if s.stopped {
                return;
            }
            if s.generation == ticket {
                let started = result.and_then(|path| path.map_or(Ok(()), |p| s.start(p)));
                if let Err(err) = started {
                    s.error = err;
                }
            } else if s.progress.is_some() {
                return;
            }
            drop(s);
            crate::notify(PAGE);
        });
        Ok(())
    }

    pub(super) fn start(&mut self, path: PathBuf) -> Result<()> {
        scanner::validate_root(&path).map_err(|e| e.to_string())?;
        if self.cleaning.is_some() {
            return Err("Cleanup in progress".into());
        }
        if let Some(current) = &self.progress {
            current.cancel();
        }
        self.generation += 1;
        let ticket = self.generation;
        let previous = self.analysis.take();
        self.overview = None;
        self.last_notice = None;
        self.view.navigate(0);
        self.target = path.clone();
        self.error.clear();
        self.started = Some(Instant::now());
        let progress = Arc::new(ScanProgress::default());
        self.progress = Some(progress.clone());
        self.spawn(move || {
            drop(previous);
            run_scan(path, ticket, progress);
        });
        Ok(())
    }

    pub(super) fn reveal(&mut self, path: PathBuf) -> Result<()> {
        if self.revealing {
            return Err("Explorer is opening".into());
        }
        self.revealing = true;
        let ticket = self.generation;
        self.spawn(move || {
            let opened = shell::reveal(&path);
            let mut s = SESSION.lock();
            s.revealing = false;
            if s.stopped || s.generation != ticket {
                return;
            }
            if let Err(reason) = opened {
                s.error = reason;
            }
            drop(s);
            crate::notify(PAGE);
        });
        Ok(())
    }

    pub(super) fn trash(
        &mut self,
        items: Vec<recycle::TrashRequest>,
        permanent: bool,
    ) -> Result<()> {
        recycle::validate_shape(&items)?;
        if self.cleaning.is_some() || self.picking {
            return Err("Another operation is in progress".into());
        }
        let mut analysis = self.analysis.take().ok_or("No completed scan")?;
        let cancel = scanner::CancelToken::new();
        self.cleaning = Some(cancel.clone());
        self.error.clear();
        self.last_notice = None;
        let ticket = self.generation;
        self.spawn(move || {
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_> {
                    let result = recycle::trash_batch(
                        &analysis.tree,
                        &analysis.report,
                        &items,
                        &cancel,
                        permanent,
                    )?;
                    if cancel.cancelled() {
                        return Err("Cleanup cancelled".into());
                    }
                    let freed = analysis
                        .tree
                        .remove_many(&result.removed)
                        .map_err(|e| e.to_string())?;
                    analysis.report = crate::cleaner::analyze(&analysis.tree);
                    Ok((
                        analysis.overview(),
                        freed,
                        result.removed.len(),
                        result.skipped_count,
                    ))
                }));
            let mut s = SESSION.lock();
            if s.stopped || s.generation != ticket {
                return;
            }
            s.cleaning = None;
            match outcome {
                Ok(Ok((overview, freed, deleted, skipped))) => {
                    s.analysis = Some(analysis);
                    s.overview = Some(overview);
                    let zoom = s.view.zoom;
                    s.view.navigate(zoom);
                    s.set_explorer();
                    s.notice_id += 1;
                    s.last_notice = Some(json!({
                        "id": s.notice_id, "freedBytes": freed,
                        "deletedCount": deleted, "skippedCount": skipped, "permanent": permanent
                    }));
                    s.refresh();
                }
                Ok(Err(err)) => {
                    s.analysis = Some(analysis);
                    s.error = err;
                }
                Err(_) => {
                    // Some paths may already be gone. Rebuild membership from disk.
                    let path = s.target.clone();
                    let _ = s.start(path);
                    s.error = "Cleanup was interrupted. Checking the directory again.".into();
                }
            }
            drop(s);
            crate::notify(PAGE);
        });
        Ok(())
    }
}

fn run_scan(path: PathBuf, ticket: u64, progress: Arc<ScanProgress>) {
    let result = thread::scope(|scope| {
        let (done, wait) = mpsc::channel::<()>();
        let token = &progress;
        scope.spawn(move || {
            while wait.recv_timeout(Duration::from_millis(250))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                if token.cancelled() {
                    break;
                }
                crate::notify(PAGE);
            }
        });
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            scanner::scan(&path, true, &progress).map(|tree| {
                let analysis = Analysis::new(tree);
                let overview = analysis.overview();
                (analysis, overview)
            })
        }))
        .unwrap_or_else(|_| Err(std::io::Error::other("Scan failed unexpectedly")));
        drop(done);
        result
    });
    let mut s = SESSION.lock();
    if s.stopped || s.generation != ticket {
        return;
    }
    if !progress.cancelled() {
        match result {
            Ok((analysis, overview)) => {
                s.analysis = Some(analysis);
                s.overview = Some(overview);
                s.set_explorer();
            }
            Err(err) => s.error = err.to_string(),
        }
    }
    s.elapsed = s.started.take().unwrap().elapsed();
    s.progress = None;
    drop(s);
    crate::notify(PAGE);
}

pub(super) fn stop() {
    let jobs = {
        let mut s = SESSION.lock();
        s.stopped = true;
        s.generation += 1;
        if let Some(p) = &s.progress {
            p.cancel();
        }
        if let Some(cancel) = &s.cleaning {
            cancel.cancel();
        }
        std::mem::take(&mut s.jobs)
    };
    while jobs.iter().any(|job| !job.is_finished()) {
        for job in jobs.iter().filter(|job| !job.is_finished()) {
            shell::close_windows(job.as_raw_handle());
            unsafe {
                windows_sys::Win32::System::IO::CancelSynchronousIo(job.as_raw_handle());
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    for job in jobs {
        let _ = job.join();
    }
    *SESSION.lock() = Session {
        stopped: true,
        ..Session::default()
    };
}
