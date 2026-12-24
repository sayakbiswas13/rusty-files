//! The in-memory index of one volume: struct-of-arrays, names in one contiguous pool.
//!
//! * Names are stored as **WTF-8** (see [`crate::wtf8`]) in `names`; a second pool `folded` holds the case-folded
//!   form at the same offsets, which is what search scans.
//! * Every entry is identified by its NTFS file-reference number (FRN: 48-bit record number plus 16-bit sequence
//!   number). The parent is stored as an FRN; paths are built on demand by walking parents.
//! * A deleted entry leaves a tombstone slot that is reused by later inserts. [`Index::compact`] removes tombstones
//!   and dead name bytes; slots are **not** stable across `compact`.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::path::PathBuf;

use crate::usn::JournalState;
use crate::wtf8;

/// Position of an entry in the index arrays.
pub type Slot = u32;

/// FRN value stored in a slot whose entry was removed.
pub const TOMBSTONE: u64 = u64::MAX;
/// `FILE_ATTRIBUTE_DIRECTORY`.
pub const ATTR_DIRECTORY: u32 = 0x10;
/// `FILE_ATTRIBUTE_REPARSE_POINT`.
pub const ATTR_REPARSE_POINT: u32 = 0x400;
/// Longest parent chain followed when building a path. Longer chains (or cycles) yield `None`.
pub const MAX_DEPTH: usize = 1024;
/// Root FRN of a normal NTFS volume (record 5, sequence 5).
pub const NTFS_ROOT_FRN: u64 = 0x0005_0000_0000_0005;
/// Mask selecting the record number of an FRN.
pub const FRN_RECORD_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

/// How the index was built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexSource {
    /// From the NTFS MFT (directly or through the service). FRNs are real; USN updates apply.
    Mft,
    /// From a directory walk. FRNs are synthetic; USN updates do not apply.
    Scan,
}

/// One entry to insert.
#[derive(Clone, Copy, Debug)]
pub struct NewEntry<'a> {
    pub frn: u64,
    pub parent: u64,
    /// WTF-8 name, at most `u16::MAX` bytes.
    pub name: &'a [u8],
    pub size: u64,
    /// Last write time as a Windows FILETIME (100 ns ticks since 1601-01-01 UTC).
    pub mtime: i64,
    pub attrs: u32,
}

/// FRNs are already well distributed in their low bits; one multiply is enough.
#[derive(Default, Clone)]
pub(crate) struct FrnHasher(u64);

impl Hasher for FrnHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    fn write_u64(&mut self, v: u64) {
        let h = v.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = h ^ (h >> 32);
    }
}

pub(crate) type FrnMap = HashMap<u64, Slot, BuildHasherDefault<FrnHasher>>;

/// Index of one volume.
#[derive(Clone)]
pub struct Index {
    pub(crate) root_path: String,
    pub(crate) root_frn: u64,
    pub(crate) source: IndexSource,
    pub(crate) journal: Option<JournalState>,
    pub(crate) names: Vec<u8>,
    pub(crate) folded: Vec<u8>,
    pub(crate) name_off: Vec<u32>,
    pub(crate) name_len: Vec<u16>,
    pub(crate) frn: Vec<u64>,
    pub(crate) parent: Vec<u64>,
    pub(crate) size: Vec<u64>,
    pub(crate) mtime: Vec<i64>,
    pub(crate) attrs: Vec<u32>,
    pub(crate) by_frn: FrnMap,
    free: Vec<Slot>,
    dead_name_bytes: usize,
}

impl std::fmt::Debug for Index {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Index")
            .field("root_path", &self.root_path)
            .field("source", &self.source)
            .field("entries", &self.len())
            .field("journal", &self.journal)
            .finish()
    }
}

