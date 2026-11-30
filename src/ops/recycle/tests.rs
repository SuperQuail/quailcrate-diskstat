use super::*;
use crate::{
    cleaner,
    scanner::{ScanProgress, scan},
};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Keep the shell integration tests confined to fresh directories owned by this process.
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "quailcrate-recycle-test-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn cache(&self) -> PathBuf {
        let path = self.0.join("isolated-cache");
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("CACHEDIR.TAG"),
            b"Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        fs::write(path.join("isolated.bin"), vec![0; 16384]).unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(3 * 3600);
        for file in ["CACHEDIR.TAG", "isolated.bin"] {
            fs::File::options()
                .write(true)
                .open(path.join(file))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        path
    }
    fn scan(&self) -> Snapshot {
        scan(&self.0, true, &ScanProgress::default()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn system32_is_rejected_before_scheduling_shell_work() {
    let item = TrashRequest {
        node_id: None,
        path: r"C:\Windows\System32".into(),
        mode: CleanMode::RemoveDir,
        expect_bytes: 0,
    };
    assert!(validate_shape(&[item]).is_err());
}

#[test]
fn permanent_deletion_preserves_files_created_after_scan() {
    let fixture = Fixture::new();
    let parent = fixture.0.join("project");
    fs::create_dir(&parent).unwrap();
    let original = parent.join("original");
    fs::write(&original, b"x").unwrap();
    let tree = fixture.scan();
    let report = cleaner::analyze(&tree);
    let id = tree.find_path(&parent).unwrap();
    let fresh = parent.join("fresh.vhdx");
    fs::write(&fresh, b"x").unwrap();
    let request = TrashRequest {
        path: parent.clone(),
        node_id: Some(id),
        mode: CleanMode::RemoveDir,
        expect_bytes: tree.get(id).unwrap().alloc_size,
    };
    let outcome = trash_batch(&tree, &report, &[request], &CancelToken::new(), true).unwrap();
    assert!(gone(&original));
    assert!(parent.is_dir() && fresh.is_file());
    assert_eq!(outcome.removed, [tree.find_path(&original).unwrap()]);
    assert_eq!(outcome.skipped_count, 1);
}

#[test]
fn selections_bind_the_path_bytes_and_mode_to_the_scanned_node() {
    let fixture = Fixture::new();
    let cache = fixture.cache();
    let tree = fixture.scan();
    let report = cleaner::analyze(&tree);
    let id = tree.find_path(&cache).unwrap();
    let bytes = report.policy(id).unwrap().bytes;
    let mut request = TrashRequest {
        path: cache.clone(),
        node_id: None,
        mode: CleanMode::EmptyChildren,
        expect_bytes: bytes,
    };
    let stopped = CancelToken::new();
    stopped.cancel();
    for permanent in [false, true] {
        assert!(
            trash_batch(
                &tree,
                &report,
                std::slice::from_ref(&request),
                &stopped,
                permanent
            )
            .is_err()
        );
    }
    assert!(cache.join("isolated.bin").is_file());
    assert!(
        selections(
            &tree,
            &report,
            std::slice::from_ref(&request),
            &CancelToken::new()
        )
        .is_ok()
    );
    request.mode = CleanMode::RemoveDir;
    assert!(
        selections(
            &tree,
            &report,
            std::slice::from_ref(&request),
            &CancelToken::new()
        )
        .is_err()
    );
    request.mode = CleanMode::EmptyChildren;
    request.expect_bytes = bytes + 1;
    assert!(
        selections(
            &tree,
            &report,
            std::slice::from_ref(&request),
            &CancelToken::new()
        )
        .is_err()
    );
    request.expect_bytes = bytes;
    request.node_id = Some(id);
    request.path = cache.join("isolated.bin");
    assert!(selections(&tree, &report, &[request], &CancelToken::new()).is_err());
}

#[test]
fn empty_children_uses_one_recycle_transaction_and_preserves_new_entries_and_shell() {
    let fixture = Fixture::new();
    let cache = fixture.cache();
    let locked_path = cache.join("in-use.bin");
    fs::write(&locked_path, vec![1; 8192]).unwrap();
    let mut tree = fixture.scan();
    let report = cleaner::analyze(&tree);
    let parent = tree.find_path(&cache).unwrap();
    let policy = report.policy(parent).expect("CACHEDIR.TAG cache rule");
    let before = tree.get(0).unwrap().alloc_size;
    assert!(before >= 16384);
    let locked_bytes = tree
        .get(tree.find_path(&locked_path).unwrap())
        .unwrap()
        .alloc_size;
    let _locked = fs::File::options()
        .read(true)
        .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
        .open(&locked_path)
        .unwrap();
    fs::write(cache.join("new-after-scan"), b"preserve").unwrap();
    let items = [TrashRequest {
        node_id: Some(parent),
        path: cache.clone(),
        mode: CleanMode::EmptyChildren,
        expect_bytes: policy.bytes,
    }];
    let outcome = trash_batch(&tree, &report, &items, &CancelToken::new(), false).unwrap();
    assert_eq!(
        (
            outcome.removed.len(),
            outcome.skipped_count + outcome.failed_count
        ),
        (2, 2),
        "shell after operation: {:?}",
        fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>()
    );
    assert!(outcome.skipped_count >= 1);
    assert_eq!(outcome.not_attempted_count, 0);
    assert!(cache.is_dir());
    assert!(cache.join("new-after-scan").is_file());
    assert!(locked_path.is_file());
    assert!(gone(&cache.join("isolated.bin")));
    assert_eq!(
        tree.remove_many(&outcome.removed).unwrap(),
        before - locked_bytes
    );
    assert_eq!(tree.get(parent).unwrap().subtree_files, 1);
    assert_eq!(tree.get(0).unwrap().alloc_size, locked_bytes);
}

#[test]
fn permanent_deletion_unlinks_a_directory_and_preserves_new_cache_children() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let fixture = Fixture::new();
    let cache = fixture.cache();
    let folder = cache.join("nested");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("payload.bin");
    fs::write(&file, vec![1; 8192]).unwrap();
    let witness = fixture.0.join("surviving-link.bin");
    fs::hard_link(&file, &witness).unwrap();
    let tree = fixture.scan();
    let report = cleaner::analyze(&tree);
    let id = tree.find_path(&cache).unwrap();
    let request = TrashRequest {
        path: cache.clone(),
        node_id: Some(id),
        mode: CleanMode::EmptyChildren,
        expect_bytes: report.policy(id).unwrap().bytes,
    };
    let new_child = cache.join("added-after-scan");
    fs::write(&new_child, b"keep").unwrap();
    let outcome = trash_batch(&tree, &report, &[request], &CancelToken::new(), true).unwrap();
    assert_eq!((outcome.removed.len(), outcome.skipped_count), (3, 1));
    assert!(cache.is_dir() && new_child.is_file() && gone(&folder));
    // Moving the directory into the Recycle Bin would leave both hard links alive.
    let surviving_file = fs::File::open(witness).unwrap();
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    assert_ne!(
        unsafe { GetFileInformationByHandle(surviving_file.as_raw_handle(), &mut info) },
        0
    );
    assert_eq!(info.nNumberOfLinks, 1);
}

#[test]
fn partial_permanent_directory_deletion_reports_actual_removals() {
    let fixture = Fixture::new();
    let folder = fixture.0.join("project");
    fs::create_dir(&folder).unwrap();
    let mut files = Vec::new();
    for n in 0..8 {
        let file = folder.join(format!("{n}.bin"));
        fs::write(&file, vec![0; 8192]).unwrap();
        files.push(file);
    }
    let tree = fixture.scan();
    let report = cleaner::analyze(&tree);
    let id = tree.find_path(&folder).unwrap();
    let _locked = fs::File::options()
        .read(true)
        .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
        .open(&files[4])
        .unwrap();
    let request = TrashRequest {
        path: folder.clone(),
        node_id: Some(id),
        mode: CleanMode::RemoveDir,
        expect_bytes: tree.get(id).unwrap().alloc_size,
    };
    let outcome = trash_batch(&tree, &report, &[request], &CancelToken::new(), true).unwrap();
    assert!(folder.is_dir() && files[4].is_file());
    assert_eq!(outcome.skipped_count + outcome.failed_count, 1);
    for file in files {
        let child = tree.find_path(&file).unwrap();
        assert_eq!(outcome.removed.contains(&child), gone(&file), "{file:?}");
    }
}

#[test]
fn rejected_item_does_not_cancel_later_deletions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("quailcrate-cleanup-retry-regression");
    fs::create_dir(&root).unwrap();
    let files = ["before.bin", "changed.bin", "after.bin"].map(|name| root.join(name));
    struct TestFiles<'a> {
        root: &'a Path,
        files: &'a [PathBuf],
    }
    impl Drop for TestFiles<'_> {
        fn drop(&mut self) {
            for file in self.files {
                let _ = fs::remove_file(file);
            }
            let _ = fs::remove_dir(self.root);
        }
    }
    let _fixture = TestFiles {
        root: &root,
        files: &files,
    };
    for file in &files {
        fs::write(file, b"original").unwrap();
    }

    let tree = scan(&root, true, &ScanProgress::default()).unwrap();
    let report = cleaner::analyze(&tree);
    let cancel = CancelToken::new();
    let progress = Arc::new(CleanupProgress::default());
    let candidates: Vec<_> = files
        .iter()
        .map(|path| {
            let id = tree.find_path(path).unwrap();
            Candidate {
                id,
                path: path.clone(),
                identity: Identity::from_tree(&tree, id).unwrap(),
            }
        })
        .collect();
    let mut batch = Batch {
        tree: &tree,
        report: &report,
        cancel: &cancel,
        progress: &progress,
        now: 0,
        ancestors: AncestorCache::default(),
        queued: Vec::new(),
        result: BatchResult::default(),
    };
    let before = candidates[0].id;
    let after = candidates[2].id;
    // The file changes after preflight but before deletion verifies its handle.
    fs::write(&files[1], b"modified after preflight").unwrap();
    batch.execute(candidates, true);

    assert!(gone(&files[0]));
    assert_eq!(fs::read(&files[1]).unwrap(), b"modified after preflight");
    assert!(gone(&files[2]));
    assert_eq!(batch.result.removed, [before, after]);
    assert_eq!(batch.result.skipped_count, 1);
    assert_eq!(batch.result.failed_count, 0);
    assert_eq!(batch.result.not_attempted_count, 0);
    let issue = batch.result.first_issue.unwrap();
    assert_eq!(issue.path.as_deref(), Some(files[1].as_path()));
    assert_eq!(issue.reason, "changed");
}

