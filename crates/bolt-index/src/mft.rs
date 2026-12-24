//! Parser for raw NTFS FILE records (MFT entries) and a builder that turns them into an [`Index`].
//!
//! Everything here works on byte slices and is bounds-checked: malformed input yields an error or is skipped,
//! never a panic or an out-of-bounds read. Reading the bytes from a volume lives in [`crate::volume`].

use std::collections::HashMap;

use crate::index::{ATTR_DIRECTORY, FRN_RECORD_MASK, Index, IndexSource, NTFS_ROOT_FRN, NewEntry};
use crate::wtf8;

/// Update-sequence stride. NTFS protects every 512 bytes of a record regardless of the physical sector size.
pub const FIXUP_STRIDE: usize = 512;
/// MFT record number of the volume root directory.
pub const ROOT_RECORD: u64 = 5;
/// MFT record number of `$Extend`.
const EXTEND_RECORD: u64 = 11;
/// Record numbers below this are NTFS metafiles (`$MFT`, `$Bitmap`, ...) or reserved; only the root is of interest.
const FIRST_USER_RECORD: u64 = 24;

pub const ATTR_STANDARD_INFORMATION: u32 = 0x10;
pub const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
pub const ATTR_FILE_NAME: u32 = 0x30;
pub const ATTR_DATA: u32 = 0x80;
const ATTR_END: u32 = 0xFFFF_FFFF;

const FLAG_IN_USE: u16 = 0x1;
const FLAG_DIRECTORY: u16 = 0x2;

/// `$FILE_NAME` namespaces.
const NS_POSIX: u8 = 0;
const NS_WIN32: u8 = 1;
const NS_DOS: u8 = 2;
const NS_WIN32_AND_DOS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MftError {
    /// The buffer is too short to be a FILE record.
    TooShort,
    /// The record does not start with `FILE` (unused or never-initialised records start with zeros or `BAAD`).
    NotFileRecord,
    /// The update sequence array is out of bounds or inconsistent.
    BadFixup,
    /// A sector's tail does not match the update sequence number (torn write).
    TornRecord,
    /// A data-run list is malformed.
    BadDataRuns,
}

impl std::fmt::Display for MftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for MftError {}

fn u16_at(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off.checked_add(4)?)?.try_into().ok()?))
}

fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off.checked_add(8)?)?.try_into().ok()?))
}

/// Verifies and undoes the update sequence ("fixups") of one FILE record in place.
pub fn apply_fixups(record: &mut [u8]) -> Result<(), MftError> {
    if record.len() < 48 {
        return Err(MftError::TooShort);
    }
    if &record[..4] != b"FILE" {
        return Err(MftError::NotFileRecord);
    }
    let usa_off = u16_at(record, 4).ok_or(MftError::BadFixup)? as usize;
    let usa_count = u16_at(record, 6).ok_or(MftError::BadFixup)? as usize;
    if usa_count < 2 {
        return Err(MftError::BadFixup);
    }
    let sectors = usa_count - 1;
    let usa_end = usa_off.checked_add(usa_count * 2).ok_or(MftError::BadFixup)?;
    // The array must sit after the fixed header fields it describes and inside the first protected stride.
    if usa_off < 0x2A || usa_end > FIXUP_STRIDE - 2 || sectors * FIXUP_STRIDE > record.len() {
        return Err(MftError::BadFixup);
    }
    let usn = [record[usa_off], record[usa_off + 1]];
    for i in 1..=sectors {
        let tail = i * FIXUP_STRIDE - 2;
        if record[tail..tail + 2] != usn {
            return Err(MftError::TornRecord);
        }
    }
    for i in 1..=sectors {
        let tail = i * FIXUP_STRIDE - 2;
        let src = usa_off + i * 2;
        record[tail] = record[src];
        record[tail + 1] = record[src + 1];
    }
    Ok(())
}

/// One attribute of a FILE record. `raw` spans the whole attribute including its header.
#[derive(Clone, Copy, Debug)]
pub struct Attribute<'a> {
    pub type_code: u32,
    pub non_resident: bool,
    /// Length of the attribute's own name in UTF-16 units (0 for the unnamed stream).
    pub name_len: u8,
    pub raw: &'a [u8],
}

impl<'a> Attribute<'a> {
    /// Value of a resident attribute.
    pub fn resident_value(&self) -> Option<&'a [u8]> {
        if self.non_resident {
            return None;
        }
        let len = u32_at(self.raw, 0x10)? as usize;
        let off = u16_at(self.raw, 0x14)? as usize;
        self.raw.get(off..off.checked_add(len)?)
    }

    /// First VCN covered by this piece of a non-resident attribute.
    pub fn start_vcn(&self) -> Option<u64> {
        if !self.non_resident {
            return None;
        }
        u64_at(self.raw, 0x10)
    }

    /// Real (logical) size of a non-resident attribute. Only meaningful in the piece whose `start_vcn` is 0.
    pub fn non_resident_size(&self) -> Option<u64> {
        if !self.non_resident {
            return None;
        }
        u64_at(self.raw, 0x30)
    }

    /// Encoded data runs of a non-resident attribute.
    pub fn run_bytes(&self) -> Option<&'a [u8]> {
        if !self.non_resident {
            return None;
        }
        let off = u16_at(self.raw, 0x20)? as usize;
        self.raw.get(off..)
    }
}

