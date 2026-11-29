use super::anchors::{Anchors, norm, tail};
use super::{LargeFile, age_days};
use crate::vfs::Snapshot;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[derive(Default)]
pub(super) struct Largest(BinaryHeap<Reverse<(u64, u32)>>);
impl Largest {
    pub fn accepts(&self, bytes: u64) -> bool {
        bytes > 0 && (self.0.len() < 200 || self.0.peek().is_some_and(|min| bytes > min.0.0))
    }
    pub fn consider(&mut self, id: u32, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let entry = Reverse((bytes, id));
        if self.0.len() < 200 {
            self.0.push(entry);
        } else if self.0.peek().is_some_and(|smallest| bytes > smallest.0.0) {
            *self.0.peek_mut().unwrap() = entry;
        }
    }
    pub fn finish(self, tree: &Snapshot, a: &Anchors, now: i64, locked: &[bool]) -> Vec<LargeFile> {
        self.0
            .into_sorted_vec()
            .into_iter()
            .filter_map(|Reverse((bytes, node_id))| {
                let path = tree.path(node_id)?;
                let key = norm(&path);
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let tag = if ext == "vhdx" {
                    Some(if key.split('\\').any(|s| s.contains("docker")) {
                        "Docker"
                    } else if key.contains("wsl")
                        || key.contains("localstate\\ext4")
                        || key.ends_with("\\ext4.vhdx")
                    {
                        "WSL"
                    } else {
                        "VHDX"
                    })
                } else if tail(&key, &a.ollama).is_some() {
                    Some("Ollama")
                } else if tail(&key, &a.hf).is_some() {
                    Some("HF")
                } else {
                    None
                };
                let category = match ext.as_str() {
                    "vhdx" | "vhd" | "vmdk" | "img" | "iso" | "qcow2" | "wsl" => "image",
                    "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" | "ts" | "flv" => {
                        "video"
                    }
                    "zip" | "rar" | "7z" | "tgz" | "tar" | "gz" | "bz2" | "xz" | "exe" | "msi"
                    | "msix" | "cab" => "archive",
                    _ => "other",
                };
                Some(LargeFile {
                    node_id,
                    name: tree.name(node_id).into(),
                    path: path.to_string_lossy().into_owned(),
                    bytes,
                    category,
                    age_days: age_days(now, tree.get(node_id)?.mtime_unix),
                    tag,
                    protected: locked[node_id as usize],
                })
            })
            .collect()
    }
}