#[test]
fn recycle_non_empty_nested_directories_succeeds_without_mtime_abort() {
    let fixture = Fixture::new();
    let cache = fixture.cache();
    for dir_idx in 0..5 {
        let sub = cache.join(format!("sub-{dir_idx}"));
        fs::create_dir(&sub).unwrap();
        for file_idx in 0..8 {
            let f = sub.join(format!("f-{file_idx}.tmp"));
            fs::write(&f, vec![dir_idx as u8; 4096]).unwrap();
        }
    }
    let tree = fixture.scan();
    let report = cleaner::analyze(&tree);
    let id = tree.find_path(&cache).unwrap();
    let request = TrashRequest {
        path: cache.clone(),
        node_id: Some(id),
        mode: CleanMode::EmptyChildren,
        expect_bytes: report.policy(id).unwrap().bytes,
    };
    let outcome = trash_batch(&tree, &report, &[request], &CancelToken::new(), false).unwrap();
    assert_eq!(outcome.removed.len(), 7);
    assert_eq!(outcome.skipped_count, 0);
    assert_eq!(outcome.failed_count, 0);
    assert_eq!(outcome.not_attempted_count, 0);
    assert!(cache.is_dir());
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
}

#[test]
fn parallel_permanent_delete_removes_large_nested_tree_quickly() {
    let fixture = Fixture::new();
    let root = fixture.0.join("many-temp");
    fs::create_dir(&root).unwrap();
    for d in 0..20 {
        let sub = root.join(format!("dir-{d:02}"));
        fs::create_dir(&sub).unwrap();
        for f in 0..40 {
            fs::write(sub.join(format!("item-{f:02}.tmp")), b"temp-payload").unwrap();
        }
    }
    let tree = fixture.scan();
    let report = cleaner::analyze(&tree);
    let id = tree.find_path(&root).unwrap();
    let request = TrashRequest {
        path: root.clone(),
        node_id: Some(id),
        mode: CleanMode::RemoveDir,
        expect_bytes: tree.get(id).unwrap().alloc_size,
    };
    let start = std::time::Instant::now();
    let outcome = trash_batch(&tree, &report, &[request], &CancelToken::new(), true).unwrap();
    let elapsed = start.elapsed();
    assert!(gone(&root), "root directory should be completely removed");
    assert_eq!(outcome.removed, [id]);
    assert_eq!(outcome.failed_count, 0);
    assert_eq!(outcome.skipped_count, 0);
    assert!(
        elapsed.as_secs() < 5,
        "800 nested files permanent delete took too long: {elapsed:?}"
    );
}