/// Iterator over the attributes of a FILE record whose fixups have been applied. Stops at the end marker or at
/// the first malformed attribute header.
pub struct Attributes<'a> {
    record: &'a [u8],
    off: usize,
    end: usize,
}

/// Returns the attributes of a record (fixups must already be applied). Yields nothing for a non-FILE buffer.
pub fn attributes(record: &[u8]) -> Attributes<'_> {
    let valid = record.len() >= 48 && &record[..4] == b"FILE";
    let first = if valid {
        u16_at(record, 0x14).unwrap_or(0) as usize
    } else {
        usize::MAX
    };
    let used = if valid {
        u32_at(record, 0x18).unwrap_or(0) as usize
    } else {
        0
    };
    Attributes {
        record,
        off: first,
        end: used.min(record.len()),
    }
}

impl<'a> Iterator for Attributes<'a> {
    type Item = Attribute<'a>;

    fn next(&mut self) -> Option<Attribute<'a>> {
        let window = self.record.get(..self.end)?;
        let type_code = u32_at(window, self.off)?;
        if type_code == ATTR_END {
            return None;
        }
        let len = u32_at(window, self.off.checked_add(4)?)? as usize;
        if len < 0x18 || !len.is_multiple_of(8) {
            return None;
        }
        let raw = window.get(self.off..self.off.checked_add(len)?)?;
        self.off += len;
        Some(Attribute {
            type_code,
            non_resident: raw[8] != 0,
            name_len: raw[9],
            raw,
        })
    }
}

/// The interesting parts of one FILE record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedRecord<'a> {
    /// Sequence number in the top 16 bits, record number in the low 48.
    pub frn: u64,
    /// For an extension record: the FRN of its base record. 0 for a base record.
    pub base_frn: u64,
    pub in_use: bool,
    pub is_dir: bool,
    /// File attributes from `$STANDARD_INFORMATION`, with `FILE_ATTRIBUTE_DIRECTORY` added for directories.
    pub attrs: u32,
    /// Last write time (FILETIME) from `$STANDARD_INFORMATION`, else from `$FILE_NAME`, else 0.
    pub mtime: i64,
    /// Best name found in this record: Win32 or Win32+DOS preferred, then POSIX, then DOS-only (8.3).
    pub name: Option<ParsedName<'a>>,
    /// Size of the unnamed `$DATA` stream if this record holds its first piece.
    pub data_size: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedName<'a> {
    /// FRN of the parent directory.
    pub parent: u64,
    pub namespace: u8,
    /// Name as UTF-16LE bytes, borrowed from the record.
    pub utf16le: &'a [u8],
}

fn namespace_rank(ns: u8) -> u8 {
    match ns {
        NS_WIN32 | NS_WIN32_AND_DOS => 3,
        NS_POSIX => 2,
        NS_DOS => 1,
        _ => 0,
    }
}

