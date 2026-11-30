mod arena;
mod dir_index;
mod ext_table;

pub(crate) use arena::PagedStringArena;
pub use arena::{FileNode, NONE, NodeFlags};
use ext_table::ExtTable;
pub use ext_table::Extension;
use rustc_hash::{FxHashMap, FxHashSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct Shard {
    pub nodes: Vec<FileNode>,
    pub names: PagedStringArena,
    pub identities: Vec<u64>,
    pub originals: FxHashMap<u32, OsString>,
    pub denied: Vec<(usize, u32)>,
}

fn gather<T>(
    shards: &mut [Shard],
    largest: usize,
    before: usize,
    total: usize,
    values: fn(&mut Shard) -> &mut Vec<T>,
) -> Vec<T> {
    let mut result = std::mem::take(values(&mut shards[largest]));
    let first_len = result.len();
    result.reserve_exact(total - first_len);
    for shard in shards {
        let mut part = std::mem::take(values(shard));
        result.append(&mut part);
    }
    result[..first_len + before].rotate_left(first_len);
    result
}

pub struct Snapshot {
    pub root: PathBuf,
    pub free_bytes: u64,
    pub unknown_bytes: u64,
    pub dedup: bool,
    nodes: Vec<FileNode>,
    names: PagedStringArena,
    originals: FxHashMap<u32, OsString>,
    identities: Vec<u64>,
    owners: FxHashMap<u64, u32>,
    duplicates: FxHashMap<u64, Vec<u32>>,
    counts: FxHashMap<u32, usize>,
    directory_index: FxHashMap<u32, dir_index::DirIndex>,
    types: ExtTable,
    ranking: Vec<Extension>,
    capacity: Option<(u64, u64, u32, u32)>,
}

pub struct Children<'a> {
    tree: &'a Snapshot,
    next: u32,
}
impl Iterator for Children<'_> {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        let id = self.next;
        if id == NONE {
            return None;
        }
        self.next = self.tree.nodes[id as usize].next_sibling;
        Some(id)
    }
}

impl Snapshot {
    pub(crate) fn slot_count(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn os_name(&self, id: u32) -> &OsStr {
        self.originals
            .get(&id)
            .map_or_else(|| OsStr::new(self.name(id)), |s| s.as_os_str())
    }

    /// Resolves only exact names that the scanner observed, including on case-sensitive NTFS.
    pub(crate) fn find_path(&self, path: &Path) -> Option<u32> {
        let mut id = 0;
        for component in path.strip_prefix(&self.root).ok()?.components() {
            let std::path::Component::Normal(name) = component else {
                return None;
            };
            id = self.children(id).find(|&c| self.os_name(c) == name)?;
        }
        self.path(id)
            .filter(|p| p.as_os_str() == path.as_os_str())
            .map(|_| id)
    }

    pub(crate) fn file_identity(&self, id: u32) -> u64 {
        self.identities[id as usize]
    }

    pub fn get(&self, id: u32) -> Option<&FileNode> {
        self.nodes
            .get(id as usize)
            .filter(|n| !n.flags.contains(NodeFlags::IS_DELETED))
    }
    pub fn name(&self, id: u32) -> &str {
        self.get(id)
            .map_or("", |n| self.names.get(n.name_ref, n.name_len))
    }
    pub fn children(&self, id: u32) -> Children<'_> {
        Children {
            tree: self,
            next: self.get(id).map_or(NONE, |n| n.first_child),
        }
    }
    pub fn child_count(&self, id: u32) -> usize {
        *self.counts.get(&id).unwrap_or(&0)
    }
    pub fn extensions(&self) -> Vec<Extension> {
        self.ranking.clone()
    }
    pub fn path(&self, mut id: u32) -> Option<PathBuf> {
        if self.get(id)?.is_pseudo() {
            return None;
        }
        let mut parts = Vec::new();
        while id != 0 {
            parts.push(id);
            id = self.get(id)?.parent;
        }
        let mut path = self.root.clone();
        for id in parts.into_iter().rev() {
            if let Some(original) = self.originals.get(&id) {
                path.push(original);
            } else {
                path.push(self.name(id));
            }
        }
        Some(path)
    }

