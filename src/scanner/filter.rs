use crate::vfs::NodeFlags;
use windows_sys::Win32::Storage::FileSystem::*;

pub(crate) fn classify(attrs: u32, tag: u32) -> (NodeFlags, bool, bool) {
    let dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
    let reparse = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let cloud_tag = tag & 0xffff0fff == 0x9000001a;
    let cloud = cloud_tag
        || attrs
            & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_OFFLINE)
            != 0;
    let mut flags = NodeFlags::empty();
    flags.set(NodeFlags::IS_DIR, dir);
    flags.set(NodeFlags::IS_REPARSE, reparse);
    flags.set(NodeFlags::IS_CLOUD_ONLY, cloud);
    flags.set(
        NodeFlags::IS_COMPRESSED,
        attrs & (FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE) != 0,
    );
    let redirect = tag & 0x20000000 != 0;
    let shell_alias = tag == 0x8000001b || matches!(tag & 0xfff, 0x18 | 0x1f | 0x27);
    let opaque = reparse && (redirect || shell_alias || (!cloud && tag != 0x80000013));
    (flags, dir && !opaque, opaque)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_attributes_do_not_turn_junctions_or_aliases_into_directories_to_follow() {
        let attrs =
            FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE;
        for tag in [0xa0000003, 0xa000000c, 0x8000001b, 0x90001018] {
            let (_, descend, opaque) = classify(attrs, tag);
            assert!(!descend && opaque);
        }
        for tag in [0x9000001a, 0x9000101a, 0] {
            let (flags, descend, opaque) = classify(attrs, tag);
            assert!(descend && !opaque && flags.contains(NodeFlags::IS_CLOUD_ONLY));
        }
    }
}
