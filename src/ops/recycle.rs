#[cfg(test)]
mod tests;
mod verify;

use super::shell::{in_sta, wide_path};
use crate::cleaner::{CleanMode, CleanReport, path_key, protect::is_protected_path};
use crate::scanner::CancelToken;
use crate::vfs::{NONE, Snapshot};
use parking_lot::Mutex;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use verify::{
    AncestorCache, Identity, PermanentOutcome, UNSAFE_ATTRS, gone, unlink_permanent,
    valid_shell_path,
};
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    COPYENGINE_E_CANCELLED, COPYENGINE_E_RECYCLE_FORCE_NUKE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_NOERRORUI, FOF_SILENT, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation,
    IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, ILCreateFromPathW,
    ILFree, IShellItem, IShellItemArray, SHCreateShellItemArrayFromIDLists, SIGDN_FILESYSPATH,
    TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, Interface, PCWSTR, Ref, Result as ComResult, implement};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrashRequest {
    pub path: PathBuf,
    pub node_id: Option<u32>,
    pub mode: CleanMode,
    #[serde(alias = "expectAlloc")]
    pub expect_bytes: u64,
}

#[derive(Default)]
pub(crate) struct BatchResult {
    pub removed: Vec<u32>,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub not_attempted_count: usize,
    pub cancelled: bool,
    pub first_issue: Option<CleanupIssue>,
}

pub(crate) struct CleanupIssue {
    pub reason: &'static str,
    pub path: Option<PathBuf>,
    pub code: Option<i32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct CleanupProgressSnapshot {
    pub phase: &'static str,
    pub processed: usize,
    pub total: Option<usize>,
}

pub(crate) struct CleanupProgress(Mutex<CleanupProgressSnapshot>);

impl Default for CleanupProgress {
    fn default() -> Self {
        Self(Mutex::new(CleanupProgressSnapshot {
            phase: "checking",
            processed: 0,
            total: None,
        }))
    }
}

impl CleanupProgress {
    pub(crate) fn snapshot(&self) -> CleanupProgressSnapshot {
        *self.0.lock()
    }

    fn start_deleting(&self, total: usize) {
        *self.0.lock() = CleanupProgressSnapshot {
            phase: "deleting",
            processed: 0,
            total: Some(total),
        };
    }

    pub(crate) fn start_updating(&self) {
        *self.0.lock() = CleanupProgressSnapshot {
            phase: "updating",
            processed: 0,
            total: None,
        };
    }

    fn advance(&self, count: usize) {
        if count > 0 {
            self.0.lock().processed += count;
        }
    }
}

impl BatchResult {
    fn issue(&mut self, reason: &'static str, path: Option<&Path>, code: Option<HRESULT>) {
        if self.first_issue.is_none() {
            self.first_issue = Some(CleanupIssue {
                reason,
                path: path.map(Path::to_owned),
                code: code.map(|code| code.0),
            });
        }
    }
}

pub(crate) fn validate_shape(items: &[TrashRequest]) -> Result<(), String> {
    if items.is_empty() {
        return Err("Select an item to clean".into());
    }
    for item in items {
        if !valid_shell_path(&item.path) || is_protected_path(&item.path) {
            return Err("This path is protected or cannot be deleted safely".into());
        }
    }
    Ok(())
}

struct Selection {
    id: u32,
    mode: CleanMode,
    cooldown: u64,
}

fn selections(
    tree: &Snapshot,
    report: &CleanReport,
    items: &[TrashRequest],
    cancel: &CancelToken,
) -> Result<Vec<Selection>, String> {
    validate_shape(items)?;
    let mut selected = Vec::with_capacity(items.len());
    let mut unique = FxHashSet::default();
    for item in items {
        if cancel.cancelled() {
            return Err("Cleanup cancelled".into());
        }
        let id = item
            .node_id
            .or_else(|| tree.find_path(&item.path))
            .ok_or("Item is outside this scan")?;
        let node = tree.get(id).ok_or("Unknown or stale scan item")?;
        if (id == 0 && item.mode != CleanMode::EmptyChildren)
            || tree.path(id).as_deref().map(Path::as_os_str) != Some(item.path.as_os_str())
        {
            return Err("The target does not match the selected scan item".into());
        }
        let policy = report.policy(id);
        let mode = policy.as_ref().map_or_else(
            || {
                if node.is_dir() {
                    CleanMode::RemoveDir
                } else {
                    CleanMode::RemoveFile
                }
            },
            |p| p.mode,
        );
        if report.is_protected(id)
            || item.mode != mode
            || item.expect_bytes != policy.as_ref().map_or(node.alloc_size, |p| p.bytes)
        {
            return Err("The target is protected, or its size or cleanup mode changed".into());
        }
        let mut cooldown = 0;
        let mut ancestor = id;
        while ancestor != NONE {
            if let Some(policy) = report.policy(ancestor) {
                cooldown = cooldown.max(policy.cooldown_secs);
            }
            ancestor = tree.get(ancestor).unwrap().parent;
        }
        if !unique.insert(id) {
            return Err("Duplicate cleanup item".into());
        }
        selected.push(Selection { id, mode, cooldown });
    }
    for item in &selected {
        let mut parent = tree.get(item.id).unwrap().parent;
        while parent != NONE {
            if unique.contains(&parent) {
                return Err("Overlapping cleanup items".into());
            }
            parent = tree.get(parent).unwrap().parent;
        }
    }
    Ok(selected)
}

struct Candidate {
    id: u32,
    path: PathBuf,
    identity: Identity,
}

struct Batch<'a> {
    tree: &'a Snapshot,
    report: &'a CleanReport,
    cancel: &'a CancelToken,
    progress: &'a Arc<CleanupProgress>,
    now: i64,
    ancestors: AncestorCache,
    queued: Vec<Candidate>,
    result: BatchResult,
}