#[test]
fn rejected_recycle_item_does_not_cancel_later_deletions() {
    let fixture = Fixture::new();
    let files = ["r-before.bin", "r-changed.bin", "r-after.bin"].map(|n| fixture.0.join(n));
    for file in &files {
        fs::write(file, b"original").unwrap();
    }
    let tree = fixture.scan();
    let report = cleaner::analyze(&tree);
    let cancel = CancelToken::new();
    let progress = Arc::new(CleanupProgress::default());
    let candidates: Vec<_> = files
        .iter()
        .map(|path| {
            let id = tree.find_path(path).unwrap();
            Candidate {
                id,
                path: path.clone(),
                identity: Identity::from_tree(&tree, id).unwrap(),
            }
        })
        .collect();
    let mut batch = Batch {
        tree: &tree,
        report: &report,
        cancel: &cancel,
        progress: &progress,
        now: 0,
        ancestors: AncestorCache::default(),
        queued: Vec::new(),
        result: BatchResult::default(),
    };
    let before = candidates[0].id;
    let after = candidates[2].id;
    fs::write(&files[1], b"modified before recycle").unwrap();
    batch.execute(candidates, false);

    assert!(gone(&files[0]));
    assert_eq!(fs::read(&files[1]).unwrap(), b"modified before recycle");
    assert!(gone(&files[2]));
    assert_eq!(batch.result.removed, [before, after]);
    assert_eq!(batch.result.skipped_count, 1);
    assert_eq!(batch.result.failed_count, 0);
    assert_eq!(batch.result.not_attempted_count, 0);
}

