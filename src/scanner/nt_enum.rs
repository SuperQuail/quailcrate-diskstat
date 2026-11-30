use super::{CancelToken, filter};
use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, Prefix};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

pub(crate) struct Handle(pub HANDLE);
impl Handle {
    pub fn new(handle: HANDLE) -> io::Result<Self> {
        if handle == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub(crate) fn wide(path: &Path) -> Vec<u16> {
    let contents = path.as_os_str().encode_wide();
    let mut wide = Vec::new();
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(_) => {
                wide.extend(r"\\?\".encode_utf16());
                wide.extend(contents);
            }
            Prefix::UNC(_, _) => {
                wide.extend(r"\\?\UNC\".encode_utf16());
                wide.extend(contents.skip(2));
            }
            _ => wide.extend(contents),
        },
        _ => wide.extend(contents),
    }
    for c in &mut wide {
        if *c == 47 {
            *c = 92;
        }
    }
    wide.push(0);
    wide
}

pub(crate) struct Entry<'a> {
    pub name: &'a [u16],
    pub attrs: u32,
    pub tag: u32,
    pub logical: u64,
    pub alloc: u64,
    pub mtime: i64,
    pub id: u64,
}

type NtQuery = unsafe extern "system" fn(
    HANDLE,
    HANDLE,
    *mut c_void,
    *mut c_void,
    *mut IO_STATUS_BLOCK,
    *mut c_void,
    u32,
    u32,
    u8,
    *const c_void,
    u8,
) -> i32;

fn native_query() -> Option<NtQuery> {
    static QUERY: OnceLock<Option<NtQuery>> = OnceLock::new();
    *QUERY.get_or_init(|| unsafe {
        let module = GetModuleHandleW(windows_sys::w!("ntdll.dll"));
        let f = GetProcAddress(module, c"NtQueryDirectoryFile".as_ptr().cast())?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            NtQuery,
        >(f))
    })
}

const FILE_SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

#[repr(align(16))]
pub(crate) struct Buffer([u8; 65536]);
impl Buffer {
    pub fn new() -> Self {
        Self([0; 65536])
    }
}

fn timestamp(ticks: u64) -> i64 {
    (ticks as i64).saturating_sub(116_444_736_000_000_000)
}