impl Batch<'_> {
    fn skip_checked(&mut self, count: usize) {
        self.result.skipped_count += count;
        self.progress.advance(count);
    }

    fn consider_target(&mut self, id: u32, path: PathBuf, cooldown: u64, parent_verified: bool) {
        let old_enough =
            cooldown == 0 || self.now.saturating_sub(self.tree.latest_mtime(id)) >= cooldown as i64;
        if !old_enough {
            self.result.issue("cooldown", Some(&path), None);
            self.skip_checked(1);
            return;
        }
        let path_ok = !self.report.is_protected(id)
            && !is_protected_path(&path)
            && valid_shell_path(&path)
            && (parent_verified || self.ancestors.safe_target(&path));
        if path_ok && let Some(identity) = Identity::from_tree(self.tree, id) {
            self.queued.push(Candidate { id, path, identity });
            self.progress.advance(1);
        } else if self.cancel.cancelled() {
            self.result.not_attempted_count += 1;
        } else {
            self.result.issue("preflightFailed", Some(&path), None);
            self.skip_checked(1);
        }
    }

    fn expand(&mut self, selection: &Selection) {
        let path = self.tree.path(selection.id).unwrap();
        if selection.mode != CleanMode::EmptyChildren {
            self.consider_target(selection.id, path, selection.cooldown, false);
            return;
        }
        // Validate the shared parent directory once instead of canonicalizing every child.
        if !self.ancestors.safe_parent(&path)
            || (selection.id != 0
                && !Identity::from_tree(self.tree, selection.id)
                    .is_some_and(|i| i.matches(&path, false)))
        {
            self.result.issue("preflightFailed", Some(&path), None);
            self.skip_checked(1);
            return;
        }
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) => {
                self.note_enumeration_failure(&path, error);
                return;
            }
        };
        let mut expected: FxHashMap<_, _> = self
            .tree
            .children(selection.id)
            .map(|c| (self.tree.os_name(c), c))
            .collect();
        for entry in entries {
            if self.cancel.cancelled() {
                break;
            }
            match entry {
                Ok(entry) => {
                    if let Some(child) = expected.remove(entry.file_name().as_os_str()) {
                        // On Windows, DirEntry::metadata uses the cached WIN32_FIND_DATAW (zero extra syscalls).
                        let attrs_ok = entry
                            .metadata()
                            .is_ok_and(|m| m.file_attributes() & UNSAFE_ATTRS == 0);
                        if attrs_ok {
                            self.consider_target(child, entry.path(), selection.cooldown, true);
                        } else {
                            self.result
                                .issue("preflightFailed", Some(&entry.path()), None);
                            self.skip_checked(1);
                        }
                    } else {
                        if self.result.first_issue.is_none() {
                            self.result.issue("newEntry", Some(&entry.path()), None);
                        }
                        self.skip_checked(1);
                    }
                }
                Err(error) => self.note_enumeration_failure(&path, error),
            }
        }
        if self.cancel.cancelled() {
            self.result.not_attempted_count += expected.len();
        } else {
            if let Some(name) = expected.keys().next()
                && self.result.first_issue.is_none()
            {
                self.result.issue("missing", Some(&path.join(name)), None);
            }
            self.skip_checked(expected.len());
        }
    }

    fn note_enumeration_failure(&mut self, path: &Path, error: std::io::Error) {
        let code = error
            .raw_os_error()
            .map(|code| HRESULT::from_win32(code as u32));
        self.result.issue("preflightFailed", Some(path), code);
        self.skip_checked(1);
    }
}

#[cfg(test)]
pub(crate) fn trash_batch(
    tree: &Snapshot,
    report: &CleanReport,
    items: &[TrashRequest],
    cancel: &CancelToken,
    permanent: bool,
) -> Result<BatchResult, String> {
    trash_batch_with_progress(tree, report, items, cancel, permanent, &Arc::default())
}