    pub(crate) fn merge(
        root: &Path,
        mut shards: Vec<Shard>,
        dedup: bool,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<Self> {
        let mut total = 0u32;
        let mut offsets = Vec::with_capacity(shards.len());
        for shard in &shards {
            offsets.push(total);
            total = total
                .checked_add(u32::try_from(shard.nodes.len()).map_err(io::Error::other)?)
                .ok_or_else(|| io::Error::other("too many directory entries"))?;
        }
        let largest = shards
            .iter()
            .enumerate()
            .max_by_key(|(_, s)| s.nodes.len())
            .unwrap()
            .0;
        let nodes = gather(
            &mut shards,
            largest,
            offsets[largest] as usize,
            total as usize,
            |s| &mut s.nodes,
        );
        let identities = gather(
            &mut shards,
            largest,
            offsets[largest] as usize,
            total as usize,
            |s| &mut s.identities,
        );
        let mut tree = Self {
            root: root.into(),
            free_bytes: 0,
            unknown_bytes: 0,
            dedup,
            nodes,
            names: PagedStringArena::default(),
            originals: FxHashMap::default(),
            identities,
            owners: FxHashMap::default(),
            duplicates: FxHashMap::default(),
            counts: FxHashMap::default(),
            directory_index: FxHashMap::default(),
            types: ExtTable::default(),
            ranking: Vec::new(),
            capacity: None,
        };
        let mut denied = Vec::new();
        let mut conflicting_links = FxHashSet::default();
        if dedup {
            tree.owners.reserve(total as usize);
        }
        for (index, shard) in shards.into_iter().enumerate() {
            let name_base = tree.names.append(shard.names);
            let end = offsets.get(index + 1).copied().unwrap_or(total);
            for id in offsets[index]..end {
                if id % 256 == 0 && cancelled() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let node = &mut tree.nodes[id as usize];
                node.name_ref += name_base;
                if node.parent != NONE {
                    node.parent += offsets[node.parent_shard as usize];
                }
                if !node.is_dir() {
                    node.ext_id = tree
                        .types
                        .intern(tree.names.get(node.name_ref, node.name_len));
                }
                let identity = tree.identities[id as usize];
                if tree.account_file(id, identity) {
                    conflicting_links.insert(identity);
                }
            }
            tree.originals.extend(
                shard
                    .originals
                    .into_iter()
                    .map(|(id, s)| (offsets[index] + id, s)),
            );
            denied.extend(shard.denied);
        }
        for (w, i) in denied {
            tree.nodes[(offsets[w] + i) as usize]
                .flags
                .insert(NodeFlags::ACCESS_DENIED);
        }
        // Directory entries for the same NTFS file can disagree even at equal write times.
        // Resolve size conflicts from the open file after all shard paths are available.
        for identity in conflicting_links {
            let owner = tree.owners[&identity];
            for id in std::iter::once(owner).chain(tree.duplicates[&identity].iter().copied()) {
                if cancelled() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                if let Some(path) = tree.path(id)
                    && let Some((logical, alloc, mtime)) =
                        crate::scanner::hardlink_metadata(&path, identity)
                {
                    let node = &mut tree.nodes[owner as usize];
                    tree.types.subtract(node.ext_id, node.alloc_size);
                    node.logical_size = logical;
                    node.alloc_size = alloc;
                    node.mtime_unix = mtime;
                    tree.types.add(node.ext_id, alloc);
                    break;
                }
            }
        }
        for (identity, links) in &tree.duplicates {
            let owner = tree.nodes[tree.owners[identity] as usize];
            for &id in links {
                let alias = &mut tree.nodes[id as usize];
                alias.logical_size = owner.logical_size;
                alias.mtime_unix = owner.mtime_unix;
            }
        }
        for id in 1..total {
            if id % 256 == 0 && cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            tree.nodes[id as usize].mtime_unix =
                tree.nodes[id as usize].mtime_unix.div_euclid(10_000_000);
            tree.link(id);
        }
        tree.reduce_subtree(0, &cancelled)?;
        tree.ranking = tree.types.ranked();
        Ok(tree)
    }

    fn link(&mut self, id: u32) {
        let parent = self.nodes[id as usize].parent as usize;
        self.nodes[id as usize].next_sibling = self.nodes[parent].first_child;
        self.nodes[parent].first_child = id;
    }

    fn account_file(&mut self, id: u32, identity: u64) -> bool {
        let node = &mut self.nodes[id as usize];
        if node.is_dir() || node.is_pseudo() {
            return false;
        }
        if self.dedup && identity != 0 {
            use std::collections::hash_map::Entry;
            match self.owners.entry(identity) {
                Entry::Occupied(owner) => {
                    let observed = *node;
                    node.flags.insert(NodeFlags::IS_HARDLINK_DUP);
                    node.alloc_size = 0;
                    // NTFS can retain stale directory-entry sizes on older links to the same file.
                    let primary = &mut self.nodes[*owner.get() as usize];
                    let size_conflict = observed.logical_size != primary.logical_size
                        || observed.alloc_size != primary.alloc_size;
                    if observed.mtime_unix > primary.mtime_unix {
                        self.types.subtract(primary.ext_id, primary.alloc_size);
                        primary.alloc_size = observed.alloc_size;
                        primary.logical_size = observed.logical_size;
                        primary.mtime_unix = observed.mtime_unix;
                        self.types.add(primary.ext_id, primary.alloc_size);
                    }
                    self.duplicates.entry(identity).or_default().push(id);
                    return size_conflict;
                }
                Entry::Vacant(entry) => {
                    entry.insert(id);
                }
            }
        }
        self.types.add(node.ext_id, node.alloc_size);
        false
    }

    fn reduce_dir(&mut self, id: u32, kids: &mut Vec<u32>) {
        kids.clear();
        kids.extend(self.children(id).filter(|&k| self.get(k).is_some()));
        kids.sort_unstable_by(|&a, &b| {
            let (x, y) = (&self.nodes[a as usize], &self.nodes[b as usize]);
            y.alloc_size
                .cmp(&x.alloc_size)
                .then_with(|| y.logical_size.cmp(&x.logical_size))
                .then_with(|| {
                    self.names
                        .get(x.name_ref, x.name_len)
                        .cmp(self.names.get(y.name_ref, y.name_len))
                })
                .then(a.cmp(&b))
        });
        let (mut alloc, mut logical, mut files, mut dirs) = (0u64, 0u64, 0u32, 0u32);
        let mut index = dir_index::DirIndex {
            latest: self.nodes[id as usize].mtime_unix,
            ..Default::default()
        };
        for (i, &child) in kids.iter().enumerate() {
            let current = &self.nodes[child as usize];
            let stamp = if current.is_dir() {
                self.dir_index(child).latest.max(current.mtime_unix)
            } else {
                current.mtime_unix
            };
            index.add(
                child,
                current,
                self.names.get(current.name_ref, current.name_len),
                stamp,
            );
            let n = &mut self.nodes[child as usize];
            n.next_sibling = kids.get(i + 1).copied().unwrap_or(NONE);
            if !n.is_pseudo() {
                alloc = alloc.saturating_add(n.alloc_size);
                logical = logical.saturating_add(n.logical_size);
                files = files.saturating_add(n.subtree_files);
                dirs = dirs
                    .saturating_add(n.subtree_dirs)
                    .saturating_add(u32::from(n.is_dir()));
            }
        }
        if kids.is_empty() {
            self.counts.remove(&id);
            self.directory_index.remove(&id);
        } else {
            self.counts.insert(id, kids.len());
            self.directory_index.insert(id, index);
        }
        let n = &mut self.nodes[id as usize];
        n.first_child = kids.first().copied().unwrap_or(NONE);
        n.alloc_size = alloc;
        n.logical_size = logical;
        n.subtree_files = files;
        n.subtree_dirs = dirs;
    }

    fn reduce_subtree(&mut self, id: u32, cancelled: &impl Fn() -> bool) -> io::Result<()> {
        let mut dirs = vec![id];
        let mut cursor = 0;
        while cursor < dirs.len() {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            for c in self.children(dirs[cursor]) {
                if self.nodes[c as usize].is_dir() {
                    dirs.push(c);
                }
            }
            cursor += 1;
        }
        let mut kids = Vec::new();
        for dir in dirs.into_iter().rev() {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.reduce_dir(dir, &mut kids);
        }
        Ok(())
    }

    pub(crate) fn volume(&mut self, total: u64, free: u64) {
        let mut ids = Vec::new();
        for (name, flag) in [
            ("<Free Space>", NodeFlags::IS_PSEUDO_FREE),
            ("<Unknown>", NodeFlags::IS_PSEUDO_UNK),
        ] {
            let mut node = FileNode::new(flag);
            node.parent = 0;
            node.subtree_files = 0;
            (node.name_ref, node.name_len) = self.names.put(name);
            let id = self.nodes.len() as u32;
            self.nodes.push(node);
            self.identities.push(0);
            self.link(id);
            ids.push(id);
        }
        self.capacity = Some((total, free, ids[0], ids[1]));
        self.update_volume();
    }

    fn update_volume(&mut self) {
        if let Some((total, free, free_id, unknown_id)) = self.capacity {
            self.free_bytes = free;
            self.unknown_bytes = total
                .saturating_sub(free)
                .saturating_sub(self.nodes[0].alloc_size);
            self.nodes[free_id as usize].alloc_size = self.free_bytes;
            self.nodes[unknown_id as usize].alloc_size = self.unknown_bytes;
            self.reduce_dir(0, &mut Vec::new());
        }
    }

    fn prune(&mut self, roots: Vec<u32>, affected: &mut FxHashSet<u32>) {
        let mut pending = roots;
        let mut removed = Vec::new();
        while let Some(id) = pending.pop() {
            pending.extend(self.children(id));
            self.nodes[id as usize].flags.insert(NodeFlags::IS_DELETED);
            self.counts.remove(&id);
            self.directory_index.remove(&id);
            self.originals.remove(&id);
            removed.push(id);
        }
        for id in removed {
            let n = self.nodes[id as usize];
            if n.is_dir() || n.is_pseudo() {
                continue;
            }
            let key = self.identities[id as usize];
            if n.flags.contains(NodeFlags::IS_HARDLINK_DUP) {
                if let Some(links) = self.duplicates.get_mut(&key) {
                    links.retain(|x| *x != id);
                }
                continue;
            }
            self.types.subtract(n.ext_id, n.alloc_size);
            if key == 0 || !self.dedup {
                continue;
            }
            self.owners.remove(&key);
            if let Some(links) = self.duplicates.get_mut(&key) {
                links.retain(|&c| !self.nodes[c as usize].flags.contains(NodeFlags::IS_DELETED));
                if let Some(owner) = links.pop() {
                    self.owners.insert(key, owner);
                    let promoted = &mut self.nodes[owner as usize];
                    promoted.flags.remove(NodeFlags::IS_HARDLINK_DUP);
                    promoted.alloc_size = n.alloc_size;
                    self.types.add(promoted.ext_id, promoted.alloc_size);
                    affected.insert(promoted.parent);
                }
                if links.is_empty() {
                    self.duplicates.remove(&key);
                }
            }
        }
    }

    fn reduce_ancestors(&mut self, affected: FxHashSet<u32>) {
        let mut marked = FxHashSet::default();
        for mut id in affected {
            while id != NONE && marked.insert(id) {
                id = self.nodes[id as usize].parent;
            }
        }
        let mut dirs: Vec<_> = marked
            .into_iter()
            .map(|id| {
                let mut cursor = id;
                let mut depth = 0;
                while cursor != 0 {
                    cursor = self.nodes[cursor as usize].parent;
                    depth += 1;
                }
                (std::cmp::Reverse(depth), id)
            })
            .collect();
        dirs.sort_unstable();
        let mut kids = Vec::new();
        for (_, id) in dirs {
            self.reduce_dir(id, &mut kids);
        }
        if let Some((total, free, _, _)) = &mut self.capacity
            && let Some(measured) = crate::scanner::media_probe::root_capacity(&self.root)
        {
            (*total, *free) = measured;
        }
        self.update_volume();
        self.ranking = self.types.ranked();
    }

    pub fn remove(&mut self, id: u32) -> io::Result<()> {
        self.remove_many(&[id]).map(|_| ())
    }

    /// Prune the verified roots as a unit so hard links promote surviving aliases only.
    pub fn remove_many(&mut self, ids: &[u32]) -> io::Result<u64> {
        if ids.is_empty() {
            return Ok(0);
        }
        let unique: FxHashSet<_> = ids.iter().copied().collect();
        let mut roots = Vec::with_capacity(unique.len());
        let mut affected = FxHashSet::default();
        for &id in &unique {
            let node = self
                .get(id)
                .filter(|n| id != 0 && !n.is_pseudo())
                .ok_or(io::ErrorKind::InvalidInput)?;
            let mut ancestor = node.parent;
            while ancestor != NONE && !unique.contains(&ancestor) {
                ancestor = self.nodes[ancestor as usize].parent;
            }
            if ancestor == NONE {
                affected.insert(node.parent);
                roots.push(id);
            }
        }
        let before = self.nodes[0].alloc_size;
        self.prune(roots, &mut affected);
        self.reduce_ancestors(affected);
        Ok(before.saturating_sub(self.nodes[0].alloc_size))
    }

    pub fn replace(&mut self, id: u32, other: Self) -> io::Result<()> {
        if self.path(id).as_deref() != Some(&other.root)
            || !self.get(id).is_some_and(FileNode::is_dir)
            || self.dedup != other.dedup
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if id == 0 {
            *self = other;
            return Ok(());
        }
        let sum = self
            .nodes
            .len()
            .checked_add(other.nodes.len())
            .ok_or(io::ErrorKind::InvalidData)?;
        if sum >= NONE as usize {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut affected = FxHashSet::default();
        affected.insert(self.nodes[id as usize].parent);
        self.prune(self.children(id).collect(), &mut affected);
        self.nodes[id as usize].first_child = NONE;
        self.nodes[id as usize].flags = other.nodes[0].flags;
        self.nodes[id as usize].mtime_unix = other.nodes[0].mtime_unix;
        let base = self.nodes.len() as u32 - 1;
        for (i, &n) in other.nodes.iter().enumerate().skip(1) {
            let mut node = n;
            node.parent = if n.parent == 0 { id } else { base + n.parent };
            node.first_child = NONE;
            node.next_sibling = NONE;
            (node.name_ref, node.name_len) = self.names.put(other.name(i as u32));
            let key = other.identities[i];
            if !node.is_dir() {
                node.ext_id = self.types.intern(other.name(i as u32));
                if node.flags.contains(NodeFlags::IS_HARDLINK_DUP) {
                    node.flags.remove(NodeFlags::IS_HARDLINK_DUP);
                    node.alloc_size = other.nodes[other.owners[&key] as usize].alloc_size;
                }
                if let Some(&owner) = self.owners.get(&key) {
                    let original = &mut self.nodes[owner as usize];
                    if original.alloc_size != node.alloc_size {
                        self.types.subtract(original.ext_id, original.alloc_size);
                        self.types.add(original.ext_id, node.alloc_size);
                        original.alloc_size = node.alloc_size;
                        affected.insert(original.parent);
                    }
                    if original.logical_size != node.logical_size
                        || original.mtime_unix != node.mtime_unix
                    {
                        for link in std::iter::once(&owner)
                            .chain(self.duplicates.get(&key).into_iter().flatten())
                        {
                            let existing = &mut self.nodes[*link as usize];
                            existing.logical_size = node.logical_size;
                            existing.mtime_unix = node.mtime_unix;
                            affected.insert(existing.parent);
                        }
                    }
                }
            }
            self.nodes.push(node);
            self.identities.push(key);
            self.account_file(base + i as u32, key);
        }
        self.originals.extend(
            other
                .originals
                .into_iter()
                .filter(|(i, _)| *i != 0)
                .map(|(i, s)| (base + i, s)),
        );
        for i in 1..other.nodes.len() as u32 {
            self.link(base + i);
        }
        self.reduce_subtree(id, &|| false)?;
        self.reduce_ancestors(affected);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn flat_fixture(count: usize) -> Snapshot {
    let mut shard = Shard::default();
    let mut root = FileNode::new(NodeFlags::IS_DIR);
    let path = Path::new(r"C:\fixture");
    (root.name_ref, root.name_len) = shard.names.put(r"C:\fixture");
    shard.nodes.push(root);
    shard.identities.push(0);
    let stem = "空间".repeat(64);
    for i in 0..count {
        let mut file = FileNode::new(NodeFlags::empty());
        (file.name_ref, file.name_len) = shard.names.put(&format!("{i:06}-{stem}.bin"));
        file.parent = 0;
        file.logical_size = 4096;
        file.alloc_size = 4096;
        shard.nodes.push(file);
        shard.identities.push(i as u64 + 1);
    }
    Snapshot::merge(path, vec![shard], true, || false).unwrap()
}
