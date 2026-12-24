//! Saving and loading an [`Index`] as a single file.
//!
//! Layout (all integers little-endian):
//!
//! ```text
//! magic        8 bytes  "BOLTIDX1"
//! version      u32
//! source       u32      0 = MFT, 1 = scan
//! entries      u64      N
//! names_len    u64      L
//! root_frn     u64
//! has_journal  u64      0 or 1
//! journal_id   u64
//! next_usn     i64
//! root_len     u64      R (bytes of UTF-8 root path, at most 512)
//! root path    R bytes
//! name_off     N * u32
//! name_len     N * u16
//! frn          N * u64
//! parent       N * u64
//! size         N * u64
//! mtime        N * i64
//! attrs        N * u32
//! names        L bytes  (WTF-8 pool)
//! checksum     u64      over every preceding byte
//! ```
//!
//! Loading validates the magic, version, that the lengths add up to exactly the file size (before allocating
//! anything sized by them), the checksum, every name range, and FRN uniqueness. Any failure is an error, never a
//! panic. Saving writes a temporary file next to the target and renames it over the target.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::index::{Index, IndexSource, NewEntry, TOMBSTONE};
use crate::usn::JournalState;

const MAGIC: &[u8; 8] = b"BOLTIDX1";
pub const FORMAT_VERSION: u32 = 1;
const FIXED_HEADER: usize = 8 + 4 + 4 + 8 * 7;
const MAX_ROOT_LEN: u64 = 512;
/// Bytes per entry across all fixed-width columns.
const PER_ENTRY: u64 = 4 + 2 + 8 + 8 + 8 + 8 + 4;
/// Largest index file accepted by [`load`].
pub const MAX_FILE_BYTES: u64 = 8 << 30;

#[derive(Debug)]
pub enum PersistError {
    Io(io::Error),
    /// The file is larger than [`MAX_FILE_BYTES`].
    TooLarge,
    /// The file is shorter than its header or than the lengths in its header require.
    Truncated,
    BadMagic,
    BadVersion(u32),
    /// The header lengths do not add up to the file size, or a field has an impossible value.
    BadHeader,
    BadChecksum,
    /// The checksum matched but the contents are inconsistent (name range out of bounds, duplicate FRN).
    Corrupt,
}

impl std::fmt::Display for PersistError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for PersistError {}

impl From<io::Error> for PersistError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 64-bit checksum (word-at-a-time multiply-xorshift, length folded in). Detects corruption; not cryptographic.
pub fn checksum(bytes: &[u8]) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut h: u64 = 0xCBF2_9CE4_8422_2325 ^ (bytes.len() as u64).wrapping_mul(K);
    let (words, rest) = bytes.as_chunks::<8>();
    for w in words {
        h = (h ^ u64::from_le_bytes(*w)).wrapping_mul(K);
        h ^= h >> 29;
    }
    let mut tail = [0u8; 8];
    tail[..rest.len()].copy_from_slice(rest);
    h = (h ^ u64::from_le_bytes(tail)).wrapping_mul(K);
    h ^ (h >> 32)
}

