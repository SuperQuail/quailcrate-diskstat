use parking_lot::Mutex;
use rustc_hash::FxHashSet;
use std::ffi::c_void;
use std::mem::{offset_of, size_of, zeroed};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::{
    ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE, STATUS_BUFFER_TOO_SMALL,
    STATUS_INFO_LENGTH_MISMATCH, STATUS_INVALID_INFO_CLASS, STATUS_NOT_IMPLEMENTED, UNICODE_STRING,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

// SYSTEM_BASICPROCESS_INFORMATION in winternl.h (Windows 11 26100.4770 and later).
#[repr(C)]
struct BasicProcessInformation {
    next: u32,
    pid: usize,
    parent_pid: usize,
    sequence: u64,
    name: UNICODE_STRING,
}

type QuerySystemInformation = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;
const SYSTEM_BASIC_PROCESS_INFORMATION: u32 = 252;
const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
const BASIC_NAME_OFFSET: usize = offset_of!(BasicProcessInformation, name);
const FULL_NAME_OFFSET: usize = offset_of!(SYSTEM_PROCESS_INFORMATION, ImageName);

fn system_query() -> Option<QuerySystemInformation> {
    static QUERY: OnceLock<Option<QuerySystemInformation>> = OnceLock::new();
    *QUERY.get_or_init(|| unsafe {
        let module = GetModuleHandleW(windows_sys::w!("ntdll.dll"));
        let address = GetProcAddress(module, c"NtQuerySystemInformation".as_ptr().cast())?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            QuerySystemInformation,
        >(address))
    })
}

fn snapshot_names(
    buffer: &[usize],
    length: usize,
    name_offset: usize,
) -> Option<FxHashSet<String>> {
    if length > std::mem::size_of_val(buffer) {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), length) };
    let mut names = FxHashSet::default();
    let mut position = 0;
    loop {
        let record = bytes.get(position..)?;
        let next = u32::from_ne_bytes(record.get(..4)?.try_into().ok()?) as usize;
        if !next.is_multiple_of(align_of::<usize>()) {
            return None;
        }
        let record = record.get(..if next == 0 { record.len() } else { next })?;
        let field = record.get(name_offset..name_offset + size_of::<UNICODE_STRING>())?;
        let name = unsafe { field.as_ptr().cast::<UNICODE_STRING>().read_unaligned() };
        if name.Length > name.MaximumLength || name.Length % 2 != 0 {
            return None;
        }
        if name.Length != 0 {
            let offset = (name.Buffer as usize).checked_sub(bytes.as_ptr() as usize)?;
            let end = offset.checked_add(usize::from(name.Length))?;
            let (prefix, units, suffix) = unsafe { bytes.get(offset..end)?.align_to::<u16>() };
            if !prefix.is_empty() || !suffix.is_empty() {
                return None;
            }
            let mut exe = String::from_utf16_lossy(units);
            exe.make_ascii_lowercase();
            names.insert(exe);
        }
        if next == 0 {
            return Some(names);
        }
        position = position.checked_add(next)?;
    }
}

