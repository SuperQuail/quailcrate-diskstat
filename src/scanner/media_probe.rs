use super::nt_enum::{Handle, wide};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE;

pub struct MediaProfile {
    pub bus: &'static str,
    pub workers: usize,
}

fn query<T>(device: HANDLE, property: STORAGE_PROPERTY_ID) -> Option<T> {
    let request = STORAGE_PROPERTY_QUERY {
        PropertyId: property,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut output: T = unsafe { zeroed() };
    let mut size = 0;
    let ok = unsafe {
        DeviceIoControl(
            device,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&request as *const STORAGE_PROPERTY_QUERY).cast(),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            (&mut output as *mut T).cast(),
            size_of::<T>() as u32,
            &mut size,
            null_mut(),
        )
    };
    (ok != 0 && size as usize >= size_of::<T>()).then_some(output)
}

pub fn profile(path: &Path) -> MediaProfile {
    let cpus = std::thread::available_parallelism().map_or(2, usize::from);
    let fallback = MediaProfile {
        bus: "Local",
        workers: cpus.min(2),
    };
    let mut volume = vec![0u16; 32768];
    if unsafe {
        GetVolumePathNameW(
            wide(path).as_ptr(),
            volume.as_mut_ptr(),
            volume.len() as u32,
        )
    } == 0
    {
        return fallback;
    }
    if unsafe { GetDriveTypeW(volume.as_ptr()) } == DRIVE_REMOTE {
        return MediaProfile {
            bus: "Network",
            workers: 4,
        };
    }
    let mut device = [0u16; 64];
    if unsafe {
        GetVolumeNameForVolumeMountPointW(volume.as_ptr(), device.as_mut_ptr(), device.len() as u32)
    } == 0
    {
        return fallback;
    }
    let Some(end) = device.iter().position(|&c| c == 0) else {
        return fallback;
    };
    if end > 0 && device[end - 1] == b'\\' as u16 {
        device[end - 1] = 0;
    }
    let handle = unsafe {
        CreateFileW(
            device.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        )
    };
    let Ok(handle) = Handle::new(handle) else {
        return fallback;
    };
    let bus =
        query::<STORAGE_ADAPTER_DESCRIPTOR>(handle.0, StorageAdapterProperty).map(|d| d.BusType);
    let seeks = query::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(handle.0, StorageDeviceSeekPenaltyProperty)
        .map(|d| d.IncursSeekPenalty != 0);
    let (label, workers) = match (bus, seeks) {
        (_, Some(true)) => ("HDD", 2),
        (Some(7), _) => ("USB", 4),
        (Some(17), _) => ("NVMe", 8),
        (Some(11), _) => ("SATA", 6),
        (_, Some(false)) => ("SSD", 6),
        _ => return fallback,
    };
    MediaProfile {
        bus: label,
        workers: cpus.min(workers),
    }
}

pub(crate) fn root_capacity(path: &Path) -> Option<(u64, u64)> {
    if path.parent().is_some() {
        return None;
    }
    let mut root: Vec<_> = path.as_os_str().encode_wide().collect();
    if root.last() != Some(&(b'\\' as u16)) {
        root.push(b'\\' as u16);
    }
    root.push(0);
    let (mut total, mut free) = (0, 0);
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), null_mut(), &mut total, &mut free) };
    (ok != 0).then_some((total, free))
}
