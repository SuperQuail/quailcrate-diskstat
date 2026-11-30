use super::{Analysis, Cleaning, PAGE, Result, SESSION, Session, WIDGETS};
use crate::cleaner::CleanMode;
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
        let progress = Arc::new(recycle::CleanupProgress::default());
        self.cleaning = Some(Cleaning {
            cancel: cancel.clone(),
            progress: progress.clone(),
        });
        self.error.clear();
        self.last_notice = None;
        let ticket = self.generation;
        self.spawn(move || {
            let outcome = thread::scope(|scope| {
                let (done, wait) = mpsc::channel::<()>();
                let progress_ref = &progress;
                scope.spawn(move || {
                    let mut previous = None;
                    loop {
                        let progress = progress_ref.snapshot();
                        let current = (progress.phase, progress.processed, progress.total);
                        if previous != Some(current) {
                            crate::notify(PAGE);
                            previous = Some(current);
                        }
                        if wait.recv_timeout(Duration::from_millis(250))
                            != Err(mpsc::RecvTimeoutError::Timeout)
                        {
                            break;
                        }
                    }
                });
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_> {
                        let result = recycle::trash_batch_with_progress(
                            &analysis.tree,
                            &analysis.report,
                            &items,
                            &cancel,
                            permanent,
                            &progress,
                        )?;
                        let (overview, freed) = if result.removed.is_empty() {
                            (None, 0)
                        } else {
                            progress.start_updating();
                            let freed = analysis
                                .tree
                                .remove_many(&result.removed)
                                .map_err(|e| e.to_string())?;
                            analysis.report = crate::cleaner::analyze(&analysis.tree);
                            (Some(analysis.overview()), freed)
                        };
                        Ok((
                            overview,
                            cleanup_notice(&analysis, &items, result, freed, permanent),
                        ))
                    }));
                drop(done);
                result
            });
            let mut s = SESSION.lock();
            if s.stopped || s.generation != ticket {
                return;
            }
            s.cleaning = None;
            match outcome {
                Ok(Ok((overview, mut notice))) => {
                    s.analysis = Some(analysis);
                    if let Some(overview) = overview {
                        s.overview = Some(overview);
                        let zoom = s.view.zoom;
                        s.view.navigate(zoom);
                        s.set_explorer();
                    }
                    s.notice_id += 1;
                    notice["id"] = s.notice_id.into();
                    s.last_notice = Some(notice);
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

fn cleanup_notice(
    analysis: &Analysis,
    items: &[recycle::TrashRequest],
    result: recycle::BatchResult,
    freed: u64,
    permanent: bool,
) -> serde_json::Value {
    let mut remaining = Vec::new();
    if result.skipped_count > 0 || result.failed_count > 0 || result.not_attempted_count > 0 {
        for item in items {
            let Some(id) = item.node_id.or_else(|| analysis.tree.find_path(&item.path)) else {
                continue;
            };
            let Some(node) = analysis.tree.get(id) else {
                continue;
            };
            let (mode, bytes) = match analysis.report.policy(id) {
                Some(policy) => (policy.mode, policy.bytes),
                None if node.is_dir() => (CleanMode::RemoveDir, node.alloc_size),
                None => (CleanMode::RemoveFile, node.alloc_size),
            };
            if mode == item.mode && !analysis.report.is_protected(id) {
                remaining.push(json!({"nodeId": id, "bytes": bytes}));
            }
        }
    }
    let issue = result.first_issue.map(|issue| {
        json!({
            "reason": issue.reason, "path": issue.path.map(|path| path.to_string_lossy().into_owned()),
            "hresult": issue.code
        })
    });
    json!({
        "freedBytes": freed, "deletedCount": result.removed.len(),
        "skippedCount": result.skipped_count, "failedCount": result.failed_count,
        "notAttemptedCount": result.not_attempted_count, "cancelled": result.cancelled,
        "permanent": permanent, "firstIssue": issue, "remainingTargets": remaining
    })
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
        if let Some(cleaning) = &s.cleaning {
            cleaning.cancel.cancel();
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
