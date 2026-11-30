use diskstat::scanner::{ScanProgress, scan};
use diskstat::vfs::NodeFlags;
use std::fs;
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
};
use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "diskstat-scan-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn analyze(path: &Path) -> diskstat::vfs::Snapshot {
    scan(path, true, &ScanProgress::default()).unwrap()
}

fn junction(link: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir(link)?;
    let display: Vec<u16> = target.as_os_str().encode_wide().collect();
    let mut native: Vec<u16> = r"\??\".encode_utf16().collect();
    native.extend(&display);
    let native_len = native.len() as u16 * 2;
    let display_len = display.len() as u16 * 2;
    let mut data = Vec::new();
    data.extend_from_slice(&0xA0000003u32.to_le_bytes());
    for v in [
        native_len + display_len + 12,
        0,
        0,
        native_len,
        native_len + 2,
        display_len,
    ] {
        data.extend_from_slice(&v.to_le_bytes());
    }
    for v in native.into_iter().chain([0]).chain(display).chain([0]) {
        data.extend_from_slice(&v.to_le_bytes());
    }
    let h = fs::OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(link)?;
    let mut returned = 0;
    if unsafe {
        DeviceIoControl(
            h.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast(),
            data.len() as u32,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[test]
fn junction_to_parent_is_a_leaf() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("child")).unwrap();
    let link = root.0.join("child").join("again");
    junction(&link, &root.0).unwrap();
    let tree = analyze(&root.0);
    let folder = tree.children(0).next().unwrap();
    let loop_id = tree.children(folder).next().unwrap();
    assert!(
        tree.get(loop_id)
            .unwrap()
            .flags
            .contains(NodeFlags::IS_REPARSE)
    );
    assert_eq!(tree.child_count(loop_id), 0);
    assert_eq!(tree.get(0).unwrap().subtree_dirs, 2);
    fs::remove_dir(link).unwrap();
}

#[test]
fn five_hardlinks_charge_a_single_ten_mib_allocation() {
    let root = Fixture::new();
    let original = root.0.join("base.bin");
    let mut file = fs::File::create(&original).unwrap();
    let data = vec![0x51; 1024 * 1024];
    for _ in 0..10 {
        file.write_all(&data).unwrap();
    }
    drop(file);
    for i in 1..5 {
        fs::hard_link(&original, root.0.join(format!("alias{i}.BIN"))).unwrap();
    }
    let mut tree = analyze(&root.0);
    let n = tree.get(0).unwrap();
    assert_eq!(
        (n.subtree_files, n.logical_size, n.alloc_size),
        (5, 50 << 20, 10 << 20)
    );
    assert_eq!(tree.extensions()[0].count, 1);
    let owner = tree
        .children(0)
        .find(|&id| tree.get(id).unwrap().alloc_size > 0)
        .unwrap();
    tree.remove(owner).unwrap();
    assert_eq!(tree.get(0).unwrap().alloc_size, 10 << 20);
    assert_eq!(tree.get(0).unwrap().subtree_files, 4);
    assert_eq!(tree.extensions()[0].alloc, 10 << 20);
    assert_eq!(
        scan(&root.0, false, &ScanProgress::default())
            .unwrap()
            .get(0)
            .unwrap()
            .alloc_size,
        50 << 20
    );
}

#[test]
fn rescan_reconciles_external_hardlinks_and_preserves_other_ids() {
    let root = Fixture::new();
    let folder = root.0.join("sub");
    fs::create_dir(&folder).unwrap();
    let original = root.0.join("original.bin");
    fs::write(&original, vec![42; 16384]).unwrap();
    let mut before = analyze(&root.0);
    let target = before
        .children(0)
        .find(|&id| before.get(id).unwrap().is_dir())
        .unwrap();
    let outside = before
        .children(0)
        .find(|&id| !before.get(id).unwrap().is_dir())
        .unwrap();
    let alias = folder.join("alias.log");
    fs::hard_link(&original, &alias).unwrap();
    fs::write(folder.join("new.mp4"), vec![7; 8192]).unwrap();
    for size in [32768, 4096] {
        fs::write(&alias, vec![3; size]).unwrap();
        before.replace(target, analyze(&folder)).unwrap();
        let full = analyze(&root.0);
        let full_original = full
            .children(0)
            .find(|&id| full.name(id) == "original.bin")
            .unwrap();
        assert_eq!(before.path(outside).unwrap(), original);
        assert_eq!(before.get(outside).unwrap().logical_size, size as u64);
        assert_eq!(full.get(full_original).unwrap().logical_size, size as u64);
        assert_eq!(before.get(target).unwrap().subtree_files, 2);
        assert_eq!(
            before.get(0).unwrap().alloc_size,
            full.get(0).unwrap().alloc_size
        );
    }
    before.remove(target).unwrap();
    assert_eq!((before.child_count(0), before.extensions().len()), (1, 1));
    assert_eq!(
        before.get(0).unwrap().alloc_size,
        before.get(outside).unwrap().alloc_size
    );
}

fn cancel_system_volume_scan() -> Duration {
    let token = ScanProgress::default();
    std::thread::scope(|s| {
        let h = s.spawn(|| scan(Path::new(r"C:\"), true, &token));
        std::thread::sleep(Duration::from_millis(100));
        let since = Instant::now();
        token.cancel();
        assert!(matches!(h.join().unwrap(), Err(e) if e.kind() == io::ErrorKind::Interrupted));
        since.elapsed()
    })
}

#[test]
fn system_volume_scan_joins_cancelled_workers() {
    cancel_system_volume_scan();
}

#[test]
#[ignore = "system volume cancellation timing depends on machine and disk load"]
fn system_volume_scan_cancellation_budget() {
    let elapsed = cancel_system_volume_scan();
    assert!(
        elapsed <= Duration::from_millis(50),
        "cancellation took {elapsed:?}"
    );
}

fn measure_disk() -> (&'static str, u32, Duration, usize) {
    use diskstat::scanner::media_probe;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let path =
        PathBuf::from(std::env::var_os("DISKSTAT_BENCH_ROOT").expect("set DISKSTAT_BENCH_ROOT"));
    let bus = media_probe::profile(&path).bus;
    let started = Instant::now();
    let tree = analyze(&path);
    let elapsed = started.elapsed();
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut memory: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    memory.cb = size;
    assert_ne!(
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, size) },
        0
    );
    let files = tree.get(0).unwrap().subtree_files;
    eprintln!(
        "{bus}, {files} files in {elapsed:?}, peak working set {} bytes",
        memory.PeakWorkingSetSize
    );
    (bus, files, elapsed, memory.PeakWorkingSetSize)
}

#[test]
#[ignore = "measures a local directory supplied in DISKSTAT_BENCH_ROOT"]
fn measure_local_scan() {
    measure_disk();
}

#[test]
#[ignore = "requires an existing 500,000-file NVMe fixture in DISKSTAT_BENCH_ROOT and a release build"]
fn nvme_scan_budget() {
    let (bus, files, elapsed, peak) = measure_disk();
    assert_eq!(bus, "NVMe");
    assert_eq!(files, 500_000);
    assert!(elapsed < Duration::from_millis(2500));
    assert!(peak < 80 * 1024 * 1024);
}