pub(crate) fn trash_batch_with_progress(
    tree: &Snapshot,
    report: &CleanReport,
    items: &[TrashRequest],
    cancel: &CancelToken,
    permanent: bool,
    progress: &Arc<CleanupProgress>,
) -> Result<BatchResult, String> {
    let mut batch = Batch {
        tree,
        report,
        cancel,
        progress,
        now: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64,
        ancestors: AncestorCache::default(),
        queued: Vec::new(),
        result: BatchResult::default(),
    };
    let selected = selections(tree, report, items, cancel)?;
    for (index, item) in selected.iter().enumerate() {
        if cancel.cancelled() {
            batch.result.not_attempted_count += selected[index..]
                .iter()
                .map(|item| match item.mode {
                    CleanMode::EmptyChildren => tree.child_count(item.id),
                    _ => 1,
                })
                .sum::<usize>();
            break;
        }
        batch.expand(item);
    }
    let mut ready = std::mem::take(&mut batch.queued);
    if cancel.cancelled() {
        batch.result.cancelled = true;
        batch.result.not_attempted_count += ready.len();
        return Ok(batch.result);
    }
    batch.result.skipped_count += batch.filter_guarded(&mut ready);
    let preflight_issue = batch.result.first_issue.take();
    batch.execute(ready, permanent);
    if batch.result.first_issue.is_none() {
        batch.result.first_issue = preflight_issue;
    }
    Ok(batch.result)
}

// =========================================================================
// Fast Multi-Threaded Win32 Permanent Delete (bypasses Shell COM completely)
// =========================================================================

const FILE_NOT_ATTEMPTED: u8 = 0;
const FILE_DELETED: u8 = 1;
const FILE_MISSING: u8 = 2;
const FILE_CHANGED: u8 = 3;
const FILE_FAILED: u8 = 4;

struct FileJob {
    id: u32,
    cand_idx: usize,
    parent_dir_idx: Option<usize>,
    path: PathBuf,
    identity: Identity,
}

struct DirJob {
    id: u32,
    cand_idx: usize,
    parent_dir_idx: Option<usize>,
    depth: usize,
    path: PathBuf,
    identity: Identity,
}