pub(crate) fn hardlink_metadata(path: &Path, identity: u64) -> Option<(u64, u64, i64)> {
    let path = wide(path);
    let handle = Handle::new(unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_ALL,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    })
    .ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    if unsafe { GetFileInformationByHandle(handle.0, &mut info) } == 0 {
        return None;
    }
    let actual = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if actual != identity
        || info.dwFileAttributes
            & (FILE_ATTRIBUTE_DIRECTORY
                | FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            != 0
    {
        return None;
    }
    let mut standard: FILE_STANDARD_INFO = unsafe { zeroed() };
    if unsafe {
        GetFileInformationByHandleEx(
            handle.0,
            FileStandardInfo,
            (&mut standard as *mut FILE_STANDARD_INFO).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    } == 0
    {
        return None;
    }
    let time = (u64::from(info.ftLastWriteTime.dwHighDateTime) << 32)
        | u64::from(info.ftLastWriteTime.dwLowDateTime);
    Some((
        u64::try_from(standard.EndOfFile).ok()?,
        u64::try_from(standard.AllocationSize).ok()?,
        timestamp(time),
    ))
}

fn valid_name(s: &[u16]) -> bool {
    !s.is_empty() && s != [46] && s != [46, 46] && !s.iter().any(|c| matches!(c, 0 | 47 | 58 | 92))
}

pub(crate) fn enumerate(
    path: &mut Vec<u16>,
    buffer: &mut Buffer,
    cancel: &CancelToken,
    mut emit: impl FnMut(Entry<'_>),
) -> io::Result<()> {
    let handle = Handle::new(unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_SHARE_ALL,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    })?;
    let mut attr: FILE_ATTRIBUTE_TAG_INFO = unsafe { zeroed() };
    let tag_known = unsafe {
        GetFileInformationByHandleEx(
            handle.0,
            FileAttributeTagInfo,
            (&mut attr as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } != 0;
    if !tag_known {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(handle.0, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        attr.FileAttributes = info.dwFileAttributes;
        if attr.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("cannot identify directory reparse tag"));
        }
    }
    if !filter::classify(attr.FileAttributes, attr.ReparseTag).1 {
        return Err(io::Error::other(
            "directory was replaced by a reparse point",
        ));
    }
    if let Some(query) = native_query() {
        let mut first = true;
        loop {
            cancel.check()?;
            let mut iosb: IO_STATUS_BLOCK = unsafe { zeroed() };
            let status = unsafe {
                query(
                    handle.0,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    &mut iosb,
                    buffer.0.as_mut_ptr().cast(),
                    buffer.0.len() as u32,
                    37,
                    0,
                    null(),
                    first as u8,
                )
            } as u32;
            if matches!(status, 0x80000006 | 0xc000000f) {
                return Ok(());
            }
            if first && matches!(status, 0xc0000003 | 0xc00000bb | 0xc0000002 | 0xc000000d) {
                break;
            }
            if status != 0 {
                if status == 0xc0000022 {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                return Err(io::Error::other(format!(
                    "directory query failed (NTSTATUS {status:08x})"
                )));
            }
            first = false;
            let end = iosb.Information;
            if end > buffer.0.len() || end == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut at = 0;
            loop {
                let data = &buffer.0[at..end];
                if data.len() < 104 || at % 8 != 0 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let u32_at = |i| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
                let u64_at = |i| u64::from_le_bytes(data[i..i + 8].try_into().unwrap());
                let next = u32_at(0) as usize;
                let len = u32_at(60) as usize;
                if !len.is_multiple_of(2)
                    || len > data.len() - 104
                    || (next != 0 && !(104 + len..data.len()).contains(&next))
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                // The NT record starts on an eight-byte boundary and FileName begins at byte 104.
                let name = unsafe {
                    std::slice::from_raw_parts(data.as_ptr().add(104).cast::<u16>(), len / 2)
                };
                if valid_name(name) {
                    emit(Entry {
                        name,
                        attrs: u32_at(56),
                        tag: u32_at(64),
                        logical: u64_at(40),
                        alloc: u64_at(48),
                        mtime: timestamp(u64_at(24)),
                        id: u64_at(96),
                    });
                }
                if next == 0 {
                    break;
                }
                at += next;
            }
        }
    }
    fallback(path, cancel, emit)
}

fn fallback(
    path: &mut Vec<u16>,
    cancel: &CancelToken,
    mut emit: impl FnMut(Entry<'_>),
) -> io::Result<()> {
    struct Find(HANDLE);
    impl Drop for Find {
        fn drop(&mut self) {
            unsafe {
                FindClose(self.0);
            }
        }
    }
    path.pop();
    let base = path.len();
    if path.last() != Some(&92) {
        path.push(92);
    }
    let dir = path.len();
    path.extend([42, 0]);
    let mut data: WIN32_FIND_DATAW = unsafe { zeroed() };
    let search = unsafe {
        FindFirstFileExW(
            path.as_ptr(),
            FindExInfoBasic,
            (&mut data as *mut WIN32_FIND_DATAW).cast(),
            FindExSearchNameMatch,
            null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    path.truncate(dir);
    let result = (|| {
        if search == INVALID_HANDLE_VALUE {
            let err = io::Error::last_os_error();
            return if err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
                Ok(())
            } else {
                Err(err)
            };
        }
        let _find = Find(search);
        loop {
            cancel.check()?;
            let name = &data.cFileName[..data
                .cFileName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cFileName.len())];
            if valid_name(name) {
                let logical = (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow);
                let (flags, _, opaque) = filter::classify(data.dwFileAttributes, data.dwReserved0);
                let (mut alloc, mut id) = (0, 0);
                if !flags.contains(crate::vfs::NodeFlags::IS_CLOUD_ONLY) && !opaque {
                    path.extend(name);
                    path.push(0);
                    if let Ok(handle) = Handle::new(unsafe {
                        CreateFileW(
                            path.as_ptr(),
                            FILE_READ_ATTRIBUTES,
                            FILE_SHARE_ALL,
                            null(),
                            OPEN_EXISTING,
                            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                            null_mut(),
                        )
                    }) {
                        let mut standard: FILE_STANDARD_INFO = unsafe { zeroed() };
                        if !flags.contains(crate::vfs::NodeFlags::IS_DIR)
                            && unsafe {
                                GetFileInformationByHandleEx(
                                    handle.0,
                                    FileStandardInfo,
                                    (&mut standard as *mut FILE_STANDARD_INFO).cast(),
                                    size_of::<FILE_STANDARD_INFO>() as u32,
                                )
                            } != 0
                        {
                            alloc = standard.AllocationSize.max(0) as u64;
                        }
                        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
                        if unsafe { GetFileInformationByHandle(handle.0, &mut info) } != 0 {
                            id = (u64::from(info.nFileIndexHigh) << 32)
                                | u64::from(info.nFileIndexLow);
                        }
                    }
                    path.truncate(dir);
                }
                let time = (u64::from(data.ftLastWriteTime.dwHighDateTime) << 32)
                    | u64::from(data.ftLastWriteTime.dwLowDateTime);
                emit(Entry {
                    name,
                    attrs: data.dwFileAttributes,
                    tag: data.dwReserved0,
                    logical,
                    alloc,
                    mtime: timestamp(time),
                    id,
                });
            }
            if unsafe { FindNextFileW(search, &mut data) } == 0 {
                let err = io::Error::last_os_error();
                return if err.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    Ok(())
                } else {
                    Err(err)
                };
            }
        }
    })();
    path.truncate(base);
    path.push(0);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn fallback_preserves_sizes_ids_and_path_buffer() {
        let path = std::env::temp_dir().join(format!("diskstat-fallback-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let file = path.join("sample.bin");
        fs::write(&file, vec![1; 16384]).unwrap();
        let nested = path.join("nested");
        fs::create_dir(&nested).unwrap();
        let mut dir = wide(&path);
        let expected = dir.clone();
        let mut rows = Vec::new();
        fallback(&mut dir, &CancelToken::new(), |e| {
            rows.push((String::from_utf16_lossy(e.name), e.logical, e.alloc, e.id));
        })
        .unwrap();
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&nested).unwrap();
        fs::remove_dir(&path).unwrap();
        assert_eq!(rows.len(), 2);
        let (_, logical, alloc, id) = rows.iter().find(|r| r.0 == "sample.bin").unwrap();
        assert_eq!(*logical, 16384);
        assert!(*alloc > 0 && *id != 0);
        let (_, _, alloc, id) = rows.iter().find(|r| r.0 == "nested").unwrap();
        assert_eq!(*alloc, 0);
        assert_ne!(*id, 0);
        assert_eq!(dir, expected);
    }
}
