//! USN change-journal records: parsing, mapping to index events, and applying them to an [`Index`].
//!
//! Parsing works on byte slices and is bounds-checked; reading the journal from a volume lives in
//! [`crate::volume`].

use crate::index::{Index, NewEntry};
use crate::wtf8;

pub const USN_REASON_DATA_OVERWRITE: u32 = 0x0000_0001;
pub const USN_REASON_DATA_EXTEND: u32 = 0x0000_0002;
pub const USN_REASON_DATA_TRUNCATION: u32 = 0x0000_0004;
pub const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
pub const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
pub const USN_REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
pub const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
pub const USN_REASON_BASIC_INFO_CHANGE: u32 = 0x0000_8000;
pub const USN_REASON_CLOSE: u32 = 0x8000_0000;

const DATA_REASONS: u32 = USN_REASON_DATA_OVERWRITE | USN_REASON_DATA_EXTEND | USN_REASON_DATA_TRUNCATION;

/// Position in a volume's change journal that an index is consistent with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalState {
    pub journal_id: u64,
    /// The next USN to read.
    pub next_usn: i64,
}

/// Current state of a volume's change journal (from `FSCTL_QUERY_USN_JOURNAL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalInfo {
    pub journal_id: u64,
    /// Oldest USN still present in the journal.
    pub first_usn: i64,
    pub next_usn: i64,
}

/// True if an index saved at `saved` cannot be brought up to date from the journal and must be rebuilt:
/// the journal was recreated (different ID), it has wrapped past the saved position (`saved.next_usn` is older
/// than `FirstUsn`), or the saved position lies in the future (journal reset or foreign file).
pub fn must_rebuild(saved: &JournalState, current: &JournalInfo) -> bool {
    saved.journal_id != current.journal_id || saved.next_usn < current.first_usn || saved.next_usn > current.next_usn
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsnEventKind {
    /// The file or directory was created.
    Create,
    /// The file or directory was deleted.
    Delete,
    /// The file or directory now has this name and parent (the "new name" half of a rename or move).
    Rename,
    /// Data or metadata changed.
    Change,
}

/// One change, derived from a `USN_RECORD_V2` or `USN_RECORD_V3`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsnEvent {
    pub kind: UsnEventKind,
    pub frn: u64,
    pub parent: u64,
    pub usn: i64,
    /// Time of the change (FILETIME).
    pub timestamp: i64,
    pub reason: u32,
    pub attrs: u32,
    /// WTF-8 name.
    pub name: Vec<u8>,
}