impl Batch<'_> {
    fn filter_guarded(&mut self, candidates: &mut Vec<Candidate>) -> usize {
        if candidates.is_empty() {
            return 0;
        }
        let tree = self.tree;
        let blocked = self
            .report
            .blocked_guard_roots(tree, candidates.iter().map(|candidate| candidate.id));
        if blocked.is_empty() {
            return 0;
        }
        let mut ancestors = FxHashSet::default();
        for &id in &blocked {
            let mut parent = tree.get(id).unwrap().parent;
            while parent != NONE && ancestors.insert(parent) {
                parent = tree.get(parent).unwrap().parent;
            }
        }
        let before = candidates.len();
        candidates.retain(|candidate| {
            let guarded = ancestors.contains(&candidate.id)
                || std::iter::successors(Some(candidate.id), |&id| {
                    let parent = tree.get(id).unwrap().parent;
                    (parent != NONE).then_some(parent)
                })
                .any(|id| blocked.contains(&id));
            if guarded {
                self.result.issue("guarded", Some(&candidate.path), None);
            }
            !guarded
        });
        before - candidates.len()
    }

    fn execute(&mut self, candidates: Vec<Candidate>, permanent: bool) {
        if candidates.is_empty() {
            return;
        }
        if permanent {
            self.execute_permanent(candidates);
        } else {
            self.execute_recycle(candidates);
        }
    }

    fn execute_permanent(&mut self, candidates: Vec<Candidate>) {
        let mut files: Vec<FileJob> = Vec::new();
        let mut dirs: Vec<DirJob> = Vec::new();
        let mut dir_blocked: Vec<bool> = Vec::new();
        let mut cand_file_idx: Vec<Option<usize>> = vec![None; candidates.len()];
        let mut cand_root_dir: Vec<Option<usize>> = vec![None; candidates.len()];
        let mut cand_failed: Vec<bool> = vec![false; candidates.len()];
        let mut cand_skipped: Vec<bool> = vec![false; candidates.len()];

        // Pure in-memory Arena traversal: only deletes exact scanned nodes, so any newly
        // created file after scan is never touched and keeps its parent directory alive.
        for (c_idx, cand) in candidates.iter().enumerate() {
            if !cand.identity.dir {
                let f_idx = files.len();
                cand_file_idx[c_idx] = Some(f_idx);
                files.push(FileJob {
                    id: cand.id,
                    cand_idx: c_idx,
                    parent_dir_idx: None,
                    path: cand.path.clone(),
                    identity: cand.identity,
                });
                continue;
            }
            let root_d_idx = dirs.len();
            cand_root_dir[c_idx] = Some(root_d_idx);
            dirs.push(DirJob {
                id: cand.id,
                cand_idx: c_idx,
                parent_dir_idx: None,
                depth: 0,
                path: cand.path.clone(),
                identity: cand.identity,
            });
            dir_blocked.push(false);

            let mut stack = vec![root_d_idx];
            while let Some(d_idx) = stack.pop() {
                let dir_id = dirs[d_idx].id;
                let depth = dirs[d_idx].depth;
                let parent_path = dirs[d_idx].path.clone();
                for child in self.tree.children(dir_id) {
                    let Some(node) = self.tree.get(child) else {
                        continue;
                    };
                    if node.is_pseudo() {
                        continue;
                    }
                    let child_path = parent_path.join(self.tree.os_name(child));
                    let safe = !self.report.is_protected(child)
                        && !is_protected_path(&child_path)
                        && valid_shell_path(&child_path);
                    let Some(identity) = safe
                        .then(|| Identity::from_tree(self.tree, child))
                        .flatten()
                    else {
                        dir_blocked[d_idx] = true;
                        cand_skipped[c_idx] = true;
                        self.result
                            .issue("preflightFailed", Some(&child_path), None);
                        continue;
                    };
                    if identity.dir {
                        let sub_idx = dirs.len();
                        dirs.push(DirJob {
                            id: child,
                            cand_idx: c_idx,
                            parent_dir_idx: Some(d_idx),
                            depth: depth + 1,
                            path: child_path,
                            identity,
                        });
                        dir_blocked.push(false);
                        stack.push(sub_idx);
                    } else {
                        files.push(FileJob {
                            id: child,
                            cand_idx: c_idx,
                            parent_dir_idx: Some(d_idx),
                            path: child_path,
                            identity,
                        });
                    }
                }
            }
        }

        let total_units = files.len() + dirs.len();
        self.progress.start_deleting(total_units);

        // Stage 1: Parallel native Win32 handle-based file unlinking.
        let file_states: Vec<AtomicU8> = (0..files.len())
            .map(|_| AtomicU8::new(FILE_NOT_ATTEMPTED))
            .collect();
        let first_err: Mutex<Option<(&'static str, PathBuf, Option<HRESULT>)>> = Mutex::new(None);
        let record_err = |reason: &'static str, path: &Path, hr: Option<HRESULT>| {
            let mut slot = first_err.lock();
            if slot.is_none() {
                *slot = Some((reason, path.to_owned(), hr));
            }
        };

        if !files.is_empty() {
            const CHUNK: usize = 32;
            let workers = if files.len() <= CHUNK {
                1
            } else {
                thread::available_parallelism()
                    .map_or(4, |n| n.get())
                    .clamp(2, 8)
                    .min(files.len().div_ceil(CHUNK))
            };
            let cursor = AtomicUsize::new(0);
            let run_worker = || {
                loop {
                    if self.cancel.cancelled() {
                        break;
                    }
                    let start = cursor.fetch_add(CHUNK, Ordering::Relaxed);
                    if start >= files.len() {
                        break;
                    }
                    let end = (start + CHUNK).min(files.len());
                    let mut done = 0usize;
                    for idx in start..end {
                        if self.cancel.cancelled() {
                            break;
                        }
                        let job = &files[idx];
                        let state = match unlink_permanent(&job.path, job.identity, true) {
                            PermanentOutcome::Deleted => FILE_DELETED,
                            PermanentOutcome::Missing => {
                                record_err("missing", &job.path, None);
                                FILE_MISSING
                            }
                            PermanentOutcome::Changed => {
                                record_err("changed", &job.path, Some(E_ABORT));
                                FILE_CHANGED
                            }
                            PermanentOutcome::DirNotEmpty => {
                                record_err("deleteFailed", &job.path, None);
                                FILE_FAILED
                            }
                            PermanentOutcome::Failed(hr) => {
                                record_err("deleteFailed", &job.path, Some(hr));
                                FILE_FAILED
                            }
                        };
                        file_states[idx].store(state, Ordering::Relaxed);
                        done += 1;
                    }
                    self.progress.advance(done);
                }
            };

            if workers == 1 {
                run_worker();
            } else {
                thread::scope(|scope| {
                    for _ in 0..workers {
                        scope.spawn(run_worker);
                    }
                });
            }
        }

        // Propagate any non-deleted file to block removal of its enclosing directory.
        for (idx, job) in files.iter().enumerate() {
            let st = file_states[idx].load(Ordering::Relaxed);
            if st != FILE_DELETED && st != FILE_MISSING {
                if let Some(d_idx) = job.parent_dir_idx {
                    dir_blocked[d_idx] = true;
                }
                match st {
                    FILE_FAILED => cand_failed[job.cand_idx] = true,
                    FILE_CHANGED => cand_skipped[job.cand_idx] = true,
                    _ => {}
                }
            }
        }

        // Stage 2: Bottom-up directory removal (deepest levels first, parallel on wide levels).
        let mut dir_deleted = vec![false; dirs.len()];
        if !dirs.is_empty() {
            let max_depth = dirs.iter().map(|d| d.depth).max().unwrap_or(0);
            let mut by_depth: Vec<Vec<usize>> = vec![Vec::new(); max_depth + 1];
            for (idx, dir) in dirs.iter().enumerate() {
                by_depth[dir.depth].push(idx);
            }

            for level in by_depth.into_iter().rev() {
                let mut ready_dirs = Vec::new();
                let mut skipped_blocked = 0usize;
                for d_idx in level {
                    if dir_blocked[d_idx] {
                        if let Some(p) = dirs[d_idx].parent_dir_idx {
                            dir_blocked[p] = true;
                        }
                        skipped_blocked += 1;
                    } else if !self.cancel.cancelled() {
                        ready_dirs.push(d_idx);
                    }
                }
                self.progress.advance(skipped_blocked);
                if ready_dirs.is_empty() {
                    continue;
                }

                let outcomes: Vec<AtomicU8> = (0..ready_dirs.len())
                    .map(|_| AtomicU8::new(FILE_NOT_ATTEMPTED))
                    .collect();
                let workers = if ready_dirs.len() < 64 {
                    1
                } else {
                    thread::available_parallelism()
                        .map_or(4, |n| n.get())
                        .clamp(2, 8)
                        .min(ready_dirs.len().div_ceil(16))
                };
                let cursor = AtomicUsize::new(0);
                let run_dir_worker = || {
                    loop {
                        if self.cancel.cancelled() {
                            break;
                        }
                        let start = cursor.fetch_add(16, Ordering::Relaxed);
                        if start >= ready_dirs.len() {
                            break;
                        }
                        let end = (start + 16).min(ready_dirs.len());
                        let mut done = 0usize;
                        for pos in start..end {
                            if self.cancel.cancelled() {
                                break;
                            }
                            let d_idx = ready_dirs[pos];
                            let dir = &dirs[d_idx];
                            let st = match unlink_permanent(&dir.path, dir.identity, false) {
                                PermanentOutcome::Deleted | PermanentOutcome::Missing => {
                                    FILE_DELETED
                                }
                                PermanentOutcome::DirNotEmpty => {
                                    record_err("newEntry", &dir.path, None);
                                    FILE_CHANGED
                                }
                                PermanentOutcome::Changed => {
                                    record_err("changed", &dir.path, Some(E_ABORT));
                                    FILE_CHANGED
                                }
                                PermanentOutcome::Failed(hr) => {
                                    record_err("deleteFailed", &dir.path, Some(hr));
                                    FILE_FAILED
                                }
                            };
                            outcomes[pos].store(st, Ordering::Relaxed);
                            done += 1;
                        }
                        self.progress.advance(done);
                    }
                };
                if workers == 1 {
                    run_dir_worker();
                } else {
                    thread::scope(|scope| {
                        for _ in 0..workers {
                            scope.spawn(run_dir_worker);
                        }
                    });
                }

                for (pos, d_idx) in ready_dirs.into_iter().enumerate() {
                    let st = outcomes[pos].load(Ordering::Relaxed);
                    if st == FILE_DELETED {
                        dir_deleted[d_idx] = true;
                    } else {
                        dir_blocked[d_idx] = true;
                        if let Some(p) = dirs[d_idx].parent_dir_idx {
                            dir_blocked[p] = true;
                        }
                        match st {
                            FILE_FAILED => cand_failed[dirs[d_idx].cand_idx] = true,
                            FILE_CHANGED => cand_skipped[dirs[d_idx].cand_idx] = true,
                            _ => {}
                        }
                    }
                }
            }
        }

        if let Some((reason, path, hr)) = first_err.into_inner() {
            self.result.issue(reason, Some(&path), hr);
        }

        // Stage 3: Compact result reconciliation (top-most removed node IDs + exact counts).
        for (c_idx, cand) in candidates.iter().enumerate() {
            if let Some(f_idx) = cand_file_idx[c_idx] {
                match file_states[f_idx].load(Ordering::Relaxed) {
                    FILE_DELETED => self.result.removed.push(cand.id),
                    FILE_MISSING | FILE_CHANGED => self.result.skipped_count += 1,
                    FILE_FAILED => self.result.failed_count += 1,
                    _ => self.result.not_attempted_count += 1,
                }
            } else if let Some(root_d) = cand_root_dir[c_idx] {
                if dir_deleted[root_d] {
                    self.result.removed.push(cand.id);
                } else if cand_failed[c_idx] {
                    self.result.failed_count += 1;
                } else if cand_skipped[c_idx] {
                    self.result.skipped_count += 1;
                } else if self.cancel.cancelled() {
                    self.result.not_attempted_count += 1;
                } else {
                    self.result.failed_count += 1;
                }
            }
        }

        // For any surviving candidate directory, report highest deleted subdirectories and files
        // so the in-memory VFS accurately reflects partial permanent deletions.
        for (d_idx, dir) in dirs.iter().enumerate() {
            if dir.parent_dir_idx.is_some()
                && dir_deleted[d_idx]
                && !dir.parent_dir_idx.is_some_and(|p| dir_deleted[p])
            {
                self.result.removed.push(dir.id);
            }
        }
        for (f_idx, file) in files.iter().enumerate() {
            if let Some(p_dir) = file.parent_dir_idx
                && !dir_deleted[p_dir]
                && file_states[f_idx].load(Ordering::Relaxed) == FILE_DELETED
            {
                self.result.removed.push(file.id);
            }
        }

        self.result.cancelled |= self.cancel.cancelled();
    }

    // =========================================================================
    // Fast Chunked Recycle Bin Engine (Shared COM Sink + IShellItemArray)
    // =========================================================================

    fn execute_recycle(&mut self, candidates: Vec<Candidate>) {
        let total = candidates.len();
        self.progress.start_deleting(total);
        if in_sta(|| {
            self.execute_recycle_in_sta(candidates);
            Ok(())
        })
        .is_err()
        {
            self.result.not_attempted_count += total;
            self.result.issue("shellUnavailable", None, None);
        }
    }

    fn execute_recycle_in_sta(&mut self, candidates: Vec<Candidate>) {
        const CHUNK_SIZE: usize = 256;
        let mut remaining = VecDeque::from(candidates);
        let mut chunk_size = CHUNK_SIZE;
        while !remaining.is_empty() {
            if self.cancel.cancelled() {
                self.result.cancelled = true;
                self.result.not_attempted_count += remaining.len();
                break;
            }
            let chunk: Vec<_> = remaining.drain(..remaining.len().min(chunk_size)).collect();
            match self.perform_recycle_chunk(chunk) {
                BatchCompletion::Done => chunk_size = CHUNK_SIZE,
                BatchCompletion::Retry(pending) => {
                    chunk_size = (chunk_size / 2).max(1);
                    for cand in pending.into_iter().rev() {
                        remaining.push_front(cand);
                    }
                }
                BatchCompletion::Stop => {
                    self.result.not_attempted_count += remaining.len();
                    break;
                }
            }
        }
    }

    fn perform_recycle_chunk(&mut self, candidates: Vec<Candidate>) -> BatchCompletion {
        if self.cancel.cancelled() {
            self.result.cancelled = true;
            self.result.not_attempted_count += candidates.len();
            return BatchCompletion::Stop;
        }
        if candidates.is_empty() {
            return BatchCompletion::Done;
        }
        let operation = match recycle_operation() {
            Ok(op) => op,
            Err(error) => {
                self.result.not_attempted_count += candidates.len();
                self.result
                    .issue("shellUnavailable", None, Some(error.code()));
                return BatchCompletion::Stop;
            }
        };

        struct PidlGuard(Vec<*mut ITEMIDLIST>);
        impl Drop for PidlGuard {
            fn drop(&mut self) {
                for pidl in self.0.drain(..) {
                    unsafe { ILFree(Some(pidl.cast_const())) };
                }
            }
        }

        let mut pidls = PidlGuard(Vec::with_capacity(candidates.len()));
        let mut queued = Vec::with_capacity(candidates.len());
        let mut lookup = FxHashMap::default();

        for cand in candidates {
            if self.cancel.cancelled() {
                self.result.cancelled = true;
                self.result.not_attempted_count += queued.len() + 1;
                return BatchCompletion::Stop;
            }
            let Some(wide) = wide_path(&cand.path).ok() else {
                self.result.failed_count += 1;
                self.result.issue("queueFailed", Some(&cand.path), None);
                self.progress.advance(1);
                continue;
            };
            let pidl = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
            if pidl.is_null() {
                self.result.failed_count += 1;
                self.result.issue("queueFailed", Some(&cand.path), None);
                self.progress.advance(1);
                continue;
            }
            let idx = queued.len();
            lookup.insert(path_key(&cand.path), idx);
            pidls.0.push(pidl);
            queued.push(cand);
        }

        if queued.is_empty() {
            return BatchCompletion::Done;
        }

        let const_pidls: Vec<*const ITEMIDLIST> = pidls.0.iter().map(|p| p.cast_const()).collect();
        let array: IShellItemArray =
            match unsafe { SHCreateShellItemArrayFromIDLists(&const_pidls) } {
                Ok(arr) => arr,
                Err(error) => {
                    self.result.failed_count += queued.len();
                    self.result
                        .issue("queueFailed", Some(&queued[0].path), Some(error.code()));
                    self.progress.advance(queued.len());
                    return BatchCompletion::Done;
                }
            };

        let statuses = Arc::new(Mutex::new(vec![DeleteStatus::default(); queued.len()]));
        let targets = queued
            .iter()
            .map(|c| (c.path.clone(), c.identity))
            .collect::<Vec<_>>();
        let sink: IFileOperationProgressSink = RecycleBatchSink {
            lookup,
            targets,
            cancel: self.cancel.clone(),
            statuses: statuses.clone(),
            progress: self.progress.clone(),
        }
        .into();

        let cookie = match unsafe { operation.Advise(&sink) } {
            Ok(cookie) => cookie,
            Err(error) => {
                self.result.not_attempted_count += queued.len();
                self.result
                    .issue("shellUnavailable", None, Some(error.code()));
                return BatchCompletion::Stop;
            }
        };

        let items_unk = match array.cast::<windows::core::IUnknown>() {
            Ok(unk) => unk,
            Err(error) => {
                let _ = unsafe { operation.Unadvise(cookie) };
                self.result.failed_count += queued.len();
                self.result.issue("queueFailed", None, Some(error.code()));
                self.progress.advance(queued.len());
                return BatchCompletion::Done;
            }
        };

        if let Err(error) = unsafe { operation.DeleteItems(&items_unk) } {
            let _ = unsafe { operation.Unadvise(cookie) };
            self.result.failed_count += queued.len();
            self.result
                .issue("queueFailed", Some(&queued[0].path), Some(error.code()));
            self.progress.advance(queued.len());
            return BatchCompletion::Done;
        }
        drop(pidls);

        let performed = unsafe { operation.PerformOperations() };
        let aborted = unsafe { operation.GetAnyOperationsAborted() };
        let _ = unsafe { operation.Unadvise(cookie) };

        let final_statuses = std::mem::take(&mut *statuses.lock());
        self.reconcile_recycle(
            queued,
            final_statuses,
            performed,
            aborted.map(|flag| flag.as_bool()),
        )
    }

    fn reconcile_recycle(
        &mut self,
        queued: Vec<Candidate>,
        statuses: Vec<DeleteStatus>,
        performed: ComResult<()>,
        aborted: ComResult<bool>,
    ) -> BatchCompletion {
        let mut unstarted = Vec::new();
        let mut local_rejection = None;
        let mut unfinished_delete = false;

        for (candidate, status) in queued.into_iter().zip(statuses) {
            if !status.started && status.rejection.is_none() && status.post.is_none() {
                unstarted.push(candidate);
                continue;
            }
            if !status.counted {
                self.progress.advance(1);
            }
            if let Some(rejection) = status.rejection {
                match rejection {
                    DeleteRejection::Cancelled => {
                        self.result.cancelled = true;
                        if status.started {
                            self.result.failed_count += 1;
                        } else {
                            self.result.not_attempted_count += 1;
                        }
                    }
                    DeleteRejection::Changed => {
                        self.result.skipped_count += 1;
                        local_rejection = Some(E_ABORT);
                        self.result
                            .issue("changed", Some(&candidate.path), Some(E_ABORT));
                    }
                    DeleteRejection::WrongMode(code) => {
                        self.result.failed_count += 1;
                        local_rejection = Some(code);
                        self.result
                            .issue("modeMismatch", Some(&candidate.path), Some(code));
                    }
                }
            } else if let Some(post) = status.post {
                if status.started && post.code.is_ok() && post.mode_matches && gone(&candidate.path)
                {
                    self.result.removed.push(candidate.id);
                    continue;
                }
                self.result.failed_count += 1;
                let reason = if post.code.is_err() {
                    "deleteFailed"
                } else if !post.mode_matches {
                    "modeMismatch"
                } else {
                    "verificationFailed"
                };
                self.result
                    .issue(reason, Some(&candidate.path), Some(post.code));
            } else {
                self.result.failed_count += 1;
                unfinished_delete = true;
                self.result
                    .issue("deleteFailed", Some(&candidate.path), None);
            }
        }

        self.result.cancelled |= self.cancel.cancelled();
        if self.result.cancelled {
            self.result.not_attempted_count += unstarted.len();
            return BatchCompletion::Stop;
        }
        let shell_failed = performed.as_ref().err().map(|error| error.code());
        if let Some(code) = local_rejection
            && !unfinished_delete
            && aborted.is_ok()
            && shell_failed.is_none_or(|hr| hr == code || hr == COPYENGINE_E_CANCELLED)
        {
            return if unstarted.is_empty() {
                BatchCompletion::Done
            } else {
                BatchCompletion::Retry(unstarted)
            };
        }
        if !matches!(aborted, Ok(false)) || performed.is_err() || !unstarted.is_empty() {
            self.result.not_attempted_count += unstarted.len();
            self.result.issue(
                "batchInterrupted",
                None,
                shell_failed.or_else(|| aborted.err().map(|error| error.code())),
            );
            return BatchCompletion::Stop;
        }
        BatchCompletion::Done
    }
}

