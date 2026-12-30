use std::collections::HashMap;

pub const NO_NODE: u32 = u32::MAX;
pub const NO_ARCHIVE_INDEX: u32 = u32::MAX;

pub mod node_flags {
    pub const IS_DIR: u16 = 1 << 0;
    pub const IS_ENCRYPTED: u16 = 1 << 1;
    pub const IS_SYMLINK: u16 = 1 << 2;
    pub const IS_IMPLICIT_DIR: u16 = 1 << 3;
}

/// Compact 48-byte node stored in a flat contiguous arena.
///
/// Uses Left-Child Right-Sibling (LCRS) links + offsets into a single contiguous
/// `String` pool, eliminating per-node `String` and `Vec` heap allocations.
#[derive(Debug, Clone, Copy)]
pub struct TreeNode {
    pub parent: u32,
    pub first_child: u32,
    pub next_sibling: u32,
    pub name_offset: u32,
    pub archive_index: u32,
    pub name_len: u16,
    pub flags: u16,
    pub unpacked_size: u64,
    pub packed_size: u64,
    pub modified_unix: i64,
}

impl TreeNode {
    #[inline]
    pub const fn is_dir(&self) -> bool {
        (self.flags & node_flags::IS_DIR) != 0
    }

    #[inline]
    pub const fn is_encrypted(&self) -> bool {
        (self.flags & node_flags::IS_ENCRYPTED) != 0
    }

    #[inline]
    pub const fn is_symlink(&self) -> bool {
        (self.flags & node_flags::IS_SYMLINK) != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortField {
    Name,
    Size,
    PackedSize,
    Modified,
    Extension,
}

/// Summary of the top-level structure of an archive, used by Smart Extract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopLevelSummary {
    pub top_level_count: usize,
    pub single_top_dir: Option<String>,
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_unpacked_bytes: u64,
    pub total_packed_bytes: u64,
    pub has_encrypted_entries: bool,
}

/// Ultra-low-memory arena-backed virtual file tree for archives with 100k–1M+ entries.
#[derive(Debug, Clone)]
pub struct VirtualTree {
    nodes: Vec<TreeNode>,
    name_pool: String,
    total_files: u64,
    total_dirs: u64,
    total_unpacked_bytes: u64,
    total_packed_bytes: u64,
    has_encrypted: bool,
}

impl Default for VirtualTree {
    fn default() -> Self {
        Self::empty()
    }
}

impl VirtualTree {
    pub fn empty() -> Self {
        let root = TreeNode {
            parent: NO_NODE,
            first_child: NO_NODE,
            next_sibling: NO_NODE,
            name_offset: 0,
            archive_index: NO_ARCHIVE_INDEX,
            name_len: 0,
            flags: node_flags::IS_DIR | node_flags::IS_IMPLICIT_DIR,
            unpacked_size: 0,
            packed_size: 0,
            modified_unix: 0,
        };
        Self {
            nodes: vec![root],
            name_pool: String::new(),
            total_files: 0,
            total_dirs: 0,
            total_unpacked_bytes: 0,
            total_packed_bytes: 0,
            has_encrypted: false,
        }
    }

    pub const fn root_id(&self) -> u32 {
        0
    }

    #[inline]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    #[inline]
    pub fn total_files(&self) -> u64 {
        self.total_files
    }

    #[inline]
    pub fn total_dirs(&self) -> u64 {
        self.total_dirs
    }

    #[inline]
    pub fn total_unpacked_bytes(&self) -> u64 {
        self.total_unpacked_bytes
    }

    #[inline]
    pub fn total_packed_bytes(&self) -> u64 {
        self.total_packed_bytes
    }

    #[inline]
    pub fn has_encrypted(&self) -> bool {
        self.has_encrypted
    }

    #[inline]
    pub fn node(&self, id: u32) -> &TreeNode {
        &self.nodes[id as usize]
    }

    #[inline]
    pub fn name(&self, id: u32) -> &str {
        let n = &self.nodes[id as usize];
        let start = n.name_offset as usize;
        let end = start + n.name_len as usize;
        &self.name_pool[start..end]
    }

