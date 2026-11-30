mod filter;
pub mod media_probe;
mod nt_enum;

pub(crate) use nt_enum::hardlink_metadata;

use crate::vfs::{FileNode, NodeFlags, Shard, Snapshot};
use crossbeam_deque::{Injector, Steal, Stealer, Worker};
use parking_lot::Mutex;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, Prefix};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};

#[derive(Default)]
struct Cancellation {
    stopped: AtomicBool,
    threads: Mutex<Vec<OwnedHandle>>,
}

#[derive(Default, Clone)]
pub struct CancelToken(Arc<Cancellation>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.stopped.store(true, Ordering::Release);
        for h in self.0.threads.lock().iter() {
            unsafe {
                CancelSynchronousIo(h.as_raw_handle());
            }
        }
    }
    pub fn cancelled(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }
    fn check(&self) -> io::Result<()> {
        if self.cancelled() {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
        }
    }
    fn register(&self) -> ThreadRegistration<'_> {
        let mut dup = null_mut();
        let proc = unsafe { GetCurrentProcess() };
        if unsafe {
            DuplicateHandle(
                proc,
                GetCurrentThread(),
                proc,
                &mut dup,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        } != 0
        {
            self.0
                .threads
                .lock()
                .push(unsafe { OwnedHandle::from_raw_handle(dup) });
        }
        ThreadRegistration(self, dup as usize)
    }
}

struct ThreadRegistration<'a>(&'a CancelToken, usize);
impl Drop for ThreadRegistration<'_> {
    fn drop(&mut self) {
        self.0
            .0
            .threads
            .lock()
            .retain(|h| h.as_raw_handle() as usize != self.1);
        if thread::panicking() {
            self.0.cancel();
        }
    }
}

#[derive(Default)]
pub struct ScanProgress {
    pub token: CancelToken,
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub alloc: AtomicU64,
    pub hint: Mutex<String>,
}

impl ScanProgress {
    pub fn counts(&self) -> (u64, u64, u64) {
        (
            self.files.load(Ordering::Relaxed),
            self.dirs.load(Ordering::Relaxed),
            self.alloc.load(Ordering::Relaxed),
        )
    }
    pub fn cancel(&self) {
        self.token.cancel();
    }
    pub fn cancelled(&self) -> bool {
        self.token.cancelled()
    }
}

struct Job {
    shard: usize,
    index: u32,
    path: Vec<u16>,
}

struct Pool<'a> {
    initial: Injector<Job>,
    stealers: Vec<Stealer<Job>>,
    in_flight: AtomicUsize,
    failed: AtomicBool,
    cancel: &'a CancelToken,
    progress: &'a ScanProgress,
}

