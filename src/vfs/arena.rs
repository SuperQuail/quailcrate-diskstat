pub const NONE: u32 = u32::MAX;
const PAGE_BITS: u32 = 22;
const PAGE_SIZE: usize = 1 << PAGE_BITS;

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    pub struct NodeFlags: u16 {
        const IS_DIR = 1;
        const IS_REPARSE = 1 << 1;
        const IS_CLOUD_ONLY = 1 << 2;
        const IS_COMPRESSED = 1 << 3;
        const IS_HARDLINK_DUP = 1 << 4;
        const ACCESS_DENIED = 1 << 5;
        const IS_PSEUDO_FREE = 1 << 6;
        const IS_PSEUDO_UNK = 1 << 7;
        const IS_DELETED = 1 << 8;
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FileNode {
    pub parent: u32,
    pub first_child: u32,
    pub next_sibling: u32,
    pub name_ref: u32,
    pub logical_size: u64,
    pub alloc_size: u64,
    pub mtime_unix: i64,
    pub subtree_files: u32,
    pub subtree_dirs: u32,
    pub name_len: u16,
    pub ext_id: u16,
    pub flags: NodeFlags,
    pub(crate) parent_shard: u16,
}

const _: () = assert!(std::mem::size_of::<FileNode>() == 56);

impl FileNode {
    pub(crate) fn new(flags: NodeFlags) -> Self {
        Self {
            parent: NONE,
            first_child: NONE,
            next_sibling: NONE,
            name_ref: 0,
            logical_size: 0,
            alloc_size: 0,
            mtime_unix: 0,
            subtree_files: u32::from(!flags.contains(NodeFlags::IS_DIR)),
            subtree_dirs: 0,
            name_len: 0,
            ext_id: 0,
            flags,
            parent_shard: 0,
        }
    }

    pub fn is_dir(&self) -> bool {
        self.flags.contains(NodeFlags::IS_DIR)
    }
    pub fn is_pseudo(&self) -> bool {
        self.flags
            .intersects(NodeFlags::IS_PSEUDO_FREE | NodeFlags::IS_PSEUDO_UNK)
    }
}

#[derive(Default)]
pub(crate) struct PagedStringArena {
    pages: Vec<Vec<u8>>,
}

impl PagedStringArena {
    pub fn put(&mut self, name: &str) -> (u32, u16) {
        let len = u16::try_from(name.len()).expect("filename length exceeds arena limit");
        if self
            .pages
            .last()
            .is_none_or(|p| p.len() + name.len() > PAGE_SIZE)
        {
            assert!(self.pages.len() < 1024, "filename arena exceeds 4 GiB");
            self.pages.push(Vec::new());
        }
        let base = (self.pages.len() as u32 - 1) << PAGE_BITS;
        let page = self.pages.last_mut().unwrap();
        let offset = base | page.len() as u32;
        let required = page.len() + name.len();
        if required > page.capacity() {
            page.reserve_exact(required.next_power_of_two().max(4096) - page.len());
        }
        page.extend_from_slice(name.as_bytes());
        (offset, len)
    }

    pub fn get(&self, offset: u32, len: u16) -> &str {
        let page = &self.pages[(offset >> PAGE_BITS) as usize];
        let start = offset as usize & (PAGE_SIZE - 1);
        std::str::from_utf8(&page[start..start + len as usize]).unwrap()
    }

    pub fn append(&mut self, mut other: Self) -> u32 {
        assert!(
            self.pages.len() + other.pages.len() <= 1024,
            "filename arena exceeds 4 GiB"
        );
        let base = (self.pages.len() as u32) << PAGE_BITS;
        self.pages.append(&mut other.pages);
        base
    }
}
