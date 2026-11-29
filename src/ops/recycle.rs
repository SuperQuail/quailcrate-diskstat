#[cfg(test)]
mod tests;
mod verify;

use super::shell::{in_sta, wide_path};
use crate::cleaner::{CleanMode, CleanReport, protect::is_protected_path};
use crate::scanner::CancelToken;
use crate::vfs::{NONE, Snapshot};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{SystemTime, UNIX_EPOCH};
use verify::{
    Identity, collect_missing_descendants, gone, safe_ancestors, unchanged_subtree,
    valid_shell_path,
};
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    COPYENGINE_E_RECYCLE_FORCE_NUKE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, PCWSTR, Ref, Result as ComResult, implement};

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
    now: i64,
    queued: Vec<Candidate>,
    skipped: usize,
}

impl Batch<'_> {
    fn consider(&mut self, id: u32, path: PathBuf, cooldown: u64) {
        let old_enough =
            cooldown == 0 || self.now.saturating_sub(self.tree.latest_mtime(id)) >= cooldown as i64;
        if old_enough
            && safe_ancestors(&path)
            && let Some(identity) = Identity::from_tree(self.tree, id)
            && unchanged_subtree(self.tree, self.report, id, &path, self.cancel)
        {
            self.queued.push(Candidate { id, path, identity });
        } else {
            self.skipped += 1;
        }
    }

    fn expand(&mut self, selection: &Selection) {
        let path = self.tree.path(selection.id).unwrap();
        if selection.mode != CleanMode::EmptyChildren {
            self.consider(selection.id, path, selection.cooldown);
            return;
        }
        // A newly created direct child was never part of the user's confirmed selection.
        if !safe_ancestors(&path)
            || (selection.id != 0
                && !Identity::from_tree(self.tree, selection.id)
                    .is_some_and(|i| i.matches(&path, false)))
        {
            self.skipped += 1;
            return;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            self.skipped += 1;
            return;
        };
        let mut expected: FxHashMap<_, _> = self
            .tree
            .children(selection.id)
            .take_while(|_| !self.cancel.cancelled())
            .map(|c| (self.tree.os_name(c), c))
            .collect();
        for entry in entries {
            if self.cancel.cancelled() {
                return;
            }
            let Ok(entry) = entry else {
                self.skipped += 1;
                continue;
            };
            if let Some(child) = expected.remove(entry.file_name().as_os_str()) {
                self.consider(child, entry.path(), selection.cooldown);
            } else {
                self.skipped += 1;
            }
        }
        self.skipped += expected.len();
    }
}

pub(crate) fn trash_batch(
    tree: &Snapshot,
    report: &CleanReport,
    items: &[TrashRequest],
    cancel: &CancelToken,
    permanent: bool,
) -> Result<BatchResult, String> {
    let mut batch = Batch {
        tree,
        report,
        cancel,
        now: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64,
        queued: Vec::new(),
        skipped: 0,
    };
    let selected = selections(tree, report, items, cancel)?;
    for item in &selected {
        if cancel.cancelled() {
            return Err("Cleanup cancelled".into());
        }
        batch.expand(item);
    }
    let mut result = BatchResult {
        removed: Vec::new(),
        skipped_count: batch.skipped,
    };
    if batch.queued.is_empty() {
        return Ok(result);
    }
    // Membership checks on a large project may take time. Sample the guard processes
    // after those checks, immediately before starting the single shell transaction.
    let blocked = report.blocked_guard_roots(tree, selected.iter().map(|item| item.id));
    if !blocked.is_empty() {
        let mut ancestors = FxHashSet::default();
        for &id in &blocked {
            let mut parent = tree.get(id).unwrap().parent;
            while parent != NONE && ancestors.insert(parent) {
                parent = tree.get(parent).unwrap().parent;
            }
        }
        let before = batch.queued.len();
        batch.queued.retain(|candidate| {
            if ancestors.contains(&candidate.id) {
                return false;
            }
            let mut id = candidate.id;
            while id != NONE {
                if blocked.contains(&id) {
                    return false;
                }
                id = tree.get(id).unwrap().parent;
            }
            true
        });
        result.skipped_count += before - batch.queued.len();
        if batch.queued.is_empty() {
            return Ok(result);
        }
    }
    in_sta(|| unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        let mut flags = FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI;
        if !permanent {
            flags |= FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOF_ALLOWUNDO;
        }
        operation.SetOperationFlags(flags)?;
        let mut pending = Vec::new();
        for candidate in batch.queued {
            if cancel.cancelled() {
                return Err(E_ABORT.into());
            }
            let name = wide_path(&candidate.path).expect("validated scan path");
            let shell_item: ComResult<IShellItem> =
                SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None);
            let status = Arc::new(DeleteStatus::default());
            let sink: IFileOperationProgressSink = DeleteProgress {
                expected: candidate.identity,
                cancel: cancel.clone(),
                path: candidate.path.clone(),
                permanent,
                status: status.clone(),
            }
            .into();
            if let Ok(item) = shell_item
                && operation.DeleteItem(&item, &sink).is_ok()
            {
                pending.push((candidate, status));
            } else {
                result.skipped_count += 1;
            }
        }
        // An aborted operation can have completed preceding items.
        if !pending.is_empty() && !cancel.cancelled() {
            let _ = operation.PerformOperations();
        }
        for (candidate, status) in pending {
            if status.completed.load(Ordering::Acquire) && gone(&candidate.path) {
                result.removed.push(candidate.id);
            } else {
                result.skipped_count += 1;
                if permanent
                    && status.started.load(Ordering::Acquire)
                    && tree.get(candidate.id).is_some_and(|n| n.is_dir())
                {
                    collect_missing_descendants(
                        tree,
                        candidate.id,
                        candidate.path,
                        &mut result.removed,
                    );
                }
            }
        }
        Ok(result)
    })
}

#[implement(IFileOperationProgressSink)]
struct DeleteProgress {
    expected: Identity,
    cancel: CancelToken,
    path: PathBuf,
    permanent: bool,
    status: Arc<DeleteStatus>,
}

#[derive(Default)]
struct DeleteStatus {
    started: AtomicBool,
    completed: AtomicBool,
}

type Item<'a> = Ref<'a, IShellItem>;

impl IFileOperationProgressSink_Impl for DeleteProgress_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Item<'_>) -> ComResult<()> {
        let recycle = flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0;
        if !self.permanent && !recycle {
            return Err(COPYENGINE_E_RECYCLE_FORCE_NUKE.into());
        }
        if (self.permanent && recycle)
            || self.cancel.cancelled()
            || !safe_ancestors(&self.path)
            || !self.expected.matches(&self.path, true)
        {
            return Err(E_ABORT.into());
        }
        self.status.started.store(true, Ordering::Release);
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Item<'_>,
        result: HRESULT,
        recycled: Item<'_>,
    ) -> ComResult<()> {
        // Shell supplies a new item only when the deleted item went to the Recycle Bin.
        self.status.completed.store(
            result.is_ok() && recycled.is_null() == self.permanent,
            Ordering::Release,
        );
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