enum BatchCompletion {
    Done,
    Retry(Vec<Candidate>),
    Stop,
}

fn recycle_operation() -> ComResult<IFileOperation> {
    let operation: IFileOperation =
        unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)? };
    let flags = FOF_SILENT
        | FOF_NOCONFIRMATION
        | FOF_NOERRORUI
        | FOFX_RECYCLEONDELETE
        | FOFX_ADDUNDORECORD
        | FOF_ALLOWUNDO;
    unsafe { operation.SetOperationFlags(flags)? };
    Ok(operation)
}

fn shell_item_key(item: &Ref<'_, IShellItem>) -> Option<String> {
    let item = item.as_ref()?;
    let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH).ok()? };
    if raw.0.is_null() {
        return None;
    }
    let os = OsString::from_wide(unsafe { raw.as_wide() });
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    Some(path_key(Path::new(&os)))
}

#[implement(IFileOperationProgressSink)]
struct RecycleBatchSink {
    lookup: FxHashMap<String, usize>,
    targets: Vec<(PathBuf, Identity)>,
    cancel: CancelToken,
    statuses: Arc<Mutex<Vec<DeleteStatus>>>,
    progress: Arc<CleanupProgress>,
}

#[derive(Clone, Copy, Default)]
struct DeleteStatus {
    started: bool,
    rejection: Option<DeleteRejection>,
    post: Option<PostDelete>,
    counted: bool,
}

