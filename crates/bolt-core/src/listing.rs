//! Compact storage for one folder's entries.
//!
//! All names live in one UTF-16 pool; each entry is a fixed 32-byte record
//! pointing into it. There is no per-file heap allocation.

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_ARCHIVE: u32 = 0x20;
pub const ATTR_OFFLINE: u32 = 0x1000;
pub const ATTR_REPARSE_POINT: u32 = 0x400;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

pub const REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
pub const REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Entry {
    pub size: u64,
    /// Last write time as a Windows FILETIME (100 ns ticks since 1601, UTC).
    pub modified: i64,
    /// Creation time as a FILETIME; 0 when it is not known (items inside an archive).
    pub created: i64,
    pub name_off: u32,
    pub attrs: u32,
    /// Reparse tag, or 0 when the entry is not a reparse point.
    pub reparse_tag: u32,
    pub name_len: u16,
    /// Offset inside the name where the extension starts (after the dot);
    /// equals `name_len` when there is none.
    pub ext_off: u16,
}

const _: () = assert!(std::mem::size_of::<Entry>() == 40);

impl Entry {
    #[inline]
    pub fn is_dir(&self) -> bool {
        self.attrs & ATTR_DIRECTORY != 0
    }
    #[inline]
    pub fn is_hidden(&self) -> bool {
        self.attrs & ATTR_HIDDEN != 0
    }
    #[inline]
    pub fn is_system(&self) -> bool {
        self.attrs & ATTR_SYSTEM != 0
    }
    /// A symlink or junction. Never recursed into by default.
    #[inline]
    pub fn is_link(&self) -> bool {
        self.attrs & ATTR_REPARSE_POINT != 0
            && matches!(self.reparse_tag, REPARSE_TAG_SYMLINK | REPARSE_TAG_MOUNT_POINT)
    }
    /// A cloud placeholder whose contents are not on disk. Its data must not
    /// be opened just to list it or draw a thumbnail.
    #[inline]
    pub fn is_cloud_placeholder(&self) -> bool {
        self.attrs & (ATTR_RECALL_ON_DATA_ACCESS | ATTR_RECALL_ON_OPEN | ATTR_OFFLINE) != 0
    }
}

#[derive(Clone, Default, Debug)]
pub struct Listing {
    names: Vec<u16>,
    entries: Vec<Entry>,
}

impl Listing {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(entries: usize) -> Self {
        Self {
            names: Vec::with_capacity(entries * 16),
            entries: Vec::with_capacity(entries),
        }
    }

    pub fn push(&mut self, name: &[u16], size: u64, modified: i64, attrs: u32, reparse_tag: u32) {
        let name = &name[..name.len().min(u16::MAX as usize)];
        let is_dir = attrs & ATTR_DIRECTORY != 0;
        let ext_off = if is_dir {
            name.len()
        } else {
            match name.iter().rposition(|&c| c == b'.' as u16) {
                // A leading dot (".gitignore") is a name, not an extension.
                Some(p) if p > 0 => p + 1,
                _ => name.len(),
            }
        };
        let name_off = self.names.len() as u32;
        self.names.extend_from_slice(name);
        self.entries.push(Entry {
            size,
            modified,
            created: 0,
            name_off,
            attrs,
            reparse_tag,
            name_len: name.len() as u16,
            ext_off: ext_off as u16,
        });
    }

    /// Sets the creation time of the entry pushed last.
    pub fn stamp_created(&mut self, created: i64) {
        if let Some(entry) = self.entries.last_mut() {
            entry.created = created;
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    #[inline]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    #[inline]
    pub fn entry(&self, i: usize) -> &Entry {
        &self.entries[i]
    }
    #[inline]
    pub fn name(&self, i: usize) -> &[u16] {
        let e = &self.entries[i];
        &self.names[e.name_off as usize..e.name_off as usize + e.name_len as usize]
    }
    #[inline]
    pub fn ext(&self, i: usize) -> &[u16] {
        let e = &self.entries[i];
        &self.name(i)[e.ext_off as usize..]
    }
    pub fn name_string(&self, i: usize) -> String {
        String::from_utf16_lossy(self.name(i))
    }
    /// Bytes held by this listing (for memory reporting).
    pub fn heap_bytes(&self) -> usize {
        self.names.capacity() * 2 + self.entries.capacity() * std::mem::size_of::<Entry>()
    }
    pub fn find_name(&self, name: &[u16]) -> Option<usize> {
        (0..self.len()).find(|&i| self.name(i) == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn stores_names_and_extensions() {
        let mut l = Listing::new();
        l.push(&w("photo.final.PNG"), 10, 0, 0, 0);
        l.push(&w(".gitignore"), 1, 0, 0, 0);
        l.push(&w("folder.d"), 0, 0, ATTR_DIRECTORY, 0);
        l.push(&w("README"), 0, 0, 0, 0);
        assert_eq!(l.name_string(0), "photo.final.PNG");
        assert_eq!(String::from_utf16_lossy(l.ext(0)), "PNG");
        assert_eq!(l.ext(1).len(), 0);
        assert_eq!(l.ext(2).len(), 0);
        assert_eq!(l.ext(3).len(), 0);
        assert!(l.entry(2).is_dir());
    }
}