impl Index {
    /// Creates an empty index. `root_path` is the volume root such as `C:\`; a trailing backslash is added if
    /// missing.
    pub fn new(root_path: &str, root_frn: u64, source: IndexSource) -> Self {
        let mut root_path = root_path.to_owned();
        if !root_path.ends_with('\\') && !root_path.ends_with('/') {
            root_path.push('\\');
        }
        Self {
            root_path,
            root_frn,
            source,
            journal: None,
            names: Vec::new(),
            folded: Vec::new(),
            name_off: Vec::new(),
            name_len: Vec::new(),
            frn: Vec::new(),
            parent: Vec::new(),
            size: Vec::new(),
            mtime: Vec::new(),
            attrs: Vec::new(),
            by_frn: FrnMap::default(),
            free: Vec::new(),
            dead_name_bytes: 0,
        }
    }

    /// Reserves room for `entries` more entries and `name_bytes` more name bytes.
    pub fn reserve(&mut self, entries: usize, name_bytes: usize) {
        self.names.reserve(name_bytes);
        self.folded.reserve(name_bytes);
        self.name_off.reserve(entries);
        self.name_len.reserve(entries);
        self.frn.reserve(entries);
        self.parent.reserve(entries);
        self.size.reserve(entries);
        self.mtime.reserve(entries);
        self.attrs.reserve(entries);
        self.by_frn.reserve(entries);
    }

    /// Number of live entries.
    pub fn len(&self) -> usize {
        self.by_frn.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_frn.is_empty()
    }

    /// Number of slots including tombstones. Valid slots are `0..slot_count()`.
    pub fn slot_count(&self) -> usize {
        self.frn.len()
    }

    pub fn root_path(&self) -> &str {
        &self.root_path
    }

    pub fn root_frn(&self) -> u64 {
        self.root_frn
    }

    pub(crate) fn set_root_frn(&mut self, frn: u64) {
        self.root_frn = frn;
    }

    pub fn source(&self) -> IndexSource {
        self.source
    }

    /// Journal position this index is consistent with, if it was built from the MFT.
    pub fn journal(&self) -> Option<JournalState> {
        self.journal
    }

    pub fn set_journal(&mut self, state: Option<JournalState>) {
        self.journal = state;
    }

    /// True if `slot` is in range and holds a live entry.
    pub fn is_live(&self, slot: Slot) -> bool {
        self.frn.get(slot as usize).is_some_and(|&f| f != TOMBSTONE)
    }

    /// Slot of the entry with this FRN.
    pub fn slot_of(&self, frn: u64) -> Option<Slot> {
        self.by_frn.get(&frn).copied()
    }