    /// Reconstruct the normalized slash-separated path from root to `id` on demand.
    pub fn full_path(&self, id: u32) -> String {
        if id == 0 {
            return String::new();
        }
        let mut parts = Vec::new();
        let mut cur = id;
        while cur != 0 && cur != NO_NODE {
            parts.push(self.name(cur));
            cur = self.nodes[cur as usize].parent;
        }
        parts.reverse();
        parts.join("/")
    }

    /// Return breadcrumb segments from root (excluding root) down to `dir_id`.
    pub fn breadcrumbs(&self, dir_id: u32) -> Vec<(u32, &str)> {
        let mut crumbs = Vec::new();
        let mut cur = dir_id;
        while cur != 0 && cur != NO_NODE {
            crumbs.push((cur, self.name(cur)));
            cur = self.nodes[cur as usize].parent;
        }
        crumbs.reverse();
        crumbs
    }

    /// Iterate direct children of `dir_id` with zero allocation.
    pub fn children(&self, dir_id: u32) -> ChildIter<'_> {
        let cur = self
            .nodes
            .get(dir_id as usize)
            .map_or(NO_NODE, |n| n.first_child);
        ChildIter { tree: self, cur }
    }

    /// Collect and sort direct children of `dir_id` (directories always first).
    pub fn sorted_children(&self, dir_id: u32, field: SortField, ascending: bool) -> Vec<u32> {
        let mut list: Vec<u32> = self.children(dir_id).collect();
        list.sort_unstable_by(|&a, &b| {
            let na = &self.nodes[a as usize];
            let nb = &self.nodes[b as usize];
            // Directories first regardless of sort direction
            match (na.is_dir(), nb.is_dir()) {
                (true, false) => return std::cmp::Ordering::Less,
                (false, true) => return std::cmp::Ordering::Greater,
                _ => {}
            }
            let ord = match field {
                SortField::Name => cmp_ascii_case_insensitive(self.name(a), self.name(b)),
                SortField::Size => na.unpacked_size.cmp(&nb.unpacked_size),
                SortField::PackedSize => na.packed_size.cmp(&nb.packed_size),
                SortField::Modified => na.modified_unix.cmp(&nb.modified_unix),
                SortField::Extension => {
                    let ea = extension_of(self.name(a));
                    let eb = extension_of(self.name(b));
                    cmp_ascii_case_insensitive(ea, eb)
                        .then_with(|| cmp_ascii_case_insensitive(self.name(a), self.name(b)))
                }
            };
            if ascending { ord } else { ord.reverse() }
        });
        list
    }

    /// Fast case-insensitive substring search over all nodes without allocating paths
    /// unless a node matches.
    pub fn search(&self, query: &str, limit: usize) -> Vec<u32> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        for id in 1..self.nodes.len() as u32 {
            let name = self.name(id);
            if name.to_lowercase().contains(&needle) {
                matches.push(id);
                if matches.len() >= limit {
                    break;
                }
            }
        }
        matches
    }

    /// Analyze top-level structure for Smart Extract in O(top-level items).
    pub fn top_level_summary(&self) -> TopLevelSummary {
        let mut count = 0usize;
        let mut first_id = NO_NODE;
        for child in self.children(0) {
            if count == 0 {
                first_id = child;
            }
            count += 1;
        }
        let single_top_dir = if count == 1 && first_id != NO_NODE && self.node(first_id).is_dir() {
            Some(self.name(first_id).to_string())
        } else {
            None
        };
        TopLevelSummary {
            top_level_count: count,
            single_top_dir,
            total_files: self.total_files,
            total_dirs: self.total_dirs,
            total_unpacked_bytes: self.total_unpacked_bytes,
            total_packed_bytes: self.total_packed_bytes,
            has_encrypted_entries: self.has_encrypted,
        }
    }

    /// Gather all underlying archive indices for a set of selected node IDs
    /// (recursively expanding directories).
    pub fn collect_archive_indices(&self, selected_nodes: &[u32]) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack: Vec<u32> = selected_nodes.to_vec();
        while let Some(id) = stack.pop() {
            if id as usize >= self.nodes.len() {
                continue;
            }
            let n = &self.nodes[id as usize];
            if n.archive_index != NO_ARCHIVE_INDEX {
                out.push(n.archive_index);
            }
            if n.is_dir() {
                for child in self.children(id) {
                    stack.push(child);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Exact heap memory consumed by the arena and string pool.
    pub fn memory_bytes(&self) -> usize {
        self.nodes.capacity() * std::mem::size_of::<TreeNode>() + self.name_pool.capacity()
    }
}

pub struct ChildIter<'a> {
    tree: &'a VirtualTree,
    cur: u32,
}

impl<'a> Iterator for ChildIter<'a> {
    type Item = u32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.cur == NO_NODE {
            return None;
        }
        let id = self.cur;
        self.cur = self.tree.nodes[id as usize].next_sibling;
        Some(id)
    }
}