/// Parses a FILE record whose fixups have already been applied (see [`apply_fixups`]).
/// `record_number` is the record's position in the MFT.
pub fn parse_record(record: &[u8], record_number: u64) -> Result<ParsedRecord<'_>, MftError> {
    if record.len() < 48 {
        return Err(MftError::TooShort);
    }
    if &record[..4] != b"FILE" {
        return Err(MftError::NotFileRecord);
    }
    let sequence = u16_at(record, 0x10).ok_or(MftError::TooShort)?;
    let flags = u16_at(record, 0x16).ok_or(MftError::TooShort)?;
    let base_frn = u64_at(record, 0x20).ok_or(MftError::TooShort)?;
    let is_dir = flags & FLAG_DIRECTORY != 0;
    let mut out = ParsedRecord {
        frn: (u64::from(sequence) << 48) | (record_number & FRN_RECORD_MASK),
        base_frn,
        in_use: flags & FLAG_IN_USE != 0,
        is_dir,
        attrs: if is_dir { ATTR_DIRECTORY } else { 0 },
        mtime: 0,
        name: None,
        data_size: None,
    };
    let mut have_std_info = false;
    let mut best_rank = 0u8;
    for attr in attributes(record) {
        match attr.type_code {
            ATTR_STANDARD_INFORMATION => {
                if let Some(v) = attr.resident_value()
                    && let (Some(mtime), Some(attrs)) = (u64_at(v, 0x08), u32_at(v, 0x20))
                {
                    out.mtime = mtime as i64;
                    out.attrs = attrs | if is_dir { ATTR_DIRECTORY } else { 0 };
                    have_std_info = true;
                }
            }
            ATTR_FILE_NAME => {
                let Some(v) = attr.resident_value() else { continue };
                let (Some(parent), Some(fn_mtime)) = (u64_at(v, 0), u64_at(v, 0x10)) else {
                    continue;
                };
                let (Some(&chars), Some(&ns)) = (v.get(0x40), v.get(0x41)) else {
                    continue;
                };
                let Some(name) = v.get(0x42..0x42 + usize::from(chars) * 2) else {
                    continue;
                };
                let rank = namespace_rank(ns);
                if rank > best_rank && !name.is_empty() {
                    best_rank = rank;
                    out.name = Some(ParsedName {
                        parent,
                        namespace: ns,
                        utf16le: name,
                    });
                    if !have_std_info {
                        out.mtime = fn_mtime as i64;
                    }
                }
            }
            ATTR_DATA if attr.name_len == 0 => {
                if attr.non_resident {
                    if attr.start_vcn() == Some(0) {
                        out.data_size = attr.non_resident_size();
                    }
                } else if let Some(v) = attr.resident_value() {
                    out.data_size = Some(v.len() as u64);
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// One run of clusters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// Starting logical cluster number, or `None` for a sparse (unallocated) run.
    pub lcn: Option<u64>,
    pub clusters: u64,
}

/// Upper bound on the number of runs accepted from one attribute.
const MAX_RUNS: usize = 1 << 20;

/// Decodes an NTFS data-run list ("mapping pairs").
pub fn decode_runs(bytes: &[u8]) -> Result<Vec<Run>, MftError> {
    let mut runs = Vec::new();
    let mut pos = 0usize;
    let mut lcn: i64 = 0;
    loop {
        let Some(&header) = bytes.get(pos) else {
            return Err(MftError::BadDataRuns);
        };
        if header == 0 {
            return Ok(runs);
        }
        let len_size = usize::from(header & 0x0F);
        let off_size = usize::from(header >> 4);
        if len_size == 0 || len_size > 8 || off_size > 8 || runs.len() >= MAX_RUNS {
            return Err(MftError::BadDataRuns);
        }
        pos += 1;
        let len_bytes = bytes.get(pos..pos + len_size).ok_or(MftError::BadDataRuns)?;
        pos += len_size;
        let off_bytes = bytes.get(pos..pos + off_size).ok_or(MftError::BadDataRuns)?;
        pos += off_size;
        let mut clusters = 0u64;
        for (i, &b) in len_bytes.iter().enumerate() {
            clusters |= u64::from(b) << (8 * i);
        }
        if clusters == 0 || clusters > i64::MAX as u64 {
            return Err(MftError::BadDataRuns);
        }
        if off_size == 0 {
            runs.push(Run { lcn: None, clusters });
            continue;
        }
        let mut delta = 0u64;
        for (i, &b) in off_bytes.iter().enumerate() {
            delta |= u64::from(b) << (8 * i);
        }
        // Sign-extend from the top bit of the last byte.
        if off_size < 8 && off_bytes[off_size - 1] & 0x80 != 0 {
            delta |= u64::MAX << (8 * off_size);
        }
        lcn = lcn.checked_add(delta as i64).ok_or(MftError::BadDataRuns)?;
        if lcn < 0 {
            return Err(MftError::BadDataRuns);
        }
        runs.push(Run {
            lcn: Some(lcn as u64),
            clusters,
        });
    }
}

/// One entry of an `$ATTRIBUTE_LIST`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttrListEntry {
    pub type_code: u32,
    pub name_len: u8,
    pub start_vcn: u64,
    /// FRN of the record holding this attribute piece.
    pub segment: u64,
}

/// Parses the value of an `$ATTRIBUTE_LIST` attribute. Stops at the first malformed entry.
pub fn parse_attribute_list(value: &[u8]) -> Vec<AttrListEntry> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while let (Some(type_code), Some(len)) = (u32_at(value, off), u16_at(value, off + 4)) {
        let len = len as usize;
        if len < 0x1A || off + len > value.len() {
            break;
        }
        let (Some(start_vcn), Some(segment)) = (u64_at(value, off + 8), u64_at(value, off + 0x10)) else {
            break;
        };
        out.push(AttrListEntry {
            type_code,
            name_len: value[off + 6],
            start_vcn,
            segment,
        });
        off += len;
    }
    out
}

struct ExtInfo {
    name: Option<(u64, u8, Vec<u8>)>,
    data_size: Option<u64>,
}

struct Nameless {
    frn: u64,
    attrs: u32,
    mtime: i64,
    size: u64,
}

/// Counters reported by [`MftBuilder`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MftStats {
    pub records_seen: u64,
    pub records_unused: u64,
    pub records_bad: u64,
    pub extension_records: u64,
}

