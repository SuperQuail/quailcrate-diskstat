pub mod cleaner;
mod layout;
mod ops;
mod protocol;
pub mod scanner;
mod state;
pub mod vfs;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc, HeapFree};

type NotifyFn = unsafe extern "C" fn(*const u8, u32) -> i32;
static HOST: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());
const MAX_FRAME: usize = 4 << 20;

#[unsafe(no_mangle)]
pub extern "C" fn quailcrate_abi_version() -> u32 {
    2
}

#[unsafe(no_mangle)]
pub extern "C" fn quailcrate_bind_host(notify: Option<NotifyFn>) {
    HOST.store(
        notify.map_or(ptr::null_mut(), |f| f as *mut ()),
        Ordering::Release,
    );
}

fn notify(bytes: &[u8]) {
    let address = HOST.load(Ordering::Acquire);
    if !address.is_null() {
        let callback: NotifyFn = unsafe { std::mem::transmute(address) };
        unsafe {
            callback(bytes.as_ptr(), bytes.len() as u32);
        }
    }
}

/// # Safety
/// The host supplies readable request bytes and writable, distinct output slots.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quailcrate_invoke(
    request: *const u8,
    length: u32,
    response: *mut *mut u8,
    response_length: *mut u32,
) -> i32 {
    if response.is_null() || response_length.is_null() {
        return -1;
    }
    unsafe {
        *response = ptr::null_mut();
        *response_length = 0;
    }
    if request.is_null() || length as usize > MAX_FRAME {
        return -1;
    }
    let input = unsafe { std::slice::from_raw_parts(request, length as usize) };
    let payload = catch_unwind(AssertUnwindSafe(|| state::dispatch(input)))
        .unwrap_or_else(|_| protocol::error("", "internal_panic", "Native plugin panicked"));
    if payload.len() > MAX_FRAME {
        return -1;
    }
    unsafe {
        let buffer = HeapAlloc(GetProcessHeap(), 0, payload.len().max(1)).cast::<u8>();
        if buffer.is_null() {
            return -1;
        }
        ptr::copy_nonoverlapping(payload.as_ptr(), buffer, payload.len());
        *response = buffer;
        *response_length = payload.len() as u32;
    }
    0
}

/// # Safety
/// Pass each successful invocation's buffer exactly once, or pass null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quailcrate_free(response: *mut u8) {
    if !response.is_null() {
        unsafe {
            HeapFree(GetProcessHeap(), 0, response.cast());
        }
    }
}