    /// Iterates over live slots.
    pub fn slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.frn
            .iter()
            .enumerate()
            .filter(|&(_, &f)| f != TOMBSTONE)
            .map(|(i, _)| i as Slot)
    }

    /// WTF-8 name bytes. Panics if `slot >= slot_count()`; a tombstone yields an empty name.
    pub fn name_bytes(&self, slot: Slot) -> &[u8] {
        let s = slot as usize;
        let off = self.name_off[s] as usize;
        &self.names[off..off + self.name_len[s] as usize]
    }

    /// Case-folded name bytes (same length as the name); this is what search matches against.
    pub fn folded_bytes(&self, slot: Slot) -> &[u8] {
        let s = slot as usize;
        let off = self.name_off[s] as usize;
        &self.folded[off..off + self.name_len[s] as usize]
    }

    /// Name for display (unpaired surrogates become U+FFFD).
    pub fn name(&self, slot: Slot) -> String {
        wtf8::to_string_lossy(self.name_bytes(slot))
    }

    /// Exact name as UTF-16.
    pub fn name_utf16(&self, slot: Slot) -> Vec<u16> {
        wtf8::to_utf16(self.name_bytes(slot))
    }

    pub fn frn(&self, slot: Slot) -> u64 {
        self.frn[slot as usize]
    }

    pub fn parent(&self, slot: Slot) -> u64 {
        self.parent[slot as usize]
    }

    pub fn size(&self, slot: Slot) -> u64 {
        self.size[slot as usize]
    }

    /// Last write time as a FILETIME.
    pub fn mtime(&self, slot: Slot) -> i64 {
        self.mtime[slot as usize]
    }

    pub fn attrs(&self, slot: Slot) -> u32 {
        self.attrs[slot as usize]
    }

    pub fn is_dir(&self, slot: Slot) -> bool {
        self.attrs[slot as usize] & ATTR_DIRECTORY != 0
    }

    fn store_name(&mut self, name: &[u8]) -> Option<(u32, u16)> {
        let len = u16::try_from(name.len()).ok()?;
        let off = u32::try_from(self.names.len()).ok()?;
        off.checked_add(u32::from(len))?;
        self.names.extend_from_slice(name);
        wtf8::fold_into(&mut self.folded, name);
        debug_assert_eq!(self.names.len(), self.folded.len());
        Some((off, len))
    }

    /// Inserts an entry, or replaces the entry with the same FRN. Returns `None` (index unchanged) if the name is
    /// longer than `u16::MAX` bytes, the name pool would exceed 4 GiB, the slot space is exhausted, or the FRN is
    /// the reserved tombstone value.
    pub fn insert(&mut self, e: NewEntry<'_>) -> Option<Slot> {
        if e.frn == TOMBSTONE {
            return None;
        }
        if let Some(&slot) = self.by_frn.get(&e.frn) {
            self.set_name(slot, e.name)?;
            let s = slot as usize;
            self.parent[s] = e.parent;
            self.size[s] = e.size;
            self.mtime[s] = e.mtime;
            self.attrs[s] = e.attrs;
            return Some(slot);
        }
        if self.free.is_empty() && self.frn.len() >= u32::MAX as usize {
            return None;
        }
        let (off, len) = self.store_name(e.name)?;
        let slot = if let Some(slot) = self.free.pop() {
            let s = slot as usize;
            self.name_off[s] = off;
            self.name_len[s] = len;
            self.frn[s] = e.frn;
            self.parent[s] = e.parent;
            self.size[s] = e.size;
            self.mtime[s] = e.mtime;
            self.attrs[s] = e.attrs;
            slot
        } else {
            self.name_off.push(off);
            self.name_len.push(len);
            self.frn.push(e.frn);
            self.parent.push(e.parent);
            self.size.push(e.size);
            self.mtime.push(e.mtime);
            self.attrs.push(e.attrs);
            (self.frn.len() - 1) as Slot
        };
        self.by_frn.insert(e.frn, slot);
        Some(slot)
    }

    fn set_name(&mut self, slot: Slot, name: &[u8]) -> Option<()> {
        let s = slot as usize;
        if self.name_bytes(slot) == name {
            return Some(());
        }
        let old_len = self.name_len[s] as usize;
        if name.len() <= old_len {
            // Reuse the existing bytes in place.
            let off = self.name_off[s] as usize;
            self.names[off..off + name.len()].copy_from_slice(name);
            let folded = wtf8::fold(name);
            self.folded[off..off + name.len()].copy_from_slice(&folded);
            self.name_len[s] = name.len() as u16;
            self.dead_name_bytes += old_len - name.len();
        } else {
            let (off, len) = self.store_name(name)?;
            self.name_off[s] = off;
            self.name_len[s] = len;
            self.dead_name_bytes += old_len;
        }
        Some(())
    }

    /// Renames and/or moves an existing entry. Returns false if the FRN is unknown or the name cannot be stored.
    pub fn rename(&mut self, frn: u64, new_parent: u64, new_name: &[u8]) -> bool {
        let Some(&slot) = self.by_frn.get(&frn) else {
            return false;
        };
        if self.set_name(slot, new_name).is_none() {
            return false;
        }
        self.parent[slot as usize] = new_parent;
        true
    }

    /// Removes the entry with this FRN. Children are not removed; their paths simply stop resolving until they are
    /// removed or re-parented by their own events.
    pub fn remove(&mut self, frn: u64) -> bool {
        let Some(slot) = self.by_frn.remove(&frn) else {
            return false;
        };
        let s = slot as usize;
        self.dead_name_bytes += self.name_len[s] as usize;
        self.frn[s] = TOMBSTONE;
        self.name_len[s] = 0;
        self.free.push(slot);
        true
    }

    pub fn set_size(&mut self, slot: Slot, size: u64) {
        self.size[slot as usize] = size;
    }

    pub fn set_mtime(&mut self, slot: Slot, mtime: i64) {
        self.mtime[slot as usize] = mtime;
    }

    pub fn set_attrs(&mut self, slot: Slot, attrs: u32) {
        self.attrs[slot as usize] = attrs;
    }

    /// Bytes of the name pool no longer referenced by any entry.
    pub fn dead_name_bytes(&self) -> usize {
        self.dead_name_bytes
    }

    /// Number of tombstone slots.
    pub fn tombstones(&self) -> usize {
        self.free.len()
    }

    /// Rebuilds the arrays without tombstones or dead name bytes. **Invalidates all slots.**
    pub fn compact(&mut self) {
        if self.free.is_empty() && self.dead_name_bytes == 0 {
            return;
        }
        let mut out = Index::new(&self.root_path, self.root_frn, self.source);
        out.journal = self.journal;
        out.reserve(self.len(), self.names.len().saturating_sub(self.dead_name_bytes));
        for slot in self.slots() {
            let s = slot as usize;
            out.insert(NewEntry {
                frn: self.frn[s],
                parent: self.parent[s],
                name: self.name_bytes(slot),
                size: self.size[s],
                mtime: self.mtime[s],
                attrs: self.attrs[s],
            });
        }
        *self = out;
    }

    /// Slots from `slot` up to (not including) the root, child first. `None` if a parent is missing or the chain
    /// is longer than [`MAX_DEPTH`] (which also covers cycles).
    fn chain(&self, slot: Slot) -> Option<Vec<Slot>> {
        if !self.is_live(slot) {
            return None;
        }
        let mut chain = Vec::with_capacity(16);
        let mut cur = slot;
        loop {
            if chain.len() >= MAX_DEPTH {
                return None;
            }
            chain.push(cur);
            let p = self.parent[cur as usize];
            if p == self.root_frn {
                return Some(chain);
            }
            cur = *self.by_frn.get(&p)?;
        }
    }

    /// Full path of an entry as UTF-16 (no terminator), e.g. `C:\Users\me\file.txt`.
    pub fn path_utf16(&self, slot: Slot) -> Option<Vec<u16>> {
        let chain = self.chain(slot)?;
        let mut out: Vec<u16> = self.root_path.encode_utf16().collect();
        for (i, &s) in chain.iter().rev().enumerate() {
            if i > 0 {
                out.push(u16::from(b'\\'));
            }
            wtf8::push_as_utf16(&mut out, self.name_bytes(s));
        }
        Some(out)
    }

    /// Full path of an entry. `None` if the slot is dead, a parent is missing, or the parent chain is cyclic.
    pub fn path_of(&self, slot: Slot) -> Option<PathBuf> {
        let wide = self.path_utf16(slot)?;
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            Some(PathBuf::from(std::ffi::OsString::from_wide(&wide)))
        }
        #[cfg(not(windows))]
        {
            Some(PathBuf::from(String::from_utf16_lossy(&wide)))
        }
    }

    /// Full path for display (lossy for unpaired surrogates).
    pub fn path_string(&self, slot: Slot) -> Option<String> {
        self.path_utf16(slot).map(|w| String::from_utf16_lossy(&w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e<'a>(frn: u64, parent: u64, name: &'a str, attrs: u32) -> NewEntry<'a> {
        NewEntry {
            frn,
            parent,
            name: name.as_bytes(),
            size: frn.wrapping_mul(10),
            mtime: frn as i64,
            attrs,
        }
    }

    fn sample() -> Index {
        let mut ix = Index::new("C:", 5, IndexSource::Mft);
        ix.insert(e(100, 5, "Users", ATTR_DIRECTORY));
        ix.insert(e(101, 100, "me", ATTR_DIRECTORY));
        ix.insert(e(102, 101, "Notes.TXT", 0));
        ix.insert(e(103, 999, "orphan.bin", 0));
        ix
    }

    #[test]
    fn paths_are_built_from_parents() {
        let ix = sample();
        assert_eq!(ix.root_path(), "C:\\");
        let s = ix.slot_of(102).unwrap();
        assert_eq!(ix.path_string(s).unwrap(), "C:\\Users\\me\\Notes.TXT");
        assert_eq!(ix.path_of(s).unwrap(), PathBuf::from("C:\\Users\\me\\Notes.TXT"));
        assert_eq!(ix.path_string(ix.slot_of(100).unwrap()).unwrap(), "C:\\Users");
        assert_eq!(ix.size(s), 1020);
        assert!(ix.is_dir(ix.slot_of(101).unwrap()));
        assert_eq!(ix.folded_bytes(s), b"notes.txt");
    }

    #[test]
    fn missing_parent_and_cycles_yield_none() {
        let mut ix = sample();
        assert!(ix.path_of(ix.slot_of(103).unwrap()).is_none());
        ix.insert(e(200, 201, "a", ATTR_DIRECTORY));
        ix.insert(e(201, 200, "b", ATTR_DIRECTORY));
        ix.insert(e(202, 202, "self", ATTR_DIRECTORY));
        assert!(ix.path_of(ix.slot_of(200).unwrap()).is_none());
        assert!(ix.path_of(ix.slot_of(202).unwrap()).is_none());
        assert!(ix.path_of(9999).is_none());
    }

    #[test]
    fn remove_reuses_slots_and_compact_keeps_entries() {
        let mut ix = sample();
        let s = ix.slot_of(102).unwrap();
        assert!(ix.remove(102));
        assert!(!ix.remove(102));
        assert!(!ix.is_live(s));
        assert_eq!(ix.len(), 3);
        assert!(ix.path_of(s).is_none());
        let s2 = ix.insert(e(300, 101, "new-file-with-longer-name.txt", 0)).unwrap();
        assert_eq!(s, s2);
        assert!(ix.rename(300, 100, b"x.txt"));
        assert_eq!(ix.path_string(s2).unwrap(), "C:\\Users\\x.txt");
        assert!(ix.rename(300, 100, b"a-much-much-longer-name-than-before.txt"));
        assert_eq!(ix.name(s2), "a-much-much-longer-name-than-before.txt");
        assert!(ix.dead_name_bytes() > 0);
        ix.remove(103);
        ix.compact();
        assert_eq!(ix.len(), 3);
        assert_eq!(ix.slot_count(), 3);
        assert_eq!(ix.dead_name_bytes(), 0);
        let s3 = ix.slot_of(300).unwrap();
        assert_eq!(
            ix.path_string(s3).unwrap(),
            "C:\\Users\\a-much-much-longer-name-than-before.txt"
        );
    }

    #[test]
    fn insert_same_frn_replaces() {
        let mut ix = sample();
        let before = ix.len();
        ix.insert(e(102, 100, "moved.txt", 0));
        assert_eq!(ix.len(), before);
        assert_eq!(
            ix.path_string(ix.slot_of(102).unwrap()).unwrap(),
            "C:\\Users\\moved.txt"
        );
        assert!(ix.insert(e(TOMBSTONE, 5, "bad", 0)).is_none());
        let long = vec![b'a'; 70_000];
        assert!(
            ix.insert(NewEntry {
                frn: 7,
                parent: 5,
                name: &long,
                size: 0,
                mtime: 0,
                attrs: 0
            })
            .is_none()
        );
        assert_eq!(ix.len(), before);
    }
}
