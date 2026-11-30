use super::*;
use crate::vfs::{FileNode, Shard};
use std::path::Path;

const NOW: i64 = 1_800_000_000;
struct Fixture {
    shard: Shard,
    ids: FxHashMap<String, u32>,
    root: &'static str,
}
impl Fixture {
    fn new(root: &'static str) -> Self {
        let mut shard = Shard::default();
        let mut n = FileNode::new(NodeFlags::IS_DIR);
        (n.name_ref, n.name_len) = shard.names.put(root);
        shard.nodes.push(n);
        shard.identities.push(0);
        Self {
            shard,
            ids: FxHashMap::default(),
            root,
        }
    }
    fn add(&mut self, path: &str, dir: bool, bytes: u64, age: i64) -> u32 {
        if path.is_empty() {
            return 0;
        }
        if let Some(&id) = self.ids.get(path) {
            return id;
        }
        let (parent, name) = path.rsplit_once('\\').unwrap_or(("", path));
        let parent = self.add(parent, true, 0, 90 * 86400);
        let mut n = FileNode::new(if dir {
            NodeFlags::IS_DIR
        } else {
            NodeFlags::empty()
        });
        n.parent = parent;
        n.mtime_unix = (NOW - age) * 10_000_000;
        n.alloc_size = bytes;
        n.logical_size = bytes;
        (n.name_ref, n.name_len) = self.shard.names.put(name);
        let id = self.shard.nodes.len() as u32;
        self.shard.nodes.push(n);
        self.shard.identities.push(id as u64);
        self.ids.insert(path.into(), id);
        id
    }
    fn scan(self) -> Snapshot {
        Snapshot::merge(Path::new(self.root), vec![self.shard], true, || false).unwrap()
    }
}