impl Pool<'_> {
    fn take(&self, me: usize, local: &Worker<Job>) -> Option<Job> {
        local
            .pop()
            .or_else(|| self.initial.steal().success())
            .or_else(|| {
                (1..self.stealers.len()).find_map(|offset| {
                    let worker = &self.stealers[(me + offset) % self.stealers.len()];
                    match worker.steal() {
                        Steal::Success(job) => Some(job),
                        _ => None,
                    }
                })
            })
    }

    fn run(&self, index: usize, queue: Worker<Job>, mut shard: Shard) -> io::Result<Shard> {
        let _registration = self.cancel.register();
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
        let mut buffer = nt_enum::Buffer::new();
        let mut prefix = Vec::new();
        let mut name = String::new();
        let mut counts = [0u64; 3];
        let flush = |counts: &mut [u64; 3]| {
            self.progress.files.fetch_add(counts[0], Ordering::Relaxed);
            self.progress.dirs.fetch_add(counts[1], Ordering::Relaxed);
            self.progress.alloc.fetch_add(counts[2], Ordering::Relaxed);
            *counts = [0; 3];
        };
        let mut next_hint = Instant::now();
        while !self.cancel.cancelled()
            && !self.failed.load(Ordering::Acquire)
            && self.in_flight.load(Ordering::Acquire) > 0
        {
            let Some(mut job) = self.take(index, &queue) else {
                thread::park_timeout(Duration::from_micros(150));
                continue;
            };
            prefix.clear();
            prefix.extend_from_slice(&job.path[..job.path.len() - 1]);
            if Instant::now() >= next_hint {
                *self.progress.hint.lock() = String::from_utf16_lossy(&prefix);
                next_hint = Instant::now() + Duration::from_millis(250);
            }
            if prefix.last() != Some(&92) {
                prefix.push(92);
            }
            let result = nt_enum::enumerate(&mut job.path, &mut buffer, self.cancel, |entry| {
                let (flags, descend, opaque) = filter::classify(entry.attrs, entry.tag);
                let mut node = FileNode::new(flags);
                node.parent = job.index;
                node.parent_shard = job.shard as u16;
                node.mtime_unix = entry.mtime;
                let id = shard.nodes.len() as u32;
                name.clear();
                let mut lossy = false;
                name.extend(char::decode_utf16(entry.name.iter().copied()).map(|c| {
                    c.unwrap_or_else(|_| {
                        lossy = true;
                        char::REPLACEMENT_CHARACTER
                    })
                }));
                if lossy {
                    shard.originals.insert(id, OsString::from_wide(entry.name));
                }
                (node.name_ref, node.name_len) = shard.names.put(&name);
                if node.is_dir() {
                    counts[1] += 1;
                } else {
                    counts[0] += 1;
                    node.logical_size = entry.logical;
                    node.alloc_size = if opaque { 0 } else { entry.alloc };
                    counts[2] += node.alloc_size;
                }
                shard.nodes.push(node);
                shard.identities.push(if opaque { 0 } else { entry.id });
                if descend {
                    let mut path = Vec::with_capacity(prefix.len() + entry.name.len() + 1);
                    path.extend_from_slice(&prefix);
                    path.extend_from_slice(entry.name);
                    path.push(0);
                    self.in_flight.fetch_add(1, Ordering::Relaxed);
                    queue.push(Job {
                        shard: index,
                        index: id,
                        path,
                    });
                }
                if counts[0] + counts[1] == 256 {
                    flush(&mut counts);
                }
            });
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            if let Err(err) = result {
                if self.cancel.cancelled() {
                    break;
                }
                if job.index == 0 && job.shard == 0 {
                    self.failed.store(true, Ordering::Release);
                    return Err(err);
                }
                shard.denied.push((job.shard, job.index));
            }
        }
        flush(&mut counts);
        Ok(shard)
    }
}

pub(crate) fn validate_root(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(_,_) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(_,_)))
        || path.components().any(|p| matches!(p, Component::ParentDir))
        || path.as_os_str().encode_wide().any(|c| c == 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an absolute drive or network folder path",
        ));
    }
    if path.as_os_str().encode_wide().count() >= 32767 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Folder path exceeds the Windows path limit",
        ));
    }
    Ok(())
}

pub fn scan(path: &Path, dedup: bool, progress: &ScanProgress) -> io::Result<Snapshot> {
    let cancel = &progress.token;
    let _registration = cancel.register();
    cancel.check()?;
    validate_root(path)?;
    let path = std::path::absolute(path)?;
    let workers = media_probe::profile(&path).workers;
    cancel.check()?;
    let queues: Vec<_> = (0..workers).map(|_| Worker::new_lifo()).collect();
    let pool = Pool {
        initial: Injector::new(),
        stealers: queues.iter().map(Worker::stealer).collect(),
        in_flight: AtomicUsize::new(1),
        failed: AtomicBool::new(false),
        cancel,
        progress,
    };
    pool.initial.push(Job {
        shard: 0,
        index: 0,
        path: nt_enum::wide(&path),
    });
    let shards = thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for (i, queue) in queues.into_iter().enumerate() {
            let mut shard = Shard::default();
            if i == 0 {
                let mut root = FileNode::new(NodeFlags::IS_DIR);
                let display = path.to_string_lossy();
                let label = if display.len() <= u16::MAX as usize {
                    &*display
                } else {
                    path.file_name().and_then(|s| s.to_str()).unwrap_or("…")
                };
                (root.name_ref, root.name_len) = shard.names.put(label);
                shard.nodes.push(root);
                shard.identities.push(0);
            }
            let pool = &pool;
            handles.push(scope.spawn(move || pool.run(i, queue, shard)));
        }
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .map_err(|_| io::Error::other("scan worker panicked"))?
            })
            .collect::<io::Result<Vec<_>>>()
    })?;
    cancel.check()?;
    let mut snapshot = Snapshot::merge(&path, shards, dedup, || cancel.cancelled())?;
    if let Some((total, free)) = media_probe::root_capacity(&path) {
        snapshot.volume(total, free);
    }
    Ok(snapshot)
}