fn u16_at(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

fn kind_of(reason: u32) -> Option<UsnEventKind> {
    if reason & USN_REASON_FILE_DELETE != 0 {
        Some(UsnEventKind::Delete)
    } else if reason & USN_REASON_RENAME_NEW_NAME != 0 {
        Some(UsnEventKind::Rename)
    } else if reason & USN_REASON_RENAME_OLD_NAME != 0 {
        // The old name; the matching NEW_NAME record carries the result.
        None
    } else if reason & USN_REASON_FILE_CREATE != 0 {
        Some(UsnEventKind::Create)
    } else {
        Some(UsnEventKind::Change)
    }
}

/// Parses one record (`rec` is exactly `RecordLength` bytes). `None` for unsupported versions, records that are
/// the old-name half of a rename, 128-bit file IDs that do not fit an NTFS FRN, or malformed records.
fn parse_one(rec: &[u8]) -> Option<UsnEvent> {
    let major = u16_at(rec, 4)?;
    // Offsets of the fields after the file references differ between V2 (64-bit IDs) and V3 (128-bit IDs).
    let (frn, parent, base) = match major {
        2 => (u64_at(rec, 8)?, u64_at(rec, 16)?, 24),
        3 => {
            // NTFS file IDs occupy the low 64 bits; a non-zero high half is a ReFS ID we cannot index.
            if u64_at(rec, 16)? != 0 || u64_at(rec, 32)? != 0 {
                return None;
            }
            (u64_at(rec, 8)?, u64_at(rec, 24)?, 40)
        }
        _ => return None,
    };
    let usn = u64_at(rec, base)? as i64;
    let timestamp = u64_at(rec, base + 8)? as i64;
    let reason = u32_at(rec, base + 16)?;
    let attrs = u32_at(rec, base + 28)?;
    let name_len = u16_at(rec, base + 32)? as usize;
    let name_off = u16_at(rec, base + 34)? as usize;
    let name_bytes = rec.get(name_off..name_off.checked_add(name_len)?)?;
    let kind = kind_of(reason)?;
    let mut name = Vec::with_capacity(name_len);
    wtf8::push_utf16le_bytes(&mut name, name_bytes);
    Some(UsnEvent {
        kind,
        frn,
        parent,
        usn,
        timestamp,
        reason,
        attrs,
        name,
    })
}

/// Parses a buffer of consecutive USN records, appending events to `out`. Returns the number of records walked
/// (including ones that produced no event). Stops at the first record whose length field is implausible.
pub fn parse_usn_records(buf: &[u8], out: &mut Vec<UsnEvent>) -> usize {
    let mut off = 0usize;
    let mut walked = 0usize;
    while let Some(len) = u32_at(buf, off) {
        let len = len as usize;
        if len < 8 || !len.is_multiple_of(8) {
            break;
        }
        let Some(rec) = buf.get(off..off + len) else { break };
        if let Some(ev) = parse_one(rec) {
            out.push(ev);
        }
        walked += 1;
        off += len;
    }
    walked
}

/// Splits the output buffer of `FSCTL_READ_USN_JOURNAL` into the next USN to read and the record bytes.
pub fn split_read_output(buf: &[u8]) -> Option<(i64, &[u8])> {
    Some((u64_at(buf, 0)? as i64, &buf[8..]))
}

/// What [`apply_events`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplyStats {
    pub created: usize,
    pub deleted: usize,
    pub renamed: usize,
    pub changed: usize,
}

/// Applies one event. Sizes are not carried by the journal: a new entry gets size 0 and a changed entry keeps its
/// old size until the caller refreshes it (see `Index::set_size`).
pub fn apply_event(index: &mut Index, ev: &UsnEvent, stats: &mut ApplyStats) {
    match ev.kind {
        UsnEventKind::Delete => {
            if index.remove(ev.frn) {
                stats.deleted += 1;
            }
        }
        UsnEventKind::Create | UsnEventKind::Rename | UsnEventKind::Change => {
            if ev.name.is_empty() {
                return;
            }
            if let Some(slot) = index.slot_of(ev.frn) {
                if ev.kind == UsnEventKind::Change {
                    if ev.reason & DATA_REASONS != 0 {
                        index.set_mtime(slot, ev.timestamp);
                    }
                    stats.changed += 1;
                } else {
                    index.rename(ev.frn, ev.parent, &ev.name);
                    stats.renamed += 1;
                }
                index.set_attrs(slot, ev.attrs);
            } else if index
                .insert(NewEntry {
                    frn: ev.frn,
                    parent: ev.parent,
                    name: &ev.name,
                    size: 0,
                    mtime: ev.timestamp,
                    attrs: ev.attrs,
                })
                .is_some()
            {
                stats.created += 1;
            }
        }
    }
}

/// Applies events in order.
pub fn apply_events(index: &mut Index, events: &[UsnEvent]) -> ApplyStats {
    let mut stats = ApplyStats::default();
    for ev in events {
        apply_event(index, ev, &mut stats);
    }
    stats
}

