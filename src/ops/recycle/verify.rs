use crate::cleaner::{CleanReport, protect::is_protected_path};
use crate::scanner::CancelToken;
use crate::vfs::{NodeFlags, Snapshot};
use rustc_hash::FxHashMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::*;

const UNSAFE_ATTRS: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    | FILE_ATTRIBUTE_RECALL_ON_OPEN;

pub(super) fn valid_shell_path(path: &Path) -> bool {
    fn valid_name(name: &OsStr) -> bool {
        let Some(name) = name.to_str() else {
            return false;
        };
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        !name.ends_with([' ', '.'])
            && !name.contains([':', '*', '?', '"', '<', '>', '|', '\0'])
            && !matches!(
                stem.as_str(),
                "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$" | "CLOCK$"
            )
            && !(stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|s| {
                    matches!(
                        s,
                        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                }))
    }
    crate::scanner::validate_root(path).is_ok()
        && path.file_name().is_some()
        && path.components().all(|c| match c {
            Component::Normal(name) => valid_name(name),
            Component::Prefix(_) | Component::RootDir => true,
            _ => false,
        })
}

pub(super) fn safe_ancestors(path: &Path) -> bool {
    let ordinary = path.ancestors().skip(1).all(|p| {
        fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & UNSAFE_ATTRS == 0)
    });
    if !ordinary
        || !fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & UNSAFE_ATTRS == 0)
    {
        return false;
    }
    // A short-name or substituted drive root could hide a protected directory from
    // the scanner's rule matching. Shell operations must use the same physical path.
    let Ok(physical) = fs::canonicalize(path) else {
        return false;
    };
    crate::cleaner::path_key(&physical) == crate::cleaner::path_key(path)
        && !is_protected_path(&physical)
}

#[derive(Clone, Copy)]
pub(super) struct Identity {
    number: u64,
    dir: bool,
    size: u64,
    mtime: i64,
}

impl Identity {
    pub(super) fn from_tree(tree: &Snapshot, id: u32) -> Option<Self> {
        let node = tree.get(id)?;
        let number = tree.file_identity(id);
        if number == 0
            || node.is_pseudo()
            || node.flags.intersects(
                NodeFlags::IS_REPARSE | NodeFlags::IS_CLOUD_ONLY | NodeFlags::ACCESS_DENIED,
            )
        {
            return None;
        }
        Some(Self {
            number,
            dir: node.is_dir(),
            size: node.logical_size,
            mtime: node.mtime_unix,
        })
    }

    /// Query the entry itself without following junctions or recalling cloud data.
    pub(super) fn matches(self, path: &Path, check_mtime: bool) -> bool {
        if !fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & UNSAFE_ATTRS == 0) {
            return false;
        }
        let Ok(file) = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        else {
            return false;
        };
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return false;
        }
        let identity = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        let length = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        let ticks = (u64::from(info.ftLastWriteTime.dwHighDateTime) << 32)
            | u64::from(info.ftLastWriteTime.dwLowDateTime);
        let mtime = (ticks / 10_000_000) as i64 - 11_644_473_600;
        info.dwFileAttributes & UNSAFE_ATTRS == 0
            && self.number == identity
            && self.dir == (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0)
            && (self.dir || self.size == length)
            && (!check_mtime || self.mtime == mtime)
    }
}

/// Shell moves whole directories. Validate their entire current membership so a protected
/// or newly created descendant cannot hitch a ride inside an approved directory.
pub(super) fn unchanged_subtree(
    tree: &Snapshot,
    report: &CleanReport,
    id: u32,
    path: &Path,
    cancel: &CancelToken,
) -> bool {
    let mut stack = vec![(id, path.to_owned())];
    while let Some((id, path)) = stack.pop() {
        if cancel.cancelled()
            || report.is_protected(id)
            || is_protected_path(&path)
            || !valid_shell_path(&path)
            || !Identity::from_tree(tree, id).is_some_and(|i| i.matches(&path, true))
        {
            return false;
        }
        if !tree.get(id).unwrap().is_dir() {
            continue;
        }
        let mut expected: FxHashMap<_, _> = tree
            .children(id)
            .take_while(|_| !cancel.cancelled())
            .map(|c| (tree.os_name(c), c))
            .collect();
        let Ok(entries) = fs::read_dir(&path) else {
            return false;
        };
        for entry in entries {
            if cancel.cancelled() {
                return false;
            }
            let Ok(entry) = entry else { return false };
            let Some(child) = expected.remove(entry.file_name().as_os_str()) else {
                return false;
            };
            stack.push((child, entry.path()));
        }
        if !expected.is_empty() {
            return false;
        }
    }
    true
}

pub(super) fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// A permanently deleted directory can be partially emptied before Shell encounters a
/// locked child. Inspect only surviving original directories and return missing subtree roots.
pub(super) fn collect_missing_descendants(
    tree: &Snapshot,
    root: u32,
    path: PathBuf,
    removed: &mut Vec<u32>,
) {
    let mut pending = vec![(root, path)];
    while let Some((dir, path)) = pending.pop() {
        if !safe_ancestors(&path)
            || !Identity::from_tree(tree, dir).is_some_and(|i| i.matches(&path, false))
        {
            continue;
        }
        for child in tree.children(dir) {
            let child_path = path.join(tree.os_name(child));
            if gone(&child_path) {
                removed.push(child);
            } else if tree.get(child).is_some_and(|n| n.is_dir()) {
                pending.push((child, child_path));
            }
        }
    }
}
