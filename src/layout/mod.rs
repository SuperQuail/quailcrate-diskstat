pub(crate) mod sunburst;
pub(crate) mod treemap;

use crate::vfs::Snapshot;

const COLORS: [&str; 10] = [
    "#cba6f7", "#89b4fa", "#a6e3a1", "#fab387", "#f38ba8", "#94e2d5", "#f9e2af", "#89dceb",
    "#b4befe", "#f5c2e7",
];

pub(crate) fn color(node_id: u32) -> &'static str {
    COLORS[node_id as usize % COLORS.len()]
}

pub(crate) fn chart_name(tree: &Snapshot, id: u32) -> &str {
    let name = tree.name(id);
    let end = name.char_indices().nth(56).map_or(name.len(), |(i, _)| i);
    &name[..end]
}

pub(crate) fn children(tree: &Snapshot, id: u32) -> impl Iterator<Item = u32> + '_ {
    tree.children(id)
        .filter(|&id| !tree.get(id).unwrap().is_pseudo())
}