#[test]
fn steam_manifests_project_fingerprints_and_subtree_ownership() {
    let mut f = Fixture::new(r"E:\");
    for (path, bytes) in [
        (r"Games\SteamApps\appmanifest_100.acf", 2),
        (r"Games\SteamApps\shadercache\100\x", 100),
        (r"Games\SteamApps\shadercache\999\z", 200),
        (r"repo\Cargo.toml", 3),
        (r"repo\target\debug\x", 1000),
        (r"repo\target\debug\package.json", 1),
        (r"repo\target\debug\node_modules\y", 11),
        (r"business\target\debug\x", 90),
        (r"work\package.json", 1),
        (r"work\node_modules\deps\package.json", 1),
        (r"work\node_modules\deps\node_modules\x", 10),
    ] {
        f.add(path, false, bytes, 90 * 86400);
    }
    let r = analyze_with(
        &f.scan(),
        &Anchors::capture(),
        &RunningProcesses::default(),
        NOW,
    );
    assert_eq!(
        r.smart_clean
            .safe_groups
            .iter()
            .find(|g| g.id == "steam.shader.active")
            .unwrap()
            .total_bytes,
        100
    );
    assert_eq!(
        r.smart_clean
            .safe_groups
            .iter()
            .find(|g| g.id == "steam.shader.orphan")
            .unwrap()
            .total_bytes,
        200
    );
    assert_eq!(r.dev_caches.len(), 2);
    assert_eq!(r.dev_caches[0].bytes, 1012);
    assert_eq!(r.dev_caches[0].age_days, 90);
    assert_eq!(r.panorama.review_clean_bytes, 1023);
    assert_eq!(r.panorama.safe_clean_bytes, 300);
}

#[test]
fn wechat_message_store_and_locked_descendants() {
    let mut f = Fixture::new(r"E:\moved");
    let chat = f.add(r"accounts\wxid_1\Msg\ChatMsg.db", false, 80, 5000);
    let _ = f.add(r"accounts\wxid_1\FileStorage\Cache\x", false, 100, 5000);
    let disk = f.add(r"other\docker\ext4.vhdx", false, 999, 86400);
    let parent = f.ids[r"other"];
    let r = analyze_with(
        &f.scan(),
        &Anchors::capture(),
        &RunningProcesses::default(),
        NOW,
    );
    assert!(r.is_protected(chat) && r.is_protected(disk) && r.is_protected(parent));
    assert_eq!(r.smart_clean.safe_groups[0].id, "wechat.cache");
    assert_eq!(r.smart_clean.safe_groups[0].total_bytes, 100);
    assert_eq!(r.large_files[0].tag, Some("Docker"));
    assert!(r.large_files[0].protected);
}

#[test]
fn cooldown_excludes_hot_files_and_hot_grandchildren() {
    let mut f = Fixture::new(r"E:\");
    let hot = f.add(r"tmp\hot", false, 100, 5);
    f.add(r"tmp\old", false, 80, 10800);
    f.add(r"tmp\busy\new", false, 500, 10);
    f.add(r"tmp\busy\old", false, 900, 9999);
    f.add(r"tmp\idle\old", false, 30, 9999);
    let root = f.ids["tmp"];
    let busy = f.ids[r"tmp\busy"];
    let mut anchors = Anchors::capture();
    anchors.temp.insert(r"e:\tmp".into());
    let r = analyze_with(&f.scan(), &anchors, &RunningProcesses::default(), NOW);
    assert_eq!(r.policy(root).unwrap().bytes, 110);
    assert!(!r.is_protected(root));
    assert!(r.is_protected(hot) && r.is_protected(busy));
    assert_eq!(r.panorama.safe_clean_bytes, 110);
    assert_eq!(r.panorama.safe_clean_bytes + r.panorama.normal_bytes, 1610);
}

#[test]
fn chromium_whitelist_excludes_sensitive_profile_data_and_core_os() {
    let mut f = Fixture::new(r"C:\");
    f.add(r"apps\browser\default\Preferences", false, 10, 10800);
    f.add(
        r"apps\browser\default\Cache\Cache_Data\data",
        false,
        90,
        10800,
    );
    let session = f.add(
        r"apps\browser\default\Local Storage\secret",
        false,
        60,
        10800,
    );
    f.add(r"Windows\system32\kernel.bin", false, 1000, 10800);
    f.add("pagefile.sys", false, 200, 10800);
    let mut anchors = Anchors::capture();
    anchors.local = r"c:\apps".into();
    let r = analyze_with(&f.scan(), &anchors, &RunningProcesses::default(), NOW);
    assert!(r.is_protected(session));
    assert_eq!(r.panorama.system_reserved_bytes, 1200);
    assert_eq!(r.panorama.safe_clean_bytes, 90);
    assert!(
        r.large_files
            .iter()
            .all(|f| f.name != "kernel.bin" && f.name != "pagefile.sys")
    );
    assert!(protect::is_protected_path(Path::new(
        r"C:\Windows\System32\drivers"
    )));
}

#[test]
#[ignore = "release timing fixture with one million file nodes"]
fn million_node_analysis_timing() {
    use std::time::{Duration, Instant};

    fn within_budget(label: &str, mut samples: Vec<Duration>, budget: Duration) -> bool {
        let first = samples[0];
        samples.sort_unstable();
        let count = samples.len();
        let p50 = samples[count.div_ceil(2) - 1];
        let p95 = samples[(count * 95).div_ceil(100) - 1];
        let max = samples[count - 1];
        let misses = samples.iter().filter(|&&elapsed| elapsed >= budget).count();
        println!(
            "{label}: n={count}, first={first:?}, p50={p50:?}, p95={p95:?}, max={max:?}, misses={misses} ({budget:?} limit)"
        );
        misses == 0
    }

    let mut passed = true;
    let executable = std::env::current_exe().unwrap();
    let executable_name = executable
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    for guarded in [false, true] {
        println!("guarded cache present: {guarded}");
        let mut f = Fixture::new(r"E:\bench");
        for d in 0..1000 {
            let directory = match (guarded, d) {
                (true, 0) => "steamapps".into(),
                (true, 1) => "depotcache".into(),
                _ => format!("project-{d}"),
            };
            let dir = f.add(&directory, true, 0, 86400);
            for i in 0..1000 {
                let mut n = FileNode::new(NodeFlags::empty());
                n.parent = dir;
                n.logical_size = 4096 * (i + 1);
                n.alloc_size = n.logical_size;
                n.mtime_unix = (NOW - 86400) * 10_000_000;
                let name = if guarded && d == 0 && i == 0 {
                    "appmanifest_100.acf".into()
                } else {
                    format!("data-{i}.bin")
                };
                (n.name_ref, n.name_len) = f.shard.names.put(&name);
                f.shard.nodes.push(n);
                f.shard.identities.push(0);
            }
        }
        let tree = f.scan();
        let mut enumeration = Vec::new();
        let mut analysis = Vec::new();
        for _ in 0..40 {
            let start = Instant::now();
            let production = analyze(&tree);
            analysis.push(start.elapsed());
            assert_eq!(production.large_files.len(), 200);
            assert_eq!(!production.guards.is_empty(), guarded);

            let start = Instant::now();
            let processes = RunningProcesses::capture();
            enumeration.push(start.elapsed());
            assert!(processes.any(&[&executable_name]));
            assert!(!processes.any(&["nonexistent-diskstat-benchmark-sentinel.exe"]));
        }
        passed &= within_budget(
            "real process enumeration",
            enumeration,
            Duration::from_millis(2),
        );
        passed &= within_budget(
            "production analyze, 1,001,001 nodes",
            analysis,
            Duration::from_millis(15),
        );
    }
    assert!(passed, "Release timing budget exceeded");
}

#[test]
fn steam_guard_suppresses_live_downloads_and_marks_logs() {
    let mut f = Fixture::new(r"F:\library");
    f.add(r"steamapps\common", true, 0, 86400);
    let recent = f.add(r"steamapps\downloading\active.bin", false, 400, 5);
    let depot = f.add(r"depotcache\pending", false, 50, 86400);
    f.add(r"logs\old", false, 75, 86400);
    f.add(r"steamapps\temp\stale", false, 90, 86400 * 80);
    let tree = f.scan();
    let r = analyze_with(
        &tree,
        &Anchors::capture(),
        &RunningProcesses::with_processes(&["Steam.EXE"]),
        NOW,
    );
    assert!(r.is_protected(recent) && r.is_protected(depot));
    assert!(
        r.smart_clean
            .safe_groups
            .iter()
            .find(|g| g.id == "steam.misc")
            .unwrap()
            .items[0]
            .app_running
    );
    assert_eq!(
        r.smart_clean
            .review_groups
            .iter()
            .find(|g| g.id == "steam.downloading")
            .unwrap()
            .total_bytes,
        90
    );
}

#[test]
fn cleanup_captures_processes_once_for_overlapping_guards_only() {
    let mut f = Fixture::new(r"F:\");
    let library = f.add("library", true, 0, 86400);
    f.add(r"library\steamapps\common", true, 0, 86400);
    let depot = f.add(r"library\depotcache", true, 0, 86400);
    let payload = f.add(r"library\depotcache\content", false, 8192, 86400);
    let unrelated = f.add(r"library\notes.txt", false, 4096, 86400);
    let second = f.add(r"second\depotcache", true, 0, 86400);
    f.add(r"second\depotcache\pending", false, 8192, 86400);
    f.add(r"second\steamapps\common", true, 0, 86400);
    let tree = f.scan();
    let report = analyze_with(
        &tree,
        &Anchors::capture(),
        &RunningProcesses::default(),
        NOW,
    );

    for (selected, expected) in [
        (vec![unrelated], vec![]),
        (vec![depot], vec![depot]),
        (vec![library], vec![depot]),
        (vec![payload], vec![depot]),
        (vec![unrelated, payload, second], vec![depot, second]),
    ] {
        let mut calls = 0;
        let blocked = report.blocked_guard_roots_with(&tree, selected.into_iter(), NOW, || {
            calls += 1;
            RunningProcesses::with_processes(&["steam.exe"])
        });
        assert_eq!(calls, usize::from(!expected.is_empty()));
        assert_eq!(blocked, expected.into_iter().collect());
    }
}

#[test]
fn cleanup_queries_steam_only_while_download_age_could_block_deletion() {
    let mut f = Fixture::new(r"F:\library");
    f.add(r"steamapps\common", true, 0, 86400);
    let download = f.add(r"steamapps\downloading", true, 0, 86400);
    f.add(r"steamapps\downloading\data", false, 8192, 86400);
    let tree = f.scan();
    let mut report = analyze_with(
        &tree,
        &Anchors::capture(),
        &RunningProcesses::default(),
        NOW,
    );
    let policy = report
        .guards
        .iter_mut()
        .find(|(id, _)| *id == download)
        .unwrap()
        .1;
    assert!(policy.conflict == Conflict::RecentDownload);
    for (latest, check) in [
        (NOW - 86_401, false),
        (NOW - 86_400, false),
        (NOW - 86_399, true),
        (NOW + 10, true),
        (0, true),
        (-1, true),
    ] {
        report.guards = vec![(download, Policy { latest, ..policy })];
        let mut calls = 0;
        let blocked =
            report.blocked_guard_roots_with(&tree, std::iter::once(download), NOW, || {
                calls += 1;
                RunningProcesses::with_processes(&["steam.exe"])
            });
        assert_eq!(
            (calls, blocked.contains(&download)),
            (usize::from(check), check)
        );
    }
}

#[test]
fn cleanup_guard_observes_a_process_starting_and_exiting_after_analysis() {
    use crate::ops::recycle::{TrashRequest, trash_batch};
    use crate::scanner::{CancelToken, ScanProgress, scan};
    use std::fs;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    let fixture_name = format!("qc-cleaner-guard-test-{}", std::process::id());
    let basename = format!("{fixture_name}.exe");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(fixture_name);
    fs::create_dir(&fixture).unwrap();
    let file = fixture.join("cache.bin");
    fs::write(&file, vec![1; 8192]).unwrap();
    let tree = scan(&fixture, true, &ScanProgress::default()).unwrap();
    let mut report = analyze(&tree);
    let id = tree.find_path(&file).unwrap();
    let request = TrashRequest {
        node_id: Some(id),
        path: file.clone(),
        mode: CleanMode::RemoveFile,
        expect_bytes: tree.get(id).unwrap().alloc_size,
    };
    let target = fixture.join(&basename);
    let source = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/sort.exe");
    fs::copy(source, &target).unwrap();

    // Rules keep executable names for their lifetime. Give this test run its own name
    // so installed applications and concurrent test binaries cannot affect the result.
    let name: &'static str = Box::leak(basename.into_boxed_str());
    let policy = Policy {
        mode: request.mode,
        bytes: request.expect_bytes,
        cooldown_secs: 0,
        guards: Box::leak(Box::new([name])),
        conflict: Conflict::Skip,
        latest: NOW,
    };
    report.guards.push((id, policy));
    let blocked = || report.blocked_guard_roots(&tree, std::iter::once(id));
    let before = blocked();
    // sort.exe remains alive until wait() closes its piped standard input.
    let mut child = Command::new(&target)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    for permanent in [false, true] {
        let outcome = trash_batch(
            &tree,
            &report,
            std::slice::from_ref(&request),
            &CancelToken::new(),
            permanent,
        )
        .unwrap();
        assert!(outcome.removed.is_empty() && outcome.skipped_count == 1);
        assert!(file.is_file());
    }
    let active = blocked();
    assert!(child.wait().unwrap().success());
    // Waiting observes termination. Close our handle so Windows can retire the process entry.
    drop(child);
    fs::remove_file(target).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let cleared = loop {
        if blocked().is_empty() {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        thread::sleep(Duration::from_millis(20));
    };
    fs::remove_file(file).unwrap();
    fs::remove_dir(fixture).unwrap();
    assert!(before.is_empty());
    assert!(active.contains(&id));
    assert!(
        cleared,
        "exited process still blocks cleanup after two seconds"
    );
}

#[test]
fn redirected_stores_and_attachments_keep_their_tiers() {
    let mut f = Fixture::new(r"E:\");
    for (path, bytes) in [
        (r"relocated\qq\42\Video\cache", 100),
        (r"relocated\qq\42\FileRecv\work\Video\clip", 200),
        (r"relocated\qq\42\Image\Group2\photo", 300),
        (r"xwechat_files\wxid_example\cache\pv", 400),
        (r"offline\pnpm-store\v3\files\hash", 500),
        (r"models\blobs\sha256-1", 1000),
    ] {
        f.add(path, false, bytes, 86400);
    }
    let db = f.add(r"relocated\qq\42\Video\important.db", false, 80, 86400);
    let mut a = Anchors::capture();
    a.qq.insert(r"e:\relocated\qq".into());
    a.ollama = r"e:\models".into();
    let r = analyze_with(&f.scan(), &a, &RunningProcesses::default(), NOW);
    assert!(r.is_protected(db));
    assert_eq!(
        r.smart_clean
            .safe_groups
            .iter()
            .find(|g| g.id == "qq.cache")
            .unwrap()
            .total_bytes,
        100
    );
    assert_eq!(
        r.smart_clean
            .safe_groups
            .iter()
            .find(|g| g.id == "wechat.cache")
            .unwrap()
            .total_bytes,
        400
    );
    assert_eq!(
        r.smart_clean
            .review_groups
            .iter()
            .find(|g| g.id == "qq.recv")
            .unwrap()
            .total_bytes,
        500
    );
    assert_eq!(r.dev_caches[0].tag, "Node");
    assert_eq!(r.large_files[0].tag, Some("Ollama"));
}
