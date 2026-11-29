use super::{FileNode, NONE, NodeFlags};

/// Facts collected while the arena already reduces and sorts this directory.
/// The cleaner can inspect directory fingerprints without revisiting ordinary files.
#[derive(Default)]
pub(crate) struct DirIndex {
    pub dirs: Vec<u32>,
    pub files: Vec<u32>,
    pub first_file: Option<u32>,
    pub latest: i64,
    pub direct_bytes: u64,
}

impl DirIndex {
    pub fn add(&mut self, id: u32, node: &FileNode, name: &str, latest: i64) {
        self.latest = self.latest.max(latest);
        if node.is_dir() {
            self.dirs.push(id);
            return;
        }
        if node.is_pseudo() {
            return;
        }
        self.direct_bytes = self.direct_bytes.saturating_add(node.alloc_size);
        if self.first_file.is_none() && node.alloc_size > 0 {
            self.first_file = Some(id);
        }
        // Ordinary files are represented by their allocation and modification aggregates.
        // Keep files needed for safety checks, configuration fingerprints and file rules.
        let ext = name.rsplit_once('.').map_or("", |(_, s)| s);
        let unusual = node.flags.intersects(
            NodeFlags::IS_REPARSE | NodeFlags::IS_CLOUD_ONLY | NodeFlags::ACCESS_DENIED,
        );
        let extension = [
            "db", "vhdx", "tag", "acf", "vdf", "toml", "cfg", "dmp", "sys", "tmp",
        ]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e));
        let package = name.eq_ignore_ascii_case("package.json")
            || name.eq_ignore_ascii_case(".rustc_info.json");
        let config = name
            .get(..12)
            .is_some_and(|s| s.eq_ignore_ascii_case("next.config."))
            || name
                .get(..12)
                .is_some_and(|s| s.eq_ignore_ascii_case("nuxt.config."));
        let profile = [
            "preferences",
            "secure preferences",
            "cookies",
            "login data",
            "login data for account",
            "history",
            "web data",
        ]
        .iter()
        .any(|e| name.eq_ignore_ascii_case(e));
        let installer = node.alloc_size >= 50 << 20
            && ["exe", "msi", "iso", "msix"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e));
        if unusual || extension || package || config || profile || installer {
            self.files.push(id);
        }
    }
}

impl super::Snapshot {
    pub(crate) fn dir_index(&self, id: u32) -> &DirIndex {
        static EMPTY: std::sync::OnceLock<DirIndex> = std::sync::OnceLock::new();
        self.directory_index
            .get(&id)
            .unwrap_or_else(|| EMPTY.get_or_init(DirIndex::default))
    }
    pub(crate) fn latest_mtime(&self, id: u32) -> i64 {
        if id == NONE {
            return 0;
        }
        self.get(id).map_or(0, |n| {
            if n.is_dir() {
                self.dir_index(id).latest.max(n.mtime_unix)
            } else {
                n.mtime_unix
            }
        })
    }
}
