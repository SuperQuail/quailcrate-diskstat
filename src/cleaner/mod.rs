mod anchors;
mod large_files;
pub mod process;
pub mod protect;
mod rules;

use crate::vfs::{NONE, NodeFlags, Snapshot};
pub(crate) use anchors::norm as path_key;
use anchors::{Anchors, norm};
use large_files::Largest;
use process::RunningProcesses;
use protect::Protection;
use rules::{Conflict, Context, FileContext, Matcher, Rule};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CleanMode {
    EmptyChildren,
    RemoveDir,
    RemoveFile,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Safe,
    Review,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanItem {
    pub id: String,
    pub node_id: u32,
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub age_days: u64,
    pub mode: CleanMode,
    pub app_running: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanGroup {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub tier: Tier,
    pub total_bytes: u64,
    pub items: Vec<CleanItem>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevItem {
    pub tier: Tier,
    pub id: String,
    pub node_id: u32,
    pub kind: &'static str,
    pub tag: &'static str,
    pub project: String,
    pub path: String,
    pub bytes: u64,
    pub age_days: u64,
    pub mode: CleanMode,
    pub app_running: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeFile {
    pub node_id: u32,
    pub name: String,
    pub path: String,
    pub category: &'static str,
    pub bytes: u64,
    pub age_days: u64,
    pub tag: Option<&'static str>,
    pub protected: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct SystemReserved {
    pub name: &'static str,
    pub desc: &'static str,
    pub bytes: u64,
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartClean {
    pub safe_groups: Vec<CleanGroup>,
    pub review_groups: Vec<CleanGroup>,
    pub system_reserved: Vec<SystemReserved>,
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Panorama {
    pub normal_bytes: u64,
    pub safe_clean_bytes: u64,
    pub review_clean_bytes: u64,
    pub system_reserved_bytes: u64,
    pub free_bytes: u64,
}
#[derive(Clone, Copy)]
pub struct Policy {
    pub mode: CleanMode,
    pub bytes: u64,
    pub cooldown_secs: u64,
    guards: &'static [&'static str],
    conflict: Conflict,
    latest: i64,
}
impl Policy {
    fn blocks_while_running(self, now: i64) -> bool {
        !self.guards.is_empty()
            && match self.conflict {
                Conflict::Mark => false,
                Conflict::Skip => true,
                Conflict::RecentDownload => {
                    self.latest <= 0 || now.saturating_sub(self.latest) < 86_400
                }
            }
    }
    fn allowed_at(self, processes: &RunningProcesses, now: i64) -> bool {
        !self.blocks_while_running(now) || !processes.any(self.guards)
    }
    pub fn allowed_now(self, processes: &RunningProcesses) -> bool {
        self.allowed_at(processes, now_secs())
    }
}

#[derive(Default, Clone)]
pub struct CleanReport {
    pub panorama: Panorama,
    pub smart_clean: SmartClean,
    pub large_files: Vec<LargeFile>,
    pub dev_caches: Vec<DevItem>,
    locked: Vec<bool>,
    policies: FxHashMap<u32, Policy>,
    guards: Vec<(u32, Policy)>,
}
impl CleanReport {
    pub fn is_protected(&self, id: u32) -> bool {
        self.locked.get(id as usize).copied().unwrap_or(true)
    }
    pub fn policy(&self, id: u32) -> Option<Policy> {
        self.policies.get(&id).copied()
    }
    pub(crate) fn blocked_guard_roots(
        &self,
        tree: &Snapshot,
        selected: impl Iterator<Item = u32>,
    ) -> FxHashSet<u32> {
        self.blocked_guard_roots_with(tree, selected, now_secs(), RunningProcesses::capture)
    }

    fn blocked_guard_roots_with(
        &self,
        tree: &Snapshot,
        selected: impl Iterator<Item = u32>,
        now: i64,
        capture: impl FnOnce() -> RunningProcesses,
    ) -> FxHashSet<u32> {
        let mut guards = self
            .guards
            .iter()
            .filter(|(_, policy)| policy.blocks_while_running(now))
            .peekable();
        if guards.peek().is_none() {
            return FxHashSet::default();
        }
        let ancestors = |id| {
            std::iter::successors(Some(id), |&id| {
                let parent = tree.get(id).unwrap().parent;
                (parent != NONE).then_some(parent)
            })
        };
        let selected: FxHashSet<_> = selected.collect();
        let mut selected_ancestors = FxHashSet::default();
        for &id in &selected {
            for parent in ancestors(id) {
                if !selected_ancestors.insert(parent) {
                    break;
                }
            }
        }
        // A guard can cover a selected file, or lie inside a selected directory.
        // Query the OS exactly once if any such guard can affect this transaction.
        let processes = std::cell::LazyCell::new(capture);
        guards
            .filter(|&&(id, _)| {
                selected_ancestors.contains(&id) || ancestors(id).any(|p| selected.contains(&p))
            })
            .filter_map(|&(id, guard)| processes.any(guard.guards).then_some(id))
            .collect()
    }
}
fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn age_days(now: i64, mtime: i64) -> u64 {
    if mtime <= 0 {
        0
    } else {
        now.saturating_sub(mtime).max(0) as u64 / 86_400
    }
}
const UNSAFE: NodeFlags = NodeFlags::IS_REPARSE
    .union(NodeFlags::IS_CLOUD_ONLY)
    .union(NodeFlags::ACCESS_DENIED);

pub fn analyze(tree: &Snapshot) -> CleanReport {
    let anchors = Anchors::capture();
    let now = now_secs();
    let matches = match_tree(tree, &anchors, now);
    let processes = if matches
        .items
        .iter()
        .any(|(_, rule)| !rule.guards.is_empty())
    {
        RunningProcesses::capture()
    } else {
        RunningProcesses::default()
    };
    finish(tree, &anchors, &processes, now, matches)
}

struct Matches {
    items: Vec<(u32, Rule)>,
    locked_children: FxHashSet<u32>,
    locked: Vec<bool>,
    dirs: Vec<u32>,
    largest: Largest,
    system: u64,
    virtual_memory: u64,
}

fn match_tree(tree: &Snapshot, a: &Anchors, now: i64) -> Matches {
    let policy = Protection::from_anchors(a);
    let count = tree.slot_count();
    let mut m = Matches {
        items: Vec::new(),
        locked_children: FxHashSet::default(),
        locked: vec![false; count],
        dirs: Vec::new(),
        largest: Largest::default(),
        system: 0,
        virtual_memory: 0,
    };
    let mut steam = FxHashMap::default();
    let mut steam_roots = a.steam.clone();
    let mut pending = vec![(0, Context::default())];
    while let Some((id, inherited)) = pending.pop() {
        let node = tree.get(id).unwrap();
        let raw = tree.path(id).unwrap();
        let path = norm(&raw);
        let name = path.rsplit('\\').next().unwrap_or(&path);
        let mut ctx = rules::context(tree, id, &path, a, inherited);
        ctx.blocked |= node.flags.intersects(UNSAFE) || policy.private_tree(&path);
        // Resolve sibling depotcache/logs even on offline libraries absent from the registry.
        for &child in &tree.dir_index(id).dirs {
            if tree.name(child).eq_ignore_ascii_case("steamapps")
                && let Some(apps) = rules::steam_info(tree, child, a.steam.contains(&path))
            {
                steam.insert(child, apps);
                steam_roots.insert(path.clone());
            }
        }
        if id == 0
            && name == "steamapps"
            && let Some(apps) = rules::steam_info(
                tree,
                id,
                path.rsplit_once('\\')
                    .is_some_and(|(p, _)| a.steam.contains(p)),
            )
        {
            steam.insert(id, apps);
        }
        if steam.contains_key(&id) {
            ctx.steamapps = Some(id);
        }
        let matcher = Matcher {
            tree,
            anchors: a,
            now,
            steam: &steam,
            steam_roots: &steam_roots,
        };
        let windows_core = policy.windows_core(&path);
        let volume = protect::volume_relative(&path) == Some("");
        let intrinsic = ctx.blocked || windows_core || policy.root_lock(&path);
        m.locked[id as usize] = intrinsic;
        m.dirs.push(id);
        let mut rule = (!intrinsic).then(|| matcher.dir(id, &path, ctx)).flatten();
        let mut cache_tag = None;
        let file_context = FileContext::new(&path, a);
        let index = tree.dir_index(id);
        pending.extend(index.dirs.iter().map(|&c| (c, ctx)));
        let mut dump = None;
        if windows_core {
            m.system += index.direct_bytes;
        }
        if (ctx.blocked || windows_core) && node.subtree_files > 0 {
            for c in tree.children(id) {
                if !tree.get(c).unwrap().is_dir() {
                    m.locked[c as usize] = true;
                }
            }
            m.locked_children.insert(id);
        }
        for &child in &index.files {
            let n = tree.get(child).unwrap();
            let name = tree.name(child);
            let system =
                windows_core && !(file_context.windows && name.eq_ignore_ascii_case("memory.dmp"));
            let memory = volume
                && [
                    "pagefile.sys",
                    "hiberfil.sys",
                    "swapfile.sys",
                    "dumpstack.log.tmp",
                ]
                .iter()
                .any(|s| name.eq_ignore_ascii_case(s));
            let ext = name.rsplit_once('.').map_or("", |(_, s)| s);
            let locked = ctx.blocked
                || n.flags.intersects(UNSAFE)
                || system
                || memory
                || ext.eq_ignore_ascii_case("vhdx")
                || ctx.qq && ext.eq_ignore_ascii_case("db")
                || ctx.profile.is_some()
                    && [
                        "cookies",
                        "login data",
                        "login data for account",
                        "preferences",
                        "secure preferences",
                        "history",
                        "web data",
                    ]
                    .iter()
                    .any(|s| name.eq_ignore_ascii_case(s));
            m.locked[child as usize] = locked;
            if windows_core && !system {
                m.system -= n.alloc_size;
                dump = Some(child);
            }
            if memory {
                m.virtual_memory = m.virtual_memory.saturating_add(n.alloc_size);
            }
            if locked {
                m.locked_children.insert(id);
                continue;
            }
            if name.eq_ignore_ascii_case("cachedir.tag") {
                cache_tag = Some(child);
            }
            if let Some(file_rule) = matcher.file(name, file_context, n.mtime_unix, n.alloc_size) {
                m.items.push((child, file_rule));
            }
        }
        if windows_core {
            if let Some(child) = dump {
                m.largest
                    .consider(child, tree.get(child).unwrap().alloc_size);
            }
        } else {
            // The linked list is already sorted by allocated bytes. Once its next
            // entry cannot beat the heap, no remaining file in this directory can.
            let mut next = index.first_file.unwrap_or(NONE);
            while let Some(n) = tree.get(next) {
                if !m.largest.accepts(n.alloc_size) {
                    break;
                }
                if !n.is_dir()
                    && !n.is_pseudo()
                    && !n.flags.intersects(UNSAFE)
                    && !(volume
                        && m.locked[next as usize]
                        && protect::system_file(&format!(
                            "{}\\{}",
                            path,
                            tree.name(next).to_ascii_lowercase()
                        )))
                {
                    m.largest.consider(next, n.alloc_size);
                }
                next = n.next_sibling;
            }
        }
        if rule.is_none()
            && !intrinsic
            && let Some(marker) = cache_tag
        {
            rule = rules::tag(tree, marker);
        }
        if let Some(rule) = rule
            && (id != 0 || rule.mode == CleanMode::EmptyChildren)
        {
            m.items.push((id, rule));
        }
    }
    m
}

fn lock_subtree(tree: &Snapshot, locked: &mut [bool], root: u32) {
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        locked[id as usize] = true;
        if tree.get(id).is_some_and(|n| n.is_dir()) {
            pending.extend(tree.children(id));
        }
    }
}
fn lock_parents(tree: &Snapshot, locked: &mut [bool], id: u32) {
    let mut id = tree.get(id).unwrap().parent;
    while id != NONE && !locked[id as usize] {
        locked[id as usize] = true;
        id = tree.get(id).unwrap().parent;
    }
}
fn age_ok(now: i64, stamp: i64, cooldown: i64) -> bool {
    cooldown == 0 || stamp > 0 && now.saturating_sub(stamp) >= cooldown
}

#[cfg(test)]
fn analyze_with(
    tree: &Snapshot,
    a: &Anchors,
    processes: &RunningProcesses,
    now: i64,
) -> CleanReport {
    finish(tree, a, processes, now, match_tree(tree, a, now))
}

fn finish(
    tree: &Snapshot,
    a: &Anchors,
    processes: &RunningProcesses,
    now: i64,
    mut m: Matches,
) -> CleanReport {
    let mut suppressed = FxHashSet::default();
    let mut preferred = FxHashSet::default();
    let mut guards = Vec::new();
    for &(id, rule) in &m.items {
        if rule.conflict != Conflict::Mark {
            guards.push((id, rule.policy(0, tree.latest_mtime(id))));
        }
        if rule.id != "cache.tag" {
            let mut p = tree.get(id).unwrap().parent;
            while p != NONE && preferred.insert(p) {
                p = tree.get(p).unwrap().parent;
            }
        }
        if !rule
            .policy(0, tree.latest_mtime(id))
            .allowed_at(processes, now)
        {
            lock_subtree(tree, &mut m.locked, id);
            suppressed.insert(id);
        } else if rule.cooldown > 0 {
            for child in tree.children(id) {
                if !age_ok(now, tree.latest_mtime(child), rule.cooldown) {
                    lock_subtree(tree, &mut m.locked, child);
                    m.locked_children.insert(id);
                }
            }
        }
    }
    let mut candidates: FxHashMap<_, _> = m
        .items
        .into_iter()
        .filter(|(id, r)| {
            !m.locked[*id as usize]
                && !suppressed.contains(id)
                && !(r.id == "cache.tag" && preferred.contains(id))
        })
        .collect();
    // Include locked files and descendants in the lock on a wholesale directory removal.
    for &dir in m.dirs.iter().rev() {
        if m.locked_children.contains(&dir) {
            m.locked[dir as usize] = true;
        }
        if m.locked[dir as usize] && dir != 0 {
            m.locked_children.insert(tree.get(dir).unwrap().parent);
        }
    }
    let mut report = CleanReport {
        locked: m.locked,
        guards,
        ..Default::default()
    };
    let mut groups: FxHashMap<&'static str, CleanGroup> = FxHashMap::default();
    let mut ownership = FxHashSet::default();
    let mut shell_ancestors = Vec::new();
    // Directory order is top-down even for sharded snapshots with non-monotonic node IDs.
    for &dir in &m.dirs {
        let owner = tree.get(dir).unwrap().parent;
        if ownership.contains(&owner) {
            ownership.insert(dir);
            continue;
        }
        let mut record = |id: u32, rule: Rule, report: &mut CleanReport| -> bool {
            let n = tree.get(id).unwrap();
            let bytes = if rule.mode == CleanMode::EmptyChildren {
                tree.children(id)
                    .filter(|&c| !report.is_protected(c))
                    .map(|c| tree.get(c).unwrap().alloc_size)
                    .sum()
            } else if report.is_protected(id) {
                0
            } else {
                n.alloc_size
            };
            if bytes < rule.min_bytes {
                return false;
            }
            let Some(path) = tree.path(id) else {
                return false;
            };
            let Some(path) = path.to_str() else {
                return false;
            };
            let item_name = std::path::Path::new(path)
                .file_name()
                .map_or(tree.name(id), |s| s.to_str().unwrap_or(tree.name(id)));
            report.locked[id as usize] = false;
            report
                .policies
                .insert(id, rule.policy(bytes, tree.latest_mtime(id)));
            let age = age_days(now, tree.latest_mtime(id));
            let app_running = processes.any(rule.guards);
            match rule.tier {
                Tier::Safe => report.panorama.safe_clean_bytes += bytes,
                Tier::Review => report.panorama.review_clean_bytes += bytes,
            };
            if let Some(dev) = rule.dev {
                let project = dev.label.map(str::to_owned).unwrap_or_else(|| {
                    std::path::Path::new(path)
                        .parent()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        .unwrap_or(item_name)
                        .to_owned()
                });
                report.dev_caches.push(DevItem {
                    tier: rule.tier,
                    id: format!("dev:{id}"),
                    node_id: id,
                    kind: dev.kind,
                    tag: dev.tag,
                    project,
                    path: path.to_owned(),
                    bytes,
                    age_days: age,
                    mode: rule.mode,
                    app_running,
                });
            }
            if rule.smart {
                let group = groups.entry(rule.id).or_insert_with(|| CleanGroup {
                    id: rule.id,
                    title: rule.title,
                    desc: rule.desc,
                    tier: rule.tier,
                    total_bytes: 0,
                    items: Vec::new(),
                });
                group.total_bytes += bytes;
                group.items.push(CleanItem {
                    id: format!("{}:{id}", rule.id),
                    node_id: id,
                    name: item_name.to_owned(),
                    path: path.to_owned(),
                    bytes,
                    age_days: age,
                    mode: rule.mode,
                    app_running,
                });
            }
            if rule.mode == CleanMode::EmptyChildren || !rule.guards.is_empty() {
                shell_ancestors.push(id);
            }
            true
        };
        if let Some(rule) = candidates.remove(&dir)
            && record(dir, rule, &mut report)
        {
            ownership.insert(dir);
            continue;
        }
        if !candidates.is_empty() {
            for &c in &tree.dir_index(dir).files {
                if let Some(rule) = candidates.remove(&c) {
                    record(c, rule, &mut report);
                }
            }
        }
    }
    for id in shell_ancestors {
        lock_parents(tree, &mut report.locked, id);
    }
    for mut group in groups.into_values() {
        group
            .items
            .sort_unstable_by_key(|r| (std::cmp::Reverse(r.bytes), r.node_id));
        match group.tier {
            Tier::Safe => &mut report.smart_clean.safe_groups,
            Tier::Review => &mut report.smart_clean.review_groups,
        }
        .push(group);
    }
    for groups in [
        &mut report.smart_clean.safe_groups,
        &mut report.smart_clean.review_groups,
    ] {
        groups.sort_unstable_by_key(|g| (std::cmp::Reverse(g.total_bytes), g.id));
    }
    report
        .dev_caches
        .sort_unstable_by_key(|d| (std::cmp::Reverse(d.bytes), d.node_id));
    report.large_files = m.largest.finish(tree, a, now, &report.locked);
    for (name, desc, bytes) in [
        ("Windows", "系统文件与组件", m.system),
        (
            "pagefile.sys / hiberfil.sys",
            "虚拟内存与休眠镜像",
            m.virtual_memory,
        ),
        (
            "未统计空间",
            "文件系统元数据与无法读取的区域",
            tree.unknown_bytes,
        ),
    ] {
        if bytes > 0 {
            report
                .smart_clean
                .system_reserved
                .push(SystemReserved { name, desc, bytes });
        }
    }
    let p = &mut report.panorama;
    p.free_bytes = tree.free_bytes;
    p.system_reserved_bytes = m.system + m.virtual_memory + tree.unknown_bytes;
    p.normal_bytes = (tree.get(0).unwrap().alloc_size + tree.unknown_bytes)
        .saturating_sub(p.safe_clean_bytes + p.review_clean_bytes + p.system_reserved_bytes);
    report
}

#[cfg(test)]
mod tests;