#[test]
fn batch_pruning_handles_overlaps_and_only_promotes_a_surviving_hardlink() {
    let fixture = Fixture::new();
    let folder = fixture.0.join("one");
    fs::create_dir(&folder).unwrap();
    let one = folder.join("a");
    let two = fixture.0.join("b");
    let keep = fixture.0.join("c");
    fs::write(&one, vec![1; 8192]).unwrap();
    fs::hard_link(&one, &two).unwrap();
    fs::hard_link(&one, &keep).unwrap();
    let mut tree = fixture.scan();
    let a = tree.find_path(&one).unwrap();
    let b = tree.find_path(&two).unwrap();
    let dir = tree.find_path(&folder).unwrap();
    let c = tree.find_path(&keep).unwrap();
    let bytes = tree.get(0).unwrap().alloc_size;
    assert!(tree.remove_many(&[a, b, 0]).is_err());
    assert_eq!(tree.get(0).unwrap().subtree_files, 3);
    assert_eq!(tree.remove_many(&[a, b, dir, dir]).unwrap(), 0);
    assert_eq!(tree.get(0).unwrap().subtree_files, 1);
    assert_eq!(tree.get(c).unwrap().alloc_size, bytes);
    assert_eq!(tree.remove_many(&[c]).unwrap(), bytes);
}
