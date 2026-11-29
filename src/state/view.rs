use crate::cleaner::{CleanMode, CleanReport};
use crate::layout::{self, sunburst, treemap};
use crate::vfs::{NONE, Snapshot};
use serde::Serialize;
use serde_json::{Value, json};

// Keep space for long Windows paths, the current directory, and the host envelope.
const PAGE_LIMIT: usize = 480 * 1024;
const ROW_BUDGET: usize = 200 * 1024;
const RANKED_BUDGET: usize = 155 * 1024;
const GROUP_BUDGET: usize = 55 * 1024;

fn encoded_len(value: &Value) -> usize {
    serde_json::to_vec(value).unwrap().len()
}

fn list<T: Serialize>(items: &[T], limit: usize, budget: usize) -> Vec<Value> {
    let mut bytes = 2;
    items
        .iter()
        .take(limit)
        .map(|item| json!(item))
        .take_while(|value| {
            bytes += encoded_len(value) + 1;
            bytes <= budget
        })
        .collect()
}

pub(super) struct Analysis {
    pub tree: Snapshot,
    pub report: CleanReport,
}

impl Analysis {
    pub fn new(tree: Snapshot) -> Self {
        let report = crate::cleaner::analyze(&tree);
        Self { tree, report }
    }

    pub fn overview(&self) -> Value {
        let report = &self.report;
        let smart = &report.smart_clean;
        let groups = |groups: &[crate::cleaner::CleanGroup]| {
            let mut remaining = GROUP_BUDGET;
            groups.iter().enumerate().map(|(index,g)| {
                // Share the remaining budget across groups, including groups near the end.
                let items = list(&g.items, usize::MAX, remaining / (groups.len() - index));
                let bytes = items.iter().map(encoded_len).sum::<usize>();
                remaining = remaining.saturating_sub(bytes + items.len());
                json!({"id":g.id,"title":g.title,"desc":g.desc,"tier":g.tier,"totalBytes":g.total_bytes,
                       "items":items,"itemCount":g.items.len()})
            }).collect::<Vec<_>>()
        };
        let root = self.tree.get(0).unwrap();
        json!({
            "scan":{"scannedFiles":root.subtree_files,"scannedDirs":root.subtree_dirs,
                    "scannedAlloc":root.alloc_size,"freeBytes":self.tree.free_bytes,"unknownBytes":self.tree.unknown_bytes},
            "panorama":report.panorama,
            "smartClean":{"safeGroups":groups(&smart.safe_groups),"reviewGroups":groups(&smart.review_groups),
                          "systemReserved":list(&smart.system_reserved, 64, 8192)},
            "largeFiles":list(&report.large_files,150,RANKED_BUDGET),
            "devCaches":list(&report.dev_caches,150,RANKED_BUDGET)
        })
    }
}

pub(super) fn empty_overview() -> Value {
    json!({"scan":{"scannedFiles":0,"scannedDirs":0,"scannedAlloc":0,"freeBytes":0,"unknownBytes":0},
        "panorama":{"normalBytes":0,"safeCleanBytes":0,"reviewCleanBytes":0,"systemReservedBytes":0,"freeBytes":0},
        "smartClean":{"safeGroups":[],"reviewGroups":[],"systemReserved":[]},"largeFiles":[],"devCaches":[],
        "explorer":{"zoomNodeId":0,"breadcrumbs":[],"totalBytes":0,"children":[],"sunburst":[],"treemap":[],"hasMore":false,"offset":0}})
}

/// The page cursor points to a sibling directly, so late pages also cost O(page size).
pub(super) struct View {
    pub zoom: u32,
    first: Option<u32>,
    next: Option<u32>,
    offset: usize,
    shown: usize,
    limit: usize,
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 0,
            first: None,
            next: None,
            offset: 0,
            shown: 0,
            limit: 200,
        }
    }
}

impl View {
    pub fn navigate(&mut self, id: u32) {
        *self = Self {
            zoom: id,
            ..Self::default()
        };
    }

    pub fn advance(&mut self, id: u32, limit: usize) -> Result<(), String> {
        if id != self.zoom {
            return Err("The directory has changed".into());
        }
        self.first = Some(self.next.ok_or("No more entries")?);
        self.offset += self.shown;
        self.limit = limit.clamp(1, 200);
        Ok(())
    }

    pub fn project(&mut self, analysis: &Analysis, chinese: bool) -> Value {
        let tree = &analysis.tree;
        let report = &analysis.report;
        let zoom = self.zoom;
        let dir = tree.get(zoom).unwrap();
        let mut chain = Vec::new();
        let mut parent = zoom;
        while let Some(node) = tree.get(parent) {
            if chain.len() < 64 || parent == 0 {
                let name: String = tree.name(parent).chars().take(128).collect();
                chain.push(json!({"nodeId":parent,"name":name}));
            }
            parent = node.parent;
        }
        chain.reverse();
        let mut id = self.first.unwrap_or(dir.first_child);
        let mut rows = Vec::new();
        let mut budget = ROW_BUDGET;
        while let Some(node) = tree.get(id) {
            if !node.is_pseudo() {
                if rows.len() >= self.limit {
                    break;
                }
                let policy = report.policy(id);
                let mode = policy.as_ref().map(|p| p.mode).unwrap_or(if node.is_dir() {
                    CleanMode::RemoveDir
                } else {
                    CleanMode::RemoveFile
                });
                let row = json!({"nodeId":id,"name":tree.name(id),"path":tree.path(id).unwrap().to_string_lossy(),
                    "bytes":node.alloc_size,"pct":node.alloc_size as f64 / dir.alloc_size.max(1) as f64,
                    "isDir":node.is_dir(),"hasChildren":node.first_child != NONE,
                    "protected":report.is_protected(id),"color":layout::color(id),"mode":mode,
                    "expectBytes":policy.as_ref().map_or(node.alloc_size,|p|p.bytes)});
                let cost = encoded_len(&row) + 1;
                if cost > budget && !rows.is_empty() {
                    break;
                }
                budget = budget.saturating_sub(cost);
                rows.push(row);
            }
            id = node.next_sibling;
        }
        self.next = (id != NONE).then_some(id);
        self.shown = rows.len();
        json!({"zoomNodeId":zoom,"breadcrumbs":chain,"totalBytes":dir.alloc_size,"children":rows,
            "sunburst":sunburst::project(tree,zoom),"treemap":treemap::project(tree,report,zoom,chinese),
            "hasMore":self.next.is_some(),"offset":self.offset})
    }
}

// Extreme paths and escape-heavy Unicode names may consume more bytes than typical rows.
// Retain full actionable paths and the explorer cursor while dropping lower-ranked list entries.
pub(super) fn enforce_budget(page: &mut Value) {
    let mut size = encoded_len(page);
    while size >= PAGE_LIMIT {
        let key = ["devCaches", "largeFiles"]
            .into_iter()
            .max_by_key(|&key| page[key].as_array().unwrap().len())
            .unwrap();
        let rows = page[key].as_array_mut().unwrap();
        let Some(tail) = rows.pop() else {
            break;
        };
        size -= encoded_len(&tail) + usize::from(!rows.is_empty());
    }
    for group in ["reviewGroups", "safeGroups"] {
        if size < PAGE_LIMIT {
            return;
        }
        for g in page["smartClean"][group]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .rev()
        {
            let items = g["items"].as_array_mut().unwrap();
            while size >= PAGE_LIMIT {
                let Some(item) = items.pop() else {
                    break;
                };
                size -= encoded_len(&item) + usize::from(!items.is_empty());
            }
        }
    }
}