#[derive(Clone, Copy)]
enum DeleteRejection {
    Cancelled,
    Changed,
    WrongMode(HRESULT),
}

#[derive(Clone, Copy)]
struct PostDelete {
    code: HRESULT,
    mode_matches: bool,
}

type Item<'a> = Ref<'a, IShellItem>;

impl IFileOperationProgressSink_Impl for RecycleBatchSink_Impl {
    fn PreDeleteItem(&self, flags: u32, item: Item<'_>) -> ComResult<()> {
        if self.cancel.cancelled() {
            if let Some(idx) = shell_item_key(&item).and_then(|k| self.lookup.get(&k).copied()) {
                self.statuses.lock()[idx].rejection = Some(DeleteRejection::Cancelled);
            }
            return Err(E_ABORT.into());
        }
        let recycle = flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0;
        let Some(idx) = shell_item_key(&item).and_then(|k| self.lookup.get(&k).copied()) else {
            // Descendant item inside a directory being recycled: only guard against silent nuke.
            return if recycle {
                Ok(())
            } else {
                Err(COPYENGINE_E_RECYCLE_FORCE_NUKE.into())
            };
        };

        let (path, expected) = &self.targets[idx];
        let rejection = if !recycle {
            Some((
                DeleteRejection::WrongMode(COPYENGINE_E_RECYCLE_FORCE_NUKE),
                COPYENGINE_E_RECYCLE_FORCE_NUKE,
            ))
        } else if !expected.matches(path, !expected.dir) {
            // Only verify mtime on files; directories never trigger false-positive mtime aborts.
            Some((DeleteRejection::Changed, E_ABORT))
        } else {
            None
        };

        let mut statuses = self.statuses.lock();
        if self.cancel.cancelled() {
            statuses[idx].rejection = Some(DeleteRejection::Cancelled);
            return Err(E_ABORT.into());
        }
        if let Some((reason, code)) = rejection {
            statuses[idx].rejection = Some(reason);
            return Err(code.into());
        }
        statuses[idx].started = true;
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        item: Item<'_>,
        result: HRESULT,
        recycled: Item<'_>,
    ) -> ComResult<()> {
        let Some(idx) = shell_item_key(&item).and_then(|k| self.lookup.get(&k).copied()) else {
            return Ok(());
        };
        let mut should_advance = false;
        {
            let mut statuses = self.statuses.lock();
            let st = &mut statuses[idx];
            st.post = Some(PostDelete {
                code: result,
                mode_matches: !recycled.is_null(),
            });
            if st.started && !st.counted {
                st.counted = true;
                should_advance = true;
            }
        }
        if should_advance {
            self.progress.advance(1);
        }
        Ok(())
    }

    fn StartOperations(&self) -> ComResult<()> {
        Ok(())
    }
    fn FinishOperations(&self, result: HRESULT) -> ComResult<()> {
        result.ok()
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> ComResult<()> {
        if self.cancel.cancelled() {
            Err(E_ABORT.into())
        } else {
            Ok(())
        }
    }
    fn ResetTimer(&self) -> ComResult<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> ComResult<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> ComResult<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Item<'_>, _: &PCWSTR) -> ComResult<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: &PCWSTR,
        _: HRESULT,
        _: Item<'_>,
    ) -> ComResult<()> {
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> ComResult<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: Item<'_>,
        _: &PCWSTR,
        _: HRESULT,
        _: Item<'_>,
    ) -> ComResult<()> {
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> ComResult<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: Item<'_>,
        _: &PCWSTR,
        _: HRESULT,
        _: Item<'_>,
    ) -> ComResult<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Item<'_>, _: &PCWSTR) -> ComResult<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Item<'_>,
    ) -> ComResult<()> {
        Ok(())
    }
}
