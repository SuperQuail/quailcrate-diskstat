use crate::cleaner::protect::is_protected_path;
use crate::vfs::{NodeFlags, Snapshot};
use rustc_hash::FxHashSet;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use windows::core::HRESULT;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_DIR_NOT_EMPTY, ERROR_FILE_NOT_FOUND, ERROR_INVALID_FUNCTION,
    ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileDispositionInfo, FileDispositionInfoEx, GetFileInformationByHandle,
    OPEN_EXISTING, SetFileAttributesW, SetFileInformationByHandle,
};

pub(super) const UNSAFE_ATTRS: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    | FILE_ATTRIBUTE_RECALL_ON_OPEN;

const FILE_DISPOSITION_FLAG_DELETE: u32 = 0x0000_0001;
const FILE_DISPOSITION_FLAG_POSIX_SEMANTICS: u32 = 0x0000_0002;
const FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE: u32 = 0x0000_0010;

#[repr(C)]
struct DispositionInfoEx {
    flags: u32,
}

#[repr(C)]
struct DispositionInfo {
    delete_file: u8,
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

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

/// Caches canonicalized, non-reparse parent directories so expanding thousands of
/// siblings (e.g. `%TEMP%`) validates the shared ancestor chain only once.
#[derive(Default)]
pub(super) struct AncestorCache {
    safe_parents: FxHashSet<PathBuf>,
    unsafe_parents: FxHashSet<PathBuf>,
}

impl AncestorCache {
    pub(super) fn safe_parent(&mut self, parent: &Path) -> bool {
        if self.safe_parents.contains(parent) {
            return true;
        }
        if self.unsafe_parents.contains(parent) {
            return false;
        }
        let ok = verify_parent_chain(parent);
        if ok {
            self.safe_parents.insert(parent.to_owned());
        } else {
            self.unsafe_parents.insert(parent.to_owned());
        }
        ok
    }

    pub(super) fn safe_target(&mut self, path: &Path) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        if !self.safe_parent(parent) || is_protected_path(path) {
            return false;
        }
        fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & UNSAFE_ATTRS == 0)
    }
}

fn verify_parent_chain(parent: &Path) -> bool {
    let ordinary = parent.ancestors().all(|p| {
        fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & UNSAFE_ATTRS == 0)
    });
    if !ordinary {
        return false;
    }
    let Ok(physical) = fs::canonicalize(parent) else {
        return false;
    };
    crate::cleaner::path_key(&physical) == crate::cleaner::path_key(parent)
}

#[derive(Clone, Copy)]
pub(super) struct Identity {
    pub(super) number: u64,
    pub(super) dir: bool,
    pub(super) size: u64,
    pub(super) mtime: i64,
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

    #[inline]
    pub(super) fn matches_info(self, info: &BY_HANDLE_FILE_INFORMATION, check_mtime: bool) -> bool {
        let identity = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        let length = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        let ticks = (u64::from(info.ftLastWriteTime.dwHighDateTime) << 32)
            | u64::from(info.ftLastWriteTime.dwLowDateTime);
        let mtime = (ticks / 10_000_000) as i64 - 11_644_473_600;
        info.dwFileAttributes & UNSAFE_ATTRS == 0
            && self.number == identity
            && self.dir == (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0)
            && (self.dir || self.size == length)
            && (!check_mtime || self.dir || self.mtime == mtime)
    }

    /// Query the entry itself without following junctions or recalling cloud data.
    pub(super) fn matches(self, path: &Path, check_mtime: bool) -> bool {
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
        self.matches_info(&info, check_mtime)
    }
}

pub(super) fn wide_extended_path(path: &Path) -> Option<Vec<u16>> {
    let raw: Vec<u16> = path.as_os_str().encode_wide().collect();
    if raw.is_empty() || raw.contains(&0) {
        return None;
    }
    const PREFIX: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    let mut wide = Vec::with_capacity(raw.len() + 9);
    if raw.starts_with(&PREFIX) {
        wide.extend_from_slice(&raw);
    } else if raw.len() >= 2 && raw[0] == b'\\' as u16 && raw[1] == b'\\' as u16 {
        wide.extend_from_slice(&PREFIX);
        wide.extend_from_slice(&[b'U' as u16, b'N' as u16, b'C' as u16, b'\\' as u16]);
        wide.extend_from_slice(&raw[2..]);
    } else {
        wide.extend_from_slice(&PREFIX);
        wide.extend_from_slice(&raw);
    }
    wide.push(0);
    Some(wide)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PermanentOutcome {
    Deleted,
    Missing,
    Changed,
    DirNotEmpty,
    Failed(HRESULT),
}

/// Atomically verifies file identity and marks the exact open handle for deletion
/// via `FileDispositionInfoEx` (with `FileDispositionInfo` fallback for FAT/exFAT).
/// Never follows reparse points, never recalls cloud placeholders, and avoids TOCTOU races.
pub(super) fn unlink_permanent(
    path: &Path,
    expected: Identity,
    check_mtime: bool,
) -> PermanentOutcome {
    let Some(wide) = wide_extended_path(path) else {
        return PermanentOutcome::Failed(HRESULT::from_win32(ERROR_INVALID_PARAMETER));
    };
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            DELETE | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        let err = unsafe { GetLastError() };
        return match err {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => PermanentOutcome::Missing,
            _ => PermanentOutcome::Failed(HRESULT::from_win32(err)),
        };
    }
    let handle = OwnedHandle(raw);

    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle.0, &mut info) } == 0 {
        let err = unsafe { GetLastError() };
        return PermanentOutcome::Failed(HRESULT::from_win32(err));
    }
    if !expected.matches_info(&info, check_mtime) {
        return PermanentOutcome::Changed;
    }

    let disp_ex = DispositionInfoEx {
        flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    let ok_ex = unsafe {
        SetFileInformationByHandle(
            handle.0,
            FileDispositionInfoEx,
            (&disp_ex as *const DispositionInfoEx).cast(),
            std::mem::size_of::<DispositionInfoEx>() as u32,
        )
    };
    if ok_ex != 0 {
        return PermanentOutcome::Deleted;
    }

    let err_ex = unsafe { GetLastError() };
    if err_ex == ERROR_DIR_NOT_EMPTY {
        return PermanentOutcome::DirNotEmpty;
    }

    // Fallback for filesystems that do not support FileDispositionInfoEx (FAT32 / exFAT / SMB).
    if matches!(
        err_ex,
        ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED
    ) {
        if info.dwFileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
            unsafe {
                SetFileAttributesW(
                    wide.as_ptr(),
                    info.dwFileAttributes & !FILE_ATTRIBUTE_READONLY,
                );
            }
        }
        let disp = DispositionInfo { delete_file: 1 };
        let ok = unsafe {
            SetFileInformationByHandle(
                handle.0,
                FileDispositionInfo,
                (&disp as *const DispositionInfo).cast(),
                std::mem::size_of::<DispositionInfo>() as u32,
            )
        };
        if ok != 0 {
            return PermanentOutcome::Deleted;
        }
        let err = unsafe { GetLastError() };
        return if err == ERROR_DIR_NOT_EMPTY {
            PermanentOutcome::DirNotEmpty
        } else {
            PermanentOutcome::Failed(HRESULT::from_win32(err))
        };
    }

    PermanentOutcome::Failed(HRESULT::from_win32(err_ex))
}

pub(super) fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}