/// Helpers for building synthetic USN records in tests.
pub mod synth {
    /// Builds a `USN_RECORD_V2` (`major == 2`) or `USN_RECORD_V3` (`major == 3`).
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        major: u16,
        frn: u64,
        parent: u64,
        usn: i64,
        timestamp: i64,
        reason: u32,
        attrs: u32,
        name: &str,
    ) -> Vec<u8> {
        let wide: Vec<u16> = name.encode_utf16().collect();
        let base = if major == 3 { 40 } else { 24 };
        let name_off = base + 36;
        let len = (name_off + wide.len() * 2).div_ceil(8) * 8;
        let mut r = vec![0u8; len];
        r[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        r[4..6].copy_from_slice(&major.to_le_bytes());
        r[8..16].copy_from_slice(&frn.to_le_bytes());
        let parent_off = if major == 3 { 24 } else { 16 };
        r[parent_off..parent_off + 8].copy_from_slice(&parent.to_le_bytes());
        r[base..base + 8].copy_from_slice(&usn.to_le_bytes());
        r[base + 8..base + 16].copy_from_slice(&timestamp.to_le_bytes());
        r[base + 16..base + 20].copy_from_slice(&reason.to_le_bytes());
        r[base + 28..base + 32].copy_from_slice(&attrs.to_le_bytes());
        r[base + 32..base + 34].copy_from_slice(&((wide.len() * 2) as u16).to_le_bytes());
        r[base + 34..base + 36].copy_from_slice(&(name_off as u16).to_le_bytes());
        for (i, u) in wide.iter().enumerate() {
            r[name_off + i * 2..name_off + i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::synth::record;
    use super::*;
    use crate::index::{ATTR_DIRECTORY, IndexSource};

    #[test]
    fn rebuild_decision() {
        let info = JournalInfo {
            journal_id: 7,
            first_usn: 1000,
            next_usn: 5000,
        };
        assert!(!must_rebuild(
            &JournalState {
                journal_id: 7,
                next_usn: 1000
            },
            &info
        ));
        assert!(!must_rebuild(
            &JournalState {
                journal_id: 7,
                next_usn: 5000
            },
            &info
        ));
        assert!(must_rebuild(
            &JournalState {
                journal_id: 8,
                next_usn: 2000
            },
            &info
        ));
        assert!(must_rebuild(
            &JournalState {
                journal_id: 7,
                next_usn: 999
            },
            &info
        ));
        assert!(must_rebuild(
            &JournalState {
                journal_id: 7,
                next_usn: 5001
            },
            &info
        ));
    }

    #[test]
    fn parses_v2_and_v3_and_maps_reasons() {
        let mut buf = Vec::new();
        buf.extend(record(2, 100, 5, 10, 111, USN_REASON_FILE_CREATE, 0x20, "new.txt"));
        buf.extend(record(
            2,
            100,
            5,
            20,
            112,
            USN_REASON_DATA_EXTEND | USN_REASON_FILE_CREATE | USN_REASON_CLOSE,
            0x20,
            "new.txt",
        ));
        buf.extend(record(2, 100, 5, 30, 113, USN_REASON_RENAME_OLD_NAME, 0x20, "new.txt"));
        buf.extend(record(
            3,
            100,
            6,
            40,
            114,
            USN_REASON_RENAME_NEW_NAME | USN_REASON_CLOSE,
            0x20,
            "renamed ü.txt",
        ));
        buf.extend(record(
            3,
            100,
            6,
            50,
            115,
            USN_REASON_DATA_OVERWRITE,
            0x20,
            "renamed ü.txt",
        ));
        buf.extend(record(
            2,
            100,
            6,
            60,
            116,
            USN_REASON_FILE_DELETE | USN_REASON_CLOSE,
            0x20,
            "renamed ü.txt",
        ));
        buf.extend(record(4, 100, 6, 70, 117, USN_REASON_CLOSE, 0, "v4 ignored"));
        let mut ev = Vec::new();
        assert_eq!(parse_usn_records(&buf, &mut ev), 7);
        let kinds: Vec<_> = ev.iter().map(|e| e.kind).collect();
        use UsnEventKind::*;
        assert_eq!(kinds, vec![Create, Create, Rename, Change, Delete]);
        assert_eq!(ev[2].name, "renamed ü.txt".as_bytes());
        assert_eq!(
            (ev[2].frn, ev[2].parent, ev[2].usn, ev[2].timestamp, ev[2].attrs),
            (100, 6, 40, 114, 0x20)
        );
        assert_eq!((ev[0].frn, ev[0].parent, ev[0].usn), (100, 5, 10));

        let mut with_header = 1234i64.to_le_bytes().to_vec();
        with_header.extend_from_slice(&buf);
        let (next, records) = split_read_output(&with_header).unwrap();
        assert_eq!(next, 1234);
        assert_eq!(records, &buf[..]);
        assert!(split_read_output(&[1, 2, 3]).is_none());
    }

    #[test]
    fn v3_with_wide_file_id_is_skipped() {
        let mut r = record(3, 100, 6, 40, 114, USN_REASON_FILE_CREATE, 0, "refs.txt");
        r[16] = 1;
        let mut ev = Vec::new();
        assert_eq!(parse_usn_records(&r, &mut ev), 1);
        assert!(ev.is_empty());
    }

    #[test]
    fn events_apply_to_index() {
        let mut ix = Index::new("C:\\", 5, IndexSource::Mft);
        ix.insert(NewEntry {
            frn: 50,
            parent: 5,
            name: b"dir",
            size: 0,
            mtime: 1,
            attrs: ATTR_DIRECTORY,
        });
        ix.insert(NewEntry {
            frn: 51,
            parent: 50,
            name: b"old.txt",
            size: 42,
            mtime: 1,
            attrs: 0x20,
        });
        let mut buf = Vec::new();
        buf.extend(record(2, 60, 50, 1, 100, USN_REASON_FILE_CREATE, 0x20, "created.txt"));
        buf.extend(record(
            2,
            51,
            5,
            2,
            101,
            USN_REASON_RENAME_NEW_NAME,
            0x20,
            "moved to root.txt",
        ));
        buf.extend(record(
            2,
            51,
            5,
            3,
            102,
            USN_REASON_DATA_EXTEND,
            0x21,
            "moved to root.txt",
        ));
        buf.extend(record(2, 61, 50, 4, 103, USN_REASON_FILE_CREATE, 0x20, "temp.tmp"));
        buf.extend(record(
            2,
            61,
            50,
            5,
            104,
            USN_REASON_FILE_DELETE | USN_REASON_CLOSE,
            0x20,
            "temp.tmp",
        ));
        buf.extend(record(
            2,
            62,
            50,
            6,
            105,
            USN_REASON_BASIC_INFO_CHANGE,
            0x20,
            "unknown-before.txt",
        ));
        buf.extend(record(
            2,
            999,
            50,
            7,
            106,
            USN_REASON_FILE_DELETE,
            0x20,
            "never-known.txt",
        ));
        let mut ev = Vec::new();
        parse_usn_records(&buf, &mut ev);
        let stats = apply_events(&mut ix, &ev);
        assert_eq!(
            stats,
            ApplyStats {
                created: 3,
                deleted: 1,
                renamed: 1,
                changed: 1
            }
        );
        let path = |f: u64| ix.path_string(ix.slot_of(f).unwrap()).unwrap();
        assert_eq!(path(60), "C:\\dir\\created.txt");
        assert_eq!(path(51), "C:\\moved to root.txt");
        assert_eq!(path(62), "C:\\dir\\unknown-before.txt");
        let s = ix.slot_of(51).unwrap();
        assert_eq!((ix.size(s), ix.mtime(s), ix.attrs(s)), (42, 102, 0x21));
        assert!(ix.slot_of(61).is_none());
        assert_eq!(ix.len(), 4);
    }

    #[test]
    fn truncated_and_random_buffers_never_panic() {
        let good = record(2, 100, 5, 10, 111, USN_REASON_FILE_CREATE, 0x20, "some-file-name.txt");
        let mut ev = Vec::new();
        for cut in 0..good.len() {
            ev.clear();
            parse_usn_records(&good[..cut], &mut ev);
            assert!(ev.is_empty());
        }
        let mut x = 0xDEAD_BEEF_1234_5678u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut ix = Index::new("C:\\", 5, IndexSource::Mft);
        for round in 0..100_000u32 {
            let mut buf = if round % 2 == 0 {
                good.clone()
            } else {
                record(3, 7, 5, 1, 1, USN_REASON_RENAME_NEW_NAME, 0, "x.y")
            };
            if round % 4 < 2 {
                for _ in 0..(1 + next() % 6) {
                    let pos = (next() % buf.len() as u64) as usize;
                    buf[pos] = next() as u8;
                }
            } else {
                let len = (next() % 200) as usize;
                buf = (0..len).map(|_| next() as u8).collect();
            }
            ev.clear();
            parse_usn_records(&buf, &mut ev);
            apply_events(&mut ix, &ev);
        }
    }
}
