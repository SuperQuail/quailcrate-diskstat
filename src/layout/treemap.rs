use super::{chart_name, children, color};
use crate::cleaner::CleanReport;
use crate::vfs::Snapshot;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

struct Tile {
    node: Option<u32>,
    bytes: u64,
}

/// Squarify the direct children in a fixed coordinate system, reserving the final tile for the tail.
pub(crate) fn project(
    tree: &Snapshot,
    report: &CleanReport,
    zoom: u32,
    chinese: bool,
) -> Vec<Value> {
    let total = tree.get(zoom).unwrap().alloc_size;
    if total == 0 {
        return vec![];
    }
    let mut tiles = Vec::new();
    let mut remaining = total;
    for id in children(tree, zoom).take(40) {
        let bytes = tree.get(id).unwrap().alloc_size;
        if bytes == 0 {
            break;
        }
        if tiles.len() == 39 && remaining > bytes {
            tiles.push(Tile {
                node: None,
                bytes: remaining,
            });
            break;
        }
        remaining -= bytes;
        tiles.push(Tile {
            node: Some(id),
            bytes,
        });
    }
    tiles.sort_by_key(|t| std::cmp::Reverse(t.bytes));
    let scale = 10_000.0 / total as f64;
    let mut rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 100.0,
        h: 100.0,
    };
    let mut output = Vec::new();
    let mut start = 0;
    while start < tiles.len() && rect.w > 0.0 && rect.h > 0.0 {
        let side = rect.w.min(rect.h);
        let largest = tiles[start].bytes as f64 * scale;
        let worst = |area: f64, smallest: f64| {
            let strip = (area / side).powi(2);
            (largest / strip).max(strip / smallest)
        };
        let mut area = largest;
        let mut score = worst(area, largest);
        let mut end = start + 1;
        while end < tiles.len() {
            let next = tiles[end].bytes as f64 * scale;
            let candidate = worst(area + next, next);
            if candidate > score {
                break;
            }
            score = candidate;
            area += next;
            end += 1;
        }
        let vertical = rect.w >= rect.h;
        let thickness = (area / side).min(rect.w.max(rect.h));
        let mut offset = 0.0;
        for tile in &tiles[start..end] {
            let span = (side * tile.bytes as f64 * scale / area).min(side - offset);
            let (x, y, w, h) = if vertical {
                (rect.x, rect.y + offset, thickness, span)
            } else {
                (rect.x + offset, rect.y, span, thickness)
            };
            let id = tile.node;
            output.push(json!({"nodeId":id, "name":id.map(|i| chart_name(tree,i)).unwrap_or(if chinese {"其他"} else {"Other"}),
                "bytes":tile.bytes,"color":id.map_or("#8491a5",color),"protected":id.is_none_or(|i|report.is_protected(i)),
                "isDir":id.is_some_and(|i|tree.get(i).unwrap().is_dir()), "x":x,"y":y,"w":w,"h":h}));
            offset += span;
        }
        if vertical {
            rect.x += thickness;
            rect.w -= thickness;
        } else {
            rect.y += thickness;
            rect.h -= thickness;
        }
        start = end;
    }
    output
}