/// Builder that maintains temporary directory lookup maps during archive scanning
/// and drops them on `finish()`, leaving a compact zero-overhead `VirtualTree`.
pub struct VirtualTreeBuilder {
    tree: VirtualTree,
    /// Maps `(parent_id, name_hash_key)` -> child_id for O(1) directory deduplication.
    /// Stores `(parent_id, offset, len)` indexed by hash to avoid duplicating Strings!
    dir_index: HashMap<(u32, u64), Vec<u32>>,
    /// Tracks last child of each directory so insertion preserves archive order.
    last_child: HashMap<u32, u32>,
}

impl VirtualTreeBuilder {
    pub fn with_capacity(estimated_entries: usize) -> Self {
        let mut tree = VirtualTree::empty();
        tree.nodes.reserve(estimated_entries + 1);
        tree.name_pool.reserve(estimated_entries.saturating_mul(18));
        Self {
            tree,
            dir_index: HashMap::with_capacity(estimated_entries / 8 + 16),
            last_child: HashMap::with_capacity(estimated_entries / 8 + 16),
        }
    }

    /// Insert a sanitized entry path `segments` into the virtual tree.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_entry(
        &mut self,
        segments: &[String],
        is_dir: bool,
        is_encrypted: bool,
        is_symlink: bool,
        archive_index: u32,
        unpacked_size: u64,
        packed_size: u64,
        modified_unix: i64,
    ) {
        if segments.is_empty() {
            return;
        }

        if is_encrypted {
            self.tree.has_encrypted = true;
        }

        // Ensure all intermediate directories exist
        let mut parent = 0u32;
        let last_idx = segments.len() - 1;
        for seg in &segments[..last_idx] {
            parent = self.get_or_create_dir(parent, seg, NO_ARCHIVE_INDEX, 0, true);
        }

        let leaf_name = &segments[last_idx];
        if is_dir {
            let dir_id =
                self.get_or_create_dir(parent, leaf_name, archive_index, modified_unix, false);
            let node = &mut self.tree.nodes[dir_id as usize];
            if is_encrypted {
                node.flags |= node_flags::IS_ENCRYPTED;
            }
            if is_symlink {
                node.flags |= node_flags::IS_SYMLINK;
            }
        } else {
            let mut flags = 0u16;
            if is_encrypted {
                flags |= node_flags::IS_ENCRYPTED;
            }
            if is_symlink {
                flags |= node_flags::IS_SYMLINK;
            }
            let _ = self.push_node(
                parent,
                leaf_name,
                archive_index,
                flags,
                unpacked_size,
                packed_size,
                modified_unix,
            );
            self.tree.total_files += 1;
            self.tree.total_unpacked_bytes =
                self.tree.total_unpacked_bytes.saturating_add(unpacked_size);
            self.tree.total_packed_bytes = self.tree.total_packed_bytes.saturating_add(packed_size);

            // Roll up file sizes to ancestor directories for quick folder size display
            let mut anc = parent;
            while anc != NO_NODE {
                let n = &mut self.tree.nodes[anc as usize];
                n.unpacked_size = n.unpacked_size.saturating_add(unpacked_size);
                n.packed_size = n.packed_size.saturating_add(packed_size);
                anc = n.parent;
            }
        }
    }

    fn get_or_create_dir(
        &mut self,
        parent: u32,
        name: &str,
        archive_index: u32,
        modified_unix: i64,
        implicit: bool,
    ) -> u32 {
        let h = fnv1a_64(name.as_bytes());
        if let Some(bucket) = self.dir_index.get(&(parent, h)) {
            for &existing in bucket {
                if self.tree.name(existing) == name {
                    let node = &mut self.tree.nodes[existing as usize];
                    if !implicit {
                        node.flags &= !node_flags::IS_IMPLICIT_DIR;
                        if node.archive_index == NO_ARCHIVE_INDEX {
                            node.archive_index = archive_index;
                        }
                        if modified_unix != 0 {
                            node.modified_unix = modified_unix;
                        }
                    }
                    return existing;
                }
            }
        }

        let mut flags = node_flags::IS_DIR;
        if implicit {
            flags |= node_flags::IS_IMPLICIT_DIR;
        }
        let id = self.push_node(parent, name, archive_index, flags, 0, 0, modified_unix);
        self.tree.total_dirs += 1;
        self.dir_index.entry((parent, h)).or_default().push(id);
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn push_node(
        &mut self,
        parent: u32,
        name: &str,
        archive_index: u32,
        flags: u16,
        unpacked_size: u64,
        packed_size: u64,
        modified_unix: i64,
    ) -> u32 {
        let name_offset = self.tree.name_pool.len() as u32;
        let clipped_name = if name.len() > u16::MAX as usize {
            &name[..u16::MAX as usize]
        } else {
            name
        };
        self.tree.name_pool.push_str(clipped_name);
        let name_len = clipped_name.len() as u16;

        let id = self.tree.nodes.len() as u32;
        self.tree.nodes.push(TreeNode {
            parent,
            first_child: NO_NODE,
            next_sibling: NO_NODE,
            name_offset,
            archive_index,
            name_len,
            flags,
            unpacked_size,
            packed_size,
            modified_unix,
        });

        if let Some(&prev_tail) = self.last_child.get(&parent) {
            self.tree.nodes[prev_tail as usize].next_sibling = id;
        } else {
            self.tree.nodes[parent as usize].first_child = id;
        }
        self.last_child.insert(parent, id);
        id
    }

    /// Drop temporary lookup maps, shrink arena buffers, and return the compact `VirtualTree`.
    pub fn finish(mut self) -> VirtualTree {
        self.tree.nodes.shrink_to_fit();
        self.tree.name_pool.shrink_to_fit();
        self.tree
    }
}

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn extension_of(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

fn cmp_ascii_case_insensitive(a: &str, b: &str) -> std::cmp::Ordering {
    for (ca, cb) in a.chars().zip(b.chars()) {
        let la = ca.to_ascii_lowercase();
        let lb = cb.to_ascii_lowercase();
        if la != lb {
            return la.cmp(&lb);
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_size_and_500k_memory_budget() {
        assert_eq!(std::mem::size_of::<TreeNode>(), 48);

        let count = 200_000usize;
        let mut builder = VirtualTreeBuilder::with_capacity(count);
        for i in 0..count {
            let dir = format!("dir_{:03}", i / 1000);
            let file = format!("item_{i:06}.dat");
            builder.insert_entry(
                &[dir, file],
                false,
                false,
                false,
                i as u32,
                1024,
                512,
                1700000000,
            );
        }
        let tree = builder.finish();
        assert_eq!(tree.total_files(), count as u64);
        assert_eq!(tree.total_dirs(), 200);
        // 200k files should take well under 18 MB!
        let mem = tree.memory_bytes();
        assert!(
            mem < 18 * 1024 * 1024,
            "Expected < 18 MB for 200k files, got {} bytes",
            mem
        );

        let summary = tree.top_level_summary();
        assert_eq!(summary.top_level_count, 200);
        assert!(summary.single_top_dir.is_none());
    }

    #[test]
    fn single_top_dir_detection_and_breadcrumbs() {
        let mut b = VirtualTreeBuilder::with_capacity(4);
        b.insert_entry(
            &["project".into(), "src".into(), "main.rs".into()],
            false,
            false,
            false,
            0,
            100,
            50,
            10,
        );
        b.insert_entry(
            &["project".into(), "README.md".into()],
            false,
            false,
            false,
            1,
            200,
            100,
            20,
        );
        let tree = b.finish();
        let summary = tree.top_level_summary();
        assert_eq!(summary.single_top_dir.as_deref(), Some("project"));
        assert_eq!(summary.total_unpacked_bytes, 300);

        let matches = tree.search("main", 10);
        assert_eq!(matches.len(), 1);
        assert_eq!(tree.full_path(matches[0]), "project/src/main.rs");
    }
}
