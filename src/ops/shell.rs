use crate::scanner::media_probe;
use serde::Serialize;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::RawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetLogicalDriveStringsW, GetVolumeInformationW,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SetThreadErrorMode, THREAD_ERROR_MODE,
};
use windows::Win32::UI::Shell::{
    FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, ILCreateFromPathW, SHOpenFolderAndSelectItems, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::{Error, PCWSTR};

#[derive(Clone, Debug, Serialize)]
pub struct Drive {
    pub root: String,
    pub label: String,
    pub fs: String,
    pub bus: String,
    pub total: u64,
    pub free: u64,
}

pub fn system_root() -> PathBuf {
    let mut drive = std::env::var_os("SystemDrive").unwrap_or_else(|| "C:".into());
    drive.push(r"\");
    drive.into()
}

pub fn close_windows(thread: RawHandle) {
    unsafe extern "system" fn close(hwnd: HWND, _: LPARAM) -> windows::core::BOOL {
        let mut process = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut process));
            if process == std::process::id() && IsWindowVisible(hwnd).as_bool() {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        true.into()
    }
    unsafe {
        let id = windows_sys::Win32::System::Threading::GetThreadId(thread);
        if id != 0 {
            let _ = EnumThreadWindows(id, Some(close), LPARAM(0));
        }
    }
}

pub fn drives() -> Result<Vec<Drive>, String> {
    let mut old_mode = THREAD_ERROR_MODE::default();
    let restore_mode =
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, Some(&mut old_mode)) }.is_ok();
    let result = enumerate_drives();
    if restore_mode {
        unsafe {
            let _ = SetThreadErrorMode(old_mode, None);
        }
    }
    result
}

fn enumerate_drives() -> Result<Vec<Drive>, String> {
    let mut names = [0u16; 26 * 4 + 1];
    let count = unsafe { GetLogicalDriveStringsW(Some(&mut names)) } as usize;
    if count == 0 {
        return Err(Error::from_thread().to_string());
    }
    if count >= names.len() {
        return Err("Drive list exceeded the Windows drive-letter range".into());
    }
    let mut list = Vec::new();
    for root in names[..count]
        .split_inclusive(|c| *c == 0)
        .filter(|name| name.len() > 1)
    {
        let path = PCWSTR(root.as_ptr());
        let (mut free, mut total) = (0, 0);
        if unsafe { GetDiskFreeSpaceExW(path, None, Some(&mut total), Some(&mut free)) }.is_err() {
            continue;
        }
        let mut label = [0u16; 261];
        let mut fs = [0u16; 261];
        unsafe {
            let _ = GetVolumeInformationW(path, Some(&mut label), None, None, None, Some(&mut fs));
        }
        let root = wide_text(root);
        let bus = media_probe::profile(Path::new(&root)).bus.into();
        list.push(Drive {
            root,
            label: wide_text(&label),
            fs: wide_text(&fs),
            bus,
            total,
            free,
        });
    }
    Ok(list)
}

fn wide_text(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}

pub(super) fn wide_path(path: &Path) -> Result<Vec<u16>, String> {
    let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) || !path.is_absolute() {
        return Err("Expected an absolute Windows path".into());
    }
    wide.push(0);
    Ok(wide)
}

pub(super) fn in_sta<T>(work: impl FnOnce() -> windows::core::Result<T>) -> Result<T, String> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.map_err(|e| e.to_string())?;
    let _apartment = Apartment;
    work().map_err(|e| e.to_string())
}

pub fn pick_folder() -> Result<Option<PathBuf>, String> {
    in_sta(|| unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_PICKFOLDERS
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_DONTADDTORECENT,
        )?;
        match dialog.Show(None) {
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            result => result?,
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(name.as_wide());
        CoTaskMemFree(Some(name.0.cast()));
        Ok(Some(path.into()))
    })
}

pub fn reveal(path: &Path) -> Result<(), String> {
    let wide = wide_path(path)?;
    in_sta(|| unsafe {
        let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        if pidl.is_null() {
            return Err(Error::new(
                windows::Win32::Foundation::E_FAIL,
                "Explorer could not resolve this path",
            ));
        }
        let result = SHOpenFolderAndSelectItems(pidl, None, 0);
        CoTaskMemFree(Some(pidl.cast()));
        result
    })
}