/// Builds an [`Index`] from FILE records pushed in any order.
///
/// Limits: a file with several hard links is indexed once, under the first Win32 name found in its base record
/// (or, failing that, in an extension record). Alternate data streams and metafiles are not indexed.
pub struct MftBuilder {
    index: Index,
    ext: HashMap<u64, ExtInfo>,
    nameless: Vec<Nameless>,
    scratch: Vec<u8>,
    stats: MftStats,
}

impl MftBuilder {
    /// `root_path` is the volume root, e.g. `C:\`.
    pub fn new(root_path: &str) -> Self {
        Self {
            index: Index::new(root_path, NTFS_ROOT_FRN, IndexSource::Mft),
            ext: HashMap::new(),
            nameless: Vec::new(),
            scratch: Vec::new(),
            stats: MftStats::default(),
        }
    }

    pub fn reserve(&mut self, entries: usize) {
        self.index.reserve(entries, entries.saturating_mul(16));
    }

    pub fn stats(&self) -> MftStats {
        self.stats
    }

    /// Applies fixups to a raw record, parses it and adds it. Returns false if the record was unusable.
    pub fn push_raw(&mut self, record: &mut [u8], record_number: u64) -> bool {
        self.stats.records_seen += 1;
        match apply_fixups(record) {
            Ok(()) => {}
            Err(MftError::NotFileRecord) => {
                self.stats.records_unused += 1;
                return false;
            }
            Err(_) => {
                self.stats.records_bad += 1;
                return false;
            }
        }
        match parse_record(record, record_number) {
            Ok(rec) => {
                self.push(&rec);
                true
            }
            Err(_) => {
                self.stats.records_bad += 1;
                false
            }
        }
    }

    /// Adds one parsed record.
    pub fn push(&mut self, rec: &ParsedRecord<'_>) {
        if !rec.in_use {
            self.stats.records_unused += 1;
            return;
        }
        if rec.base_frn != 0 {
            self.stats.extension_records += 1;
            if rec.name.is_none() && rec.data_size.is_none() {
                return;
            }
            let info = self.ext.entry(rec.base_frn).or_insert(ExtInfo {
                name: None,
                data_size: None,
            });
            if let Some(n) = rec.name {
                let better = info
                    .name
                    .as_ref()
                    .is_none_or(|(_, ns, _)| namespace_rank(n.namespace) > namespace_rank(*ns));
                if better {
                    let mut w = Vec::new();
                    wtf8::push_utf16le_bytes(&mut w, n.utf16le);
                    info.name = Some((n.parent, n.namespace, w));
                }
            }
            if rec.data_size.is_some() {
                info.data_size = rec.data_size;
            }
            return;
        }
        let number = rec.frn & FRN_RECORD_MASK;
        if number == ROOT_RECORD {
            self.index.set_root_frn(rec.frn);
            return;
        }
        if number < FIRST_USER_RECORD {
            return;
        }
        match rec.name {
            Some(n) => {
                if n.parent & FRN_RECORD_MASK == EXTEND_RECORD {
                    return; // children of $Extend: $ObjId, $Quota, $UsnJrnl, ...
                }
                self.scratch.clear();
                wtf8::push_utf16le_bytes(&mut self.scratch, n.utf16le);
                self.index.insert(NewEntry {
                    frn: rec.frn,
                    parent: n.parent,
                    name: &self.scratch,
                    size: rec.data_size.unwrap_or(0),
                    mtime: rec.mtime,
                    attrs: rec.attrs,
                });
            }
            None => self.nameless.push(Nameless {
                frn: rec.frn,
                attrs: rec.attrs,
                mtime: rec.mtime,
                size: rec.data_size.unwrap_or(0),
            }),
        }
    }

    /// Resolves names and sizes that live in extension records and returns the index.
    pub fn finish(mut self) -> Index {
        for n in &self.nameless {
            if let Some(ExtInfo {
                name: Some((parent, _, name)),
                ..
            }) = self.ext.get(&n.frn)
                && parent & FRN_RECORD_MASK != EXTEND_RECORD
            {
                self.index.insert(NewEntry {
                    frn: n.frn,
                    parent: *parent,
                    name,
                    size: n.size,
                    mtime: n.mtime,
                    attrs: n.attrs,
                });
            }
        }
        for (base, info) in &self.ext {
            if let (Some(size), Some(slot)) = (info.data_size, self.index.slot_of(*base))
                && self.index.size(slot) == 0
            {
                self.index.set_size(slot, size);
            }
        }
        self.index
    }
}

/// Helpers for building synthetic FILE records. Used by this crate's tests; public so that other crates' tests
/// and benchmarks can exercise the parser without touching a real volume.
pub mod synth {
    use super::FIXUP_STRIDE;