/// Serialises a compacted copy of the index.
pub fn to_bytes(index: &Index) -> Vec<u8> {
    let live: Vec<u32> = index.slots().collect();
    let names_len: usize = live.iter().map(|&s| index.name_bytes(s).len()).sum();
    let n = live.len();
    let root = index.root_path().as_bytes();
    let root = &root[..root.len().min(MAX_ROOT_LEN as usize)];
    let mut out = Vec::with_capacity(FIXED_HEADER + root.len() + n * PER_ENTRY as usize + names_len + 8);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    let source: u32 = match index.source() {
        IndexSource::Mft => 0,
        IndexSource::Scan => 1,
    };
    out.extend_from_slice(&source.to_le_bytes());
    out.extend_from_slice(&(n as u64).to_le_bytes());
    out.extend_from_slice(&(names_len as u64).to_le_bytes());
    out.extend_from_slice(&index.root_frn().to_le_bytes());
    let journal = index.journal();
    out.extend_from_slice(&u64::from(journal.is_some()).to_le_bytes());
    out.extend_from_slice(&journal.map_or(0, |j| j.journal_id).to_le_bytes());
    out.extend_from_slice(&journal.map_or(0, |j| j.next_usn).to_le_bytes());
    out.extend_from_slice(&(root.len() as u64).to_le_bytes());
    out.extend_from_slice(root);
    let mut off = 0u32;
    for &s in &live {
        out.extend_from_slice(&off.to_le_bytes());
        off += index.name_bytes(s).len() as u32;
    }
    for &s in &live {
        out.extend_from_slice(&(index.name_bytes(s).len() as u16).to_le_bytes());
    }
    for &s in &live {
        out.extend_from_slice(&index.frn(s).to_le_bytes());
    }
    for &s in &live {
        out.extend_from_slice(&index.parent(s).to_le_bytes());
    }
    for &s in &live {
        out.extend_from_slice(&index.size(s).to_le_bytes());
    }
    for &s in &live {
        out.extend_from_slice(&index.mtime(s).to_le_bytes());
    }
    for &s in &live {
        out.extend_from_slice(&index.attrs(s).to_le_bytes());
    }
    for &s in &live {
        out.extend_from_slice(index.name_bytes(s));
    }
    let sum = checksum(&out);
    out.extend_from_slice(&sum.to_le_bytes());
    out
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().expect("8 bytes"))
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().expect("4 bytes"))
}

/// Parses a serialised index. Never panics on any input.
pub fn from_bytes(bytes: &[u8]) -> Result<Index, PersistError> {
    if bytes.len() < FIXED_HEADER + 8 {
        return Err(PersistError::Truncated);
    }
    if &bytes[..8] != MAGIC {
        return Err(PersistError::BadMagic);
    }
    let version = u32_at(bytes, 8);
    if version != FORMAT_VERSION {
        return Err(PersistError::BadVersion(version));
    }
    let source = match u32_at(bytes, 12) {
        0 => IndexSource::Mft,
        1 => IndexSource::Scan,
        _ => return Err(PersistError::BadHeader),
    };
    let n = u64_at(bytes, 16);
    let names_len = u64_at(bytes, 24);
    let root_frn = u64_at(bytes, 32);
    let has_journal = u64_at(bytes, 40);
    let journal_id = u64_at(bytes, 48);
    let next_usn = u64_at(bytes, 56) as i64;
    let root_len = u64_at(bytes, 64);
    if has_journal > 1 || root_len > MAX_ROOT_LEN || n > u64::from(u32::MAX) || names_len > u64::from(u32::MAX) {
        return Err(PersistError::BadHeader);
    }
    // All bounded above, so this cannot overflow u64.
    let expected = FIXED_HEADER as u64 + root_len + n * PER_ENTRY + names_len + 8;
    let actual = bytes.len() as u64;
    if actual < expected {
        return Err(PersistError::Truncated);
    }
    if actual > expected {
        return Err(PersistError::BadHeader);
    }
    let body_end = bytes.len() - 8;
    if checksum(&bytes[..body_end]) != u64_at(bytes, body_end) {
        return Err(PersistError::BadChecksum);
    }

    let n = n as usize;
    let names_len = names_len as usize;
    let mut pos = FIXED_HEADER;
    let root = std::str::from_utf8(&bytes[pos..pos + root_len as usize]).map_err(|_| PersistError::Corrupt)?;
    pos += root_len as usize;
    let mut column = |width: usize| {
        let s = &bytes[pos..pos + n * width];
        pos += n * width;
        s
    };
    let name_off = column(4);
    let name_len = column(2);
    let frn = column(8);
    let parent = column(8);
    let size = column(8);
    let mtime = column(8);
    let attrs = column(4);
    let names = &bytes[pos..pos + names_len];

    let mut index = Index::new(root, root_frn, source);
    index.set_journal((has_journal == 1).then_some(JournalState { journal_id, next_usn }));
    index.reserve(n, names_len);
    for i in 0..n {
        let off = u32_at(name_off, i * 4) as usize;
        let len = u16::from_le_bytes([name_len[i * 2], name_len[i * 2 + 1]]) as usize;
        let name = names.get(off..off + len).ok_or(PersistError::Corrupt)?;
        let f = u64_at(frn, i * 8);
        if f == TOMBSTONE || index.slot_of(f).is_some() {
            return Err(PersistError::Corrupt);
        }
        index
            .insert(NewEntry {
                frn: f,
                parent: u64_at(parent, i * 8),
                name,
                size: u64_at(size, i * 8),
                mtime: u64_at(mtime, i * 8) as i64,
                attrs: u32_at(attrs, i * 4),
            })
            .ok_or(PersistError::Corrupt)?;
    }
    Ok(index)
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}