fn native_snapshot(
    query: QuerySystemInformation,
    buffer: &mut Vec<usize>,
    class: u32,
    offset: usize,
    minimum_size: usize,
) -> Result<FxHashSet<String>, i32> {
    const MAX_BYTES: usize = 64 << 20;
    let mut size = std::mem::size_of_val(buffer.as_slice()).max(minimum_size);
    while size <= MAX_BYTES {
        buffer.resize(size.div_ceil(size_of::<usize>()), 0);
        let mut returned = 0;
        let status = unsafe {
            query(
                class,
                buffer.as_mut_ptr().cast(),
                size as u32,
                &mut returned,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH || status == STATUS_BUFFER_TOO_SMALL {
            size = (size * 2).max(returned as usize);
            continue;
        }
        if status < 0 {
            return Err(status);
        }
        return snapshot_names(buffer, returned as usize, offset)
            .ok_or(STATUS_INFO_LENGTH_MISMATCH);
    }
    Err(STATUS_BUFFER_TOO_SMALL)
}

#[derive(Default)]
pub struct RunningProcesses {
    names: FxHashSet<String>,
    unavailable: bool,
}

impl RunningProcesses {
    pub fn capture() -> Self {
        if let Some(query) = system_query() {
            // Scan workers are short-lived. Share space for one result across workers while
            // letting concurrent callers query the OS independently.
            static SCRATCH: Mutex<Vec<usize>> = Mutex::new(Vec::new());
            let mut buffer = std::mem::take(&mut *SCRATCH.lock());
            let result = Self::native(query, &mut buffer);
            let mut scratch = SCRATCH.lock();
            if buffer.len() > scratch.len() {
                *scratch = buffer;
            }
            if let Ok(names) = result {
                return Self {
                    names,
                    unavailable: false,
                };
            }
        }
        Self::toolhelp()
    }

    fn native(
        query: QuerySystemInformation,
        buffer: &mut Vec<usize>,
    ) -> Result<FxHashSet<String>, i32> {
        static BASIC_UNSUPPORTED: AtomicBool = AtomicBool::new(false);
        if !BASIC_UNSUPPORTED.load(Ordering::Relaxed) {
            match native_snapshot(
                query,
                buffer,
                SYSTEM_BASIC_PROCESS_INFORMATION,
                BASIC_NAME_OFFSET,
                128 << 10,
            ) {
                Ok(names) => return Ok(names),
                Err(STATUS_INVALID_INFO_CLASS | STATUS_NOT_IMPLEMENTED) => {
                    BASIC_UNSUPPORTED.store(true, Ordering::Relaxed);
                }
                Err(_) => {}
            }
        }
        native_snapshot(
            query,
            buffer,
            SYSTEM_PROCESS_INFORMATION_CLASS,
            FULL_NAME_OFFSET,
            2 << 20,
        )
    }

    fn toolhelp() -> Self {
        let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        let mut result = Self::default();
        if handle == INVALID_HANDLE_VALUE {
            result.unavailable = true;
            return result;
        }
        let _owned = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        if unsafe { Process32FirstW(handle, &mut entry) } == 0 {
            result.unavailable = true;
            return result;
        }
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            result
                .names
                .insert(String::from_utf16_lossy(&entry.szExeFile[..end]).to_ascii_lowercase());
            if unsafe { Process32NextW(handle, &mut entry) } == 0 {
                result.unavailable = unsafe { GetLastError() } != ERROR_NO_MORE_FILES;
                break;
            }
        }
        result
    }

    pub(super) fn any(&self, names: &[&str]) -> bool {
        !names.is_empty()
            && (self.unavailable || names.iter().any(|name| self.names.contains(*name)))
    }
    #[cfg(test)]
    pub(super) fn with_processes(names: &[&str]) -> Self {
        Self {
            names: names.iter().map(|s| s.to_ascii_lowercase()).collect(),
            unavailable: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_native_record_formats_and_rejects_malformed_lists() {
        // The first record models the idle process with an empty image name.
        for name_offset in [BASIC_NAME_OFFSET, FULL_NAME_OFFSET] {
            let mut words = [0usize; 64];
            let base = words.as_mut_ptr().cast::<u8>();
            let total = std::mem::size_of_val(&words);
            let record_bytes = 160usize;
            let field = record_bytes + name_offset;
            let name_start = field + size_of::<UNICODE_STRING>();
            let name = "GaMe.ExE"
                .encode_utf16()
                .flat_map(u16::to_ne_bytes)
                .collect::<Vec<_>>();
            let name_length = name.len() as u16;
            let pointer_pos = field + offset_of!(UNICODE_STRING, Buffer);
            let bytes = unsafe { std::slice::from_raw_parts_mut(base, total) };
            bytes[..4].copy_from_slice(&(record_bytes as u32).to_ne_bytes());
            bytes[field..field + 2].copy_from_slice(&name_length.to_ne_bytes());
            bytes[field + 2..field + 4].copy_from_slice(&name_length.to_ne_bytes());
            bytes[pointer_pos..pointer_pos + size_of::<usize>()]
                .copy_from_slice(&(base as usize + name_start).to_ne_bytes());
            bytes[name_start..name_start + name.len()].copy_from_slice(&name);
            let length = name_start + name.len();
            let names = snapshot_names(&words, length, name_offset).unwrap();
            assert_eq!(names.len(), 1);
            assert!(names.contains("game.exe"));
            assert!(snapshot_names(&words, length - 1, name_offset).is_none());
            assert!(snapshot_names(&words, field, name_offset).is_none());
            assert!(snapshot_names(&words, total + 1, name_offset).is_none());

            let bytes = unsafe { std::slice::from_raw_parts_mut(base, total) };
            bytes[..4].copy_from_slice(&u32::MAX.to_ne_bytes());
            assert!(snapshot_names(&words, length, name_offset).is_none());
            let bytes = unsafe { std::slice::from_raw_parts_mut(base, total) };
            bytes[..4].copy_from_slice(&(record_bytes as u32).to_ne_bytes());
            bytes[pointer_pos..pointer_pos + size_of::<usize>()]
                .copy_from_slice(&usize::MAX.to_ne_bytes());
            assert!(snapshot_names(&words, length, name_offset).is_none());
        }
    }
}