    /// Description of a `$FILE_NAME` attribute.
    #[derive(Clone, Debug)]
    pub struct Name {
        pub parent: u64,
        pub namespace: u8,
        pub name: String,
    }

    /// Unnamed `$DATA` description.
    #[derive(Clone, Debug)]
    pub enum Data {
        Resident(Vec<u8>),
        /// `(start_vcn, real_size, encoded data runs)`.
        NonResident(u64, u64, Vec<u8>),
    }

    /// Description of one FILE record.
    #[derive(Clone, Debug, Default)]
    pub struct Record {
        pub sequence: u16,
        pub in_use: bool,
        pub is_dir: bool,
        pub base_frn: u64,
        /// `(mtime, attributes)` for `$STANDARD_INFORMATION`.
        pub std_info: Option<(i64, u32)>,
        pub names: Vec<Name>,
        /// Extra resident attributes as `(type code, value)`, written after `$STANDARD_INFORMATION`.
        pub extra: Vec<(u32, Vec<u8>)>,
        pub data: Vec<Data>,
    }

    fn attr_header(type_code: u32, non_resident: bool, body_len: usize) -> Vec<u8> {
        let header = if non_resident { 0x40 } else { 0x18 };
        let total = (header + body_len).div_ceil(8) * 8;
        let mut a = vec![0u8; total];
        a[0..4].copy_from_slice(&type_code.to_le_bytes());
        a[4..8].copy_from_slice(&(total as u32).to_le_bytes());
        a[8] = u8::from(non_resident);
        if non_resident {
            a[0x20..0x22].copy_from_slice(&0x40u16.to_le_bytes());
        } else {
            a[0x10..0x14].copy_from_slice(&(body_len as u32).to_le_bytes());
            a[0x14..0x16].copy_from_slice(&0x18u16.to_le_bytes());
        }
        a
    }

    fn resident(type_code: u32, value: &[u8]) -> Vec<u8> {
        let mut a = attr_header(type_code, false, value.len());
        a[0x18..0x18 + value.len()].copy_from_slice(value);
        a
    }