/// Saves the index to `path`: writes `<path>.<pid>.tmp` in the same folder, flushes it to disk, then renames it
/// over `path`. A crash leaves either the old file or the new one, never a partial file under the final name.
pub fn save(index: &Index, path: &Path) -> Result<(), PersistError> {
    let bytes = to_bytes(index);
    let tmp = temp_path(path);
    let result = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(result?)
}

/// Loads an index saved by [`save`]. Rejects truncated, corrupt and oversized files.
pub fn load(path: &Path) -> Result<Index, PersistError> {
    let len = fs::metadata(path)?.len();
    if len > MAX_FILE_BYTES {
        return Err(PersistError::TooLarge);
    }
    let bytes = fs::read(path)?;
    from_bytes(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::ATTR_DIRECTORY;

    fn sample() -> Index {
        let mut ix = Index::new("D:\\", 5, IndexSource::Mft);
        ix.set_journal(Some(JournalState {
            journal_id: 0xABCD,
            next_usn: 4096,
        }));
        ix.insert(NewEntry {
            frn: 10,
            parent: 5,
            name: b"Projects",
            size: 0,
            mtime: 100,
            attrs: ATTR_DIRECTORY,
        });
        for i in 0..500u64 {
            let name = format!("file-{i:04}-é.txt");
            ix.insert(NewEntry {
                frn: 100 + i,
                parent: 10,
                name: name.as_bytes(),
                size: i * 3,
                mtime: -(i as i64),
                attrs: 0x20,
            });
        }
        // Leave tombstones and dead name bytes so that saving has to compact.
        ix.remove(150);
        ix.remove(151);
        ix.rename(152, 5, b"moved-and-renamed-to-something-longer.txt");
        ix
    }

    fn assert_same(a: &Index, b: &Index) {
        assert_eq!(a.len(), b.len());
        assert_eq!(a.root_path(), b.root_path());
        assert_eq!(a.root_frn(), b.root_frn());
        assert_eq!(a.source(), b.source());
        assert_eq!(a.journal(), b.journal());
        for sa in a.slots() {
            let sb = b.slot_of(a.frn(sa)).expect("frn present");
            assert_eq!(a.name_bytes(sa), b.name_bytes(sb));
            assert_eq!(a.folded_bytes(sa), b.folded_bytes(sb));
            assert_eq!(
                (a.parent(sa), a.size(sa), a.mtime(sa), a.attrs(sa)),
                (b.parent(sb), b.size(sb), b.mtime(sb), b.attrs(sb))
            );
            assert_eq!(a.path_of(sa), b.path_of(sb));
        }
    }

    #[test]
    fn save_and_load_round_trip_in_temp_dir() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("volume-d.boltidx");
        assert!(path.starts_with(dir.path()));
        let ix = sample();
        save(&ix, &path).unwrap();
        let loaded = load(&path).unwrap();
        assert_same(&ix, &loaded);
        assert_eq!(loaded.tombstones(), 0);
        // Saving again replaces the file and leaves no temporary file behind.
        let mut ix2 = sample();
        ix2.remove(200);
        save(&ix2, &path).unwrap();
        assert_same(&ix2, &load(&path).unwrap());
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("volume-d.boltidx")]);

        let scan = Index::new("E:\\", 1 << 63, IndexSource::Scan);
        save(&scan, &path).unwrap();
        let loaded = load(&path).unwrap();
        assert!(loaded.is_empty());
        assert_eq!(loaded.source(), IndexSource::Scan);
        assert_eq!(loaded.journal(), None);

        assert!(matches!(
            load(&dir.path().join("missing.boltidx")),
            Err(PersistError::Io(_))
        ));
    }

    #[test]
    fn truncated_files_are_rejected() {
        let bytes = to_bytes(&sample());
        for cut in (0..bytes.len()).step_by(7).chain([bytes.len() - 1]) {
            assert!(
                matches!(from_bytes(&bytes[..cut]), Err(PersistError::Truncated)),
                "cut at {cut}"
            );
        }
        let mut longer = bytes.clone();
        longer.extend_from_slice(&[0; 3]);
        assert!(matches!(from_bytes(&longer), Err(PersistError::BadHeader)));
    }

    #[test]
    fn corrupt_and_hostile_files_are_rejected() {
        let good = to_bytes(&sample());
        assert!(from_bytes(&good).is_ok());

        let mut b = good.clone();
        b[0] = b'X';
        assert!(matches!(from_bytes(&b), Err(PersistError::BadMagic)));
        let mut b = good.clone();
        b[8] = 9;
        assert!(matches!(from_bytes(&b), Err(PersistError::BadVersion(9))));

        // Every single-byte change after the magic and version must be caught one way or another.
        let mut x = 0x5555_AAAA_1234_9876u64;
        for _ in 0..3000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let pos = 12 + (x % (good.len() as u64 - 12)) as usize;
            let mut b = good.clone();
            b[pos] ^= 1 << (x >> 61);
            assert!(from_bytes(&b).is_err(), "flip at {pos} went unnoticed");
        }

        // Oversized claims: huge entry and name counts must be refused without allocating for them.
        for (field, value) in [
            (16usize, u64::MAX),
            (16, 1 << 40),
            (24, u64::MAX),
            (24, 1 << 33),
            (64, 1 << 20),
            (40, 2),
        ] {
            let mut b = good.clone();
            b[field..field + 8].copy_from_slice(&value.to_le_bytes());
            assert!(matches!(from_bytes(&b), Err(PersistError::BadHeader)), "field {field}");
        }
        // Plausible but wrong count: sizes no longer add up.
        let mut b = good.clone();
        b[16..24].copy_from_slice(&((sample().len() as u64) + 1).to_le_bytes());
        assert!(matches!(from_bytes(&b), Err(PersistError::Truncated)));

        // Random bytes with a valid magic and version.
        for round in 0..2000u64 {
            let len = (x % 400) as usize;
            let mut b: Vec<u8> = (0..len + round as usize % 3)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u8
                })
                .collect();
            if b.len() >= 12 {
                b[..8].copy_from_slice(MAGIC);
                b[8..12].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
            }
            assert!(from_bytes(&b).is_err());
        }
    }

    #[test]
    fn consistent_checksum_with_bad_contents_is_corrupt() {
        // Rewrite a name offset to point outside the pool, then fix the checksum.
        let mut b = to_bytes(&sample());
        let root_len = u64_at(&b, 64) as usize;
        let first_off = FIXED_HEADER + root_len;
        b[first_off..first_off + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let end = b.len() - 8;
        let sum = checksum(&b[..end]);
        b[end..].copy_from_slice(&sum.to_le_bytes());
        assert!(matches!(from_bytes(&b), Err(PersistError::Corrupt)));

        // Duplicate FRN.
        let ix = sample();
        let n = ix.len();
        let mut b = to_bytes(&ix);
        let frn_col = FIXED_HEADER + root_len + n * 6;
        let first: [u8; 8] = b[frn_col..frn_col + 8].try_into().unwrap();
        b[frn_col + 8..frn_col + 16].copy_from_slice(&first);
        let sum = checksum(&b[..end]);
        b[end..].copy_from_slice(&sum.to_le_bytes());
        assert!(matches!(from_bytes(&b), Err(PersistError::Corrupt)));
    }
}
