use super::{chart_name, children, color};
use crate::vfs::Snapshot;
use serde_json::{Value, json};

pub(crate) fn project(tree: &Snapshot, zoom: u32) -> Vec<Value> {
    let total = tree.get(zoom).unwrap().alloc_size;
    if total == 0 {
        return Vec::new();
    }
    // Snapshot siblings are ordered by allocation. Keep the inner ring first.
    let minimum = total.div_ceil(125);
    let visible = |parent| {
        children(tree, parent).take_while(|&id| tree.get(id).unwrap().alloc_size >= minimum)
    };
    let inner: Vec<_> = visible(zoom).take(80).collect();
    let sector = |id, parent, depth, tint| {
        let node = tree.get(id).unwrap();
        json!({"nodeId":id,"parentId":parent,"depth":depth,"name":chart_name(tree,id),
               "bytes":node.alloc_size,"color":tint,"isDir":node.is_dir()})
    };
    let mut sectors: Vec<_> = inner
        .iter()
        .map(|&id| sector(id, zoom, 0, color(id)))
        .collect();
    for parent in inner {
        let room = 80 - sectors.len();
        if room == 0 {
            break;
        }
        sectors.extend(
            visible(parent)
                .take(room)
                .map(|id| sector(id, parent, 1, color(parent))),
        );
    }
    sectors
}