    /// Builds a record of `size` bytes (a multiple of 512, at least 1024) with fixups applied the way NTFS writes
    /// them, i.e. ready for [`super::apply_fixups`]. Panics if the attributes do not fit.
    pub fn build(rec: &Record, size: usize) -> Vec<u8> {
        assert!(size >= 1024 && size.is_multiple_of(FIXUP_STRIDE));
        let mut r = vec![0u8; size];
        let sectors = size / FIXUP_STRIDE;
        r[0..4].copy_from_slice(b"FILE");
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        r[6..8].copy_from_slice(&((sectors + 1) as u16).to_le_bytes());
        r[0x10..0x12].copy_from_slice(&rec.sequence.to_le_bytes());
        let first_attr = (0x30 + (sectors + 1) * 2).div_ceil(8) * 8;
        r[0x14..0x16].copy_from_slice(&(first_attr as u16).to_le_bytes());
        let flags = u16::from(rec.in_use) | (u16::from(rec.is_dir) << 1);
        r[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        r[0x1C..0x20].copy_from_slice(&(size as u32).to_le_bytes());
        r[0x20..0x28].copy_from_slice(&rec.base_frn.to_le_bytes());

        let mut attrs: Vec<u8> = Vec::new();
        if let Some((mtime, fattrs)) = rec.std_info {
            let mut v = vec![0u8; 0x30];
            v[0x08..0x10].copy_from_slice(&mtime.to_le_bytes());
            v[0x20..0x24].copy_from_slice(&fattrs.to_le_bytes());
            attrs.extend(resident(super::ATTR_STANDARD_INFORMATION, &v));
        }
        for (type_code, value) in &rec.extra {
            attrs.extend(resident(*type_code, value));
        }
        for n in &rec.names {
            let wide: Vec<u16> = n.name.encode_utf16().collect();
            let mut v = vec![0u8; 0x42 + wide.len() * 2];
            v[0..8].copy_from_slice(&n.parent.to_le_bytes());
            v[0x40] = wide.len() as u8;
            v[0x41] = n.namespace;
            for (i, u) in wide.iter().enumerate() {
                v[0x42 + i * 2..0x44 + i * 2].copy_from_slice(&u.to_le_bytes());
            }
            attrs.extend(resident(super::ATTR_FILE_NAME, &v));
        }
        for d in &rec.data {
            match d {
                Data::Resident(bytes) => attrs.extend(resident(super::ATTR_DATA, bytes)),
                Data::NonResident(start_vcn, real_size, runs) => {
                    let mut a = attr_header(super::ATTR_DATA, true, runs.len() + 1);
                    a[0x10..0x18].copy_from_slice(&start_vcn.to_le_bytes());
                    a[0x30..0x38].copy_from_slice(&real_size.to_le_bytes());
                    a[0x40..0x40 + runs.len()].copy_from_slice(runs);
                    attrs.extend(a);
                }
            }
        }
        attrs.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        attrs.extend_from_slice(&[0u8; 4]);
        assert!(first_attr + attrs.len() <= size, "attributes do not fit");
        r[first_attr..first_attr + attrs.len()].copy_from_slice(&attrs);
        r[0x18..0x1C].copy_from_slice(&((first_attr + attrs.len()) as u32).to_le_bytes());

        // Write the update sequence: save each stride's last two bytes, then stamp the sequence number there.
        let usn = [0xAB, 0xCD];
        r[0x30..0x32].copy_from_slice(&usn);
        for i in 1..=sectors {
            let tail = i * FIXUP_STRIDE - 2;
            let (a, b) = (r[tail], r[tail + 1]);
            r[0x30 + i * 2] = a;
            r[0x31 + i * 2] = b;
            r[tail..tail + 2].copy_from_slice(&usn);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::synth::{Data, Name, Record, build};
    use super::*;

    fn frn(seq: u16, number: u64) -> u64 {
        (u64::from(seq) << 48) | number
    }

    fn name(parent: u64, namespace: u8, name: &str) -> Name {
        Name {
            parent,
            namespace,
            name: name.to_owned(),
        }
    }

    fn utf16le(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn parses_file_with_win32_name_and_resident_data() {
        let rec = Record {
            sequence: 3,
            in_use: true,
            std_info: Some((1234567, 0x20)),
            names: vec![
                name(frn(5, 5), NS_DOS, "LONGFI~1.TXT"),
                name(frn(5, 5), NS_WIN32, "Long file name.txt"),
            ],
            data: vec![Data::Resident(vec![1, 2, 3, 4, 5])],
            ..Default::default()
        };
        let mut raw = build(&rec, 1024);
        apply_fixups(&mut raw).unwrap();
        let p = parse_record(&raw, 100).unwrap();
        assert_eq!(p.frn, frn(3, 100));
        assert!(p.in_use && !p.is_dir);
        assert_eq!(p.base_frn, 0);
        assert_eq!(p.attrs, 0x20);
        assert_eq!(p.mtime, 1234567);
        assert_eq!(p.data_size, Some(5));
        let n = p.name.unwrap();
        assert_eq!(n.namespace, NS_WIN32);
        assert_eq!(n.parent, frn(5, 5));
        assert_eq!(n.utf16le, utf16le("Long file name.txt"));
    }

    #[test]
    fn dos_only_name_is_used_when_nothing_better_and_win32_dos_wins() {
        let rec = Record {
            in_use: true,
            names: vec![name(5, NS_DOS, "ONLY.TXT")],
            ..Default::default()
        };
        let mut raw = build(&rec, 1024);
        apply_fixups(&mut raw).unwrap();
        assert_eq!(
            parse_record(&raw, 30).unwrap().name.unwrap().utf16le,
            utf16le("ONLY.TXT")
        );

        let rec = Record {
            in_use: true,
            names: vec![
                name(5, NS_POSIX, "posix"),
                name(5, NS_WIN32_AND_DOS, "both.txt"),
                name(6, NS_WIN32, "hardlink.txt"),
            ],
            ..Default::default()
        };
        let mut raw = build(&rec, 1024);
        apply_fixups(&mut raw).unwrap();
        assert_eq!(
            parse_record(&raw, 30).unwrap().name.unwrap().utf16le,
            utf16le("both.txt")
        );
    }

    #[test]
    fn non_resident_data_size_and_directory_flag() {
        let rec = Record {
            in_use: true,
            names: vec![name(5, NS_WIN32, "big.bin")],
            data: vec![Data::NonResident(0, 5_000_000_000, vec![0x21, 0x10, 0x00, 0x01, 0x00])],
            ..Default::default()
        };
        let mut raw = build(&rec, 1024);
        apply_fixups(&mut raw).unwrap();
        assert_eq!(parse_record(&raw, 40).unwrap().data_size, Some(5_000_000_000));

        // A later piece of a fragmented stream (start VCN != 0) does not carry the size.
        let rec = Record {
            in_use: true,
            data: vec![Data::NonResident(64, 0, vec![0x21, 0x10, 0x00, 0x01, 0x00])],
            ..Default::default()
        };
        let mut raw = build(&rec, 1024);
        apply_fixups(&mut raw).unwrap();
        assert_eq!(parse_record(&raw, 41).unwrap().data_size, None);

        let rec = Record {
            in_use: true,
            is_dir: true,
            std_info: Some((9, 0x02)),
            names: vec![name(5, NS_WIN32, "dir")],
            ..Default::default()
        };
        let mut raw = build(&rec, 4096);
        apply_fixups(&mut raw).unwrap();
        let p = parse_record(&raw, 42).unwrap();
        assert!(p.is_dir);
        assert_eq!(p.attrs, 0x02 | ATTR_DIRECTORY);
        assert_eq!(p.data_size, None);
    }

    #[test]
    fn fixups_restore_bytes_and_detect_torn_records() {
        let rec = Record {
            in_use: true,
            names: vec![name(5, NS_WIN32, "a.txt")],
            ..Default::default()
        };
        let mut raw = build(&rec, 1024);
        assert_eq!(&raw[510..512], &[0xAB, 0xCD]);
        let mut torn = raw.clone();
        torn[1022] ^= 0xFF;
        assert_eq!(apply_fixups(&mut torn), Err(MftError::TornRecord));
        apply_fixups(&mut raw).unwrap();
        assert_eq!(&raw[510..512], &[0, 0]);

        let mut zero = vec![0u8; 1024];
        assert_eq!(apply_fixups(&mut zero), Err(MftError::NotFileRecord));
        assert_eq!(apply_fixups(&mut [0u8; 10]), Err(MftError::TooShort));
        let mut bad = build(&rec, 1024);
        bad[6] = 200; // update sequence array far too long
        assert_eq!(apply_fixups(&mut bad), Err(MftError::BadFixup));
        let mut bad = build(&rec, 1024);
        bad[4] = 0xF0; // array offset beyond the first stride
        bad[5] = 0x03;
        assert_eq!(apply_fixups(&mut bad), Err(MftError::BadFixup));
    }

    #[test]
    fn data_runs_decode() {
        // 0x30 clusters at LCN 0x1000, then 0x10 clusters 0x100 before that, then a sparse run of 5.
        let bytes = [0x21, 0x30, 0x00, 0x10, 0x21, 0x10, 0x00, 0xFF, 0x01, 0x05, 0x00];
        let runs = decode_runs(&bytes).unwrap();
        assert_eq!(
            runs,
            vec![
                Run {
                    lcn: Some(0x1000),
                    clusters: 0x30
                },
                Run {
                    lcn: Some(0x0F00),
                    clusters: 0x10
                },
                Run { lcn: None, clusters: 5 }
            ]
        );
        assert_eq!(decode_runs(&[]), Err(MftError::BadDataRuns));
        assert_eq!(decode_runs(&[0x21, 0x30]), Err(MftError::BadDataRuns));
        assert_eq!(
            decode_runs(&[0x19, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            Err(MftError::BadDataRuns)
        );
        // Negative absolute LCN.
        assert_eq!(decode_runs(&[0x11, 0x01, 0xFF, 0x00]), Err(MftError::BadDataRuns));
        assert_eq!(decode_runs(&[0x00]).unwrap(), vec![]);
    }

    #[test]
    fn attribute_list_entries_parse() {
        let mut v = Vec::new();
        for (ty, vcn, seg) in [(0x10u32, 0u64, 0u64), (0x80, 0, 0), (0x80, 4096, frn(1, 17))] {
            let mut e = vec![0u8; 0x20];
            e[0..4].copy_from_slice(&ty.to_le_bytes());
            e[4..6].copy_from_slice(&0x20u16.to_le_bytes());
            e[8..16].copy_from_slice(&vcn.to_le_bytes());
            e[16..24].copy_from_slice(&seg.to_le_bytes());
            v.extend(e);
        }
        let list = parse_attribute_list(&v);
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[2],
            AttrListEntry {
                type_code: 0x80,
                name_len: 0,
                start_vcn: 4096,
                segment: frn(1, 17)
            }
        );
        assert_eq!(parse_attribute_list(&v[..0x30]).len(), 1);
        assert!(parse_attribute_list(&[1, 2, 3]).is_empty());
    }

    #[test]
    fn builder_merges_extension_records_and_skips_metafiles() {
        let root = frn(5, 5);
        let mut b = MftBuilder::new("X:\\");
        let push = |b: &mut MftBuilder, number: u64, rec: Record| {
            let mut raw = build(&rec, 1024);
            b.push_raw(&mut raw, number)
        };
        // Metafile ($MFT) and the root itself.
        assert!(push(
            &mut b,
            0,
            Record {
                sequence: 1,
                in_use: true,
                names: vec![name(root, NS_WIN32, "$MFT")],
                ..Default::default()
            }
        ));
        assert!(push(
            &mut b,
            5,
            Record {
                sequence: 5,
                in_use: true,
                is_dir: true,
                names: vec![name(root, NS_WIN32, ".")],
                ..Default::default()
            }
        ));
        // Child of $Extend.
        push(
            &mut b,
            30,
            Record {
                sequence: 1,
                in_use: true,
                names: vec![name(frn(11, 11), NS_WIN32, "$UsnJrnl")],
                ..Default::default()
            },
        );
        // A directory and a file in it.
        push(
            &mut b,
            40,
            Record {
                sequence: 2,
                in_use: true,
                is_dir: true,
                names: vec![name(root, NS_WIN32, "Docs")],
                ..Default::default()
            },
        );
        push(
            &mut b,
            41,
            Record {
                sequence: 1,
                in_use: true,
                names: vec![name(frn(2, 40), NS_WIN32, "a.txt")],
                data: vec![Data::Resident(vec![0; 7])],
                ..Default::default()
            },
        );
        // Deleted record.
        push(
            &mut b,
            42,
            Record {
                sequence: 9,
                in_use: false,
                names: vec![name(root, NS_WIN32, "gone.txt")],
                ..Default::default()
            },
        );
        // Extension record arrives before its base; it carries the unnamed $DATA of record 50.
        push(
            &mut b,
            51,
            Record {
                sequence: 1,
                in_use: true,
                base_frn: frn(4, 50),
                data: vec![Data::NonResident(0, 123_456, vec![0x11, 0x01, 0x10, 0x00])],
                ..Default::default()
            },
        );
        push(
            &mut b,
            50,
            Record {
                sequence: 4,
                in_use: true,
                names: vec![name(frn(2, 40), NS_WIN32, "fragmented.bin")],
                ..Default::default()
            },
        );
        // Base record whose only name lives in an extension record.
        push(
            &mut b,
            60,
            Record {
                sequence: 1,
                in_use: true,
                data: vec![Data::Resident(vec![1])],
                ..Default::default()
            },
        );
        push(
            &mut b,
            61,
            Record {
                sequence: 1,
                in_use: true,
                base_frn: frn(1, 60),
                names: vec![name(root, NS_WIN32, "name-in-extension.txt")],
                ..Default::default()
            },
        );
        // Garbage and empty records.
        let mut garbage = vec![0x5Au8; 1024];
        assert!(!b.push_raw(&mut garbage, 70));
        let mut zero = vec![0u8; 1024];
        assert!(!b.push_raw(&mut zero, 71));

        let stats = b.stats();
        assert_eq!(stats.records_seen, 12);
        assert_eq!(stats.extension_records, 2);
        let ix = b.finish();
        assert_eq!(ix.root_frn(), root);
        assert_eq!(ix.len(), 4);
        let path = |f: u64| ix.path_string(ix.slot_of(f).unwrap()).unwrap();
        assert_eq!(path(frn(2, 40)), "X:\\Docs");
        assert_eq!(path(frn(1, 41)), "X:\\Docs\\a.txt");
        assert_eq!(path(frn(4, 50)), "X:\\Docs\\fragmented.bin");
        assert_eq!(path(frn(1, 60)), "X:\\name-in-extension.txt");
        assert_eq!(ix.size(ix.slot_of(frn(1, 41)).unwrap()), 7);
        assert_eq!(ix.size(ix.slot_of(frn(4, 50)).unwrap()), 123_456);
        assert!(ix.is_dir(ix.slot_of(frn(2, 40)).unwrap()));
        assert!(ix.slot_of(frn(9, 42)).is_none());
    }

    /// Deterministic xorshift generator for fuzz-style tests.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn garbage_and_mutated_records_never_panic() {
        let template = build(
            &Record {
                sequence: 1,
                in_use: true,
                std_info: Some((1, 0x20)),
                names: vec![name(5, NS_DOS, "MUTATE~1.TXT"), name(5, NS_WIN32, "mutated record.txt")],
                data: vec![Data::NonResident(0, 99, vec![0x31, 0x08, 0x00, 0x00, 0x01, 0x00])],
                ..Default::default()
            },
            1024,
        );
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut b = MftBuilder::new("Z:\\");
        for i in 0..60_000u64 {
            let mut rec = template.clone();
            // Flip a handful of bytes, biased towards the header and attribute area.
            let flips = 1 + rng.next() % 8;
            for _ in 0..flips {
                let pos = if rng.next().is_multiple_of(4) {
                    rng.next() % 1024
                } else {
                    rng.next() % 0x180
                } as usize;
                rec[pos] = rng.next() as u8;
            }
            let _ = attributes(&rec).count();
            let _ = parse_record(&rec, i);
            b.push_raw(&mut rec, 24 + i);
        }
        for i in 0..20_000u64 {
            let len = (rng.next() % 1500) as usize;
            let mut rec: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            if len >= 4 && i % 2 == 0 {
                rec[..4].copy_from_slice(b"FILE");
            }
            let _ = parse_record(&rec, i);
            let _ = attributes(&rec).count();
            let _ = decode_runs(&rec);
            let _ = parse_attribute_list(&rec);
            b.push_raw(&mut rec, i);
        }
        let ix = b.finish();
        for slot in ix.slots() {
            let _ = ix.path_of(slot);
        }
    }
}
