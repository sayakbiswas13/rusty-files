//! Raw volume access: streaming the MFT and reading the USN journal.
//!
//! Opening `\\.\X:` for reading needs administrator rights, so [`Volume::open`] only succeeds inside
//! `bolt-service`. Unelevated callers get [`VolumeError::NotAvailable`] and should use the service
//! ([`crate::client`]) or the fallback scan ([`crate::scan`]).
//!
//! The MFT walking logic ([`MftReader`], [`build_index_from`]) is generic over [`BlockSource`] so that it is
//! tested against in-memory volume images; only [`Volume`] itself touches Win32.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    ReadFile,
};
use windows::Win32::System::IO::{DeviceIoControl, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0};
use windows::Win32::System::Ioctl::{
    FSCTL_GET_NTFS_VOLUME_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, NTFS_VOLUME_DATA_BUFFER,
    READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
};
use windows::core::PCWSTR;

use crate::index::{FRN_RECORD_MASK, Index};
use crate::mft::{self, ATTR_ATTRIBUTE_LIST, ATTR_DATA, MftBuilder, MftStats, Run};
use crate::usn::{self, ApplyStats, JournalInfo, JournalState, UsnEvent};

const GENERIC_READ: u32 = 0x8000_0000;
const ERROR_INVALID_FUNCTION: u32 = 1;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_NOT_READY: u32 = 21;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_JOURNAL_DELETE_IN_PROGRESS: u32 = 1178;
const ERROR_JOURNAL_NOT_ACTIVE: u32 = 1179;
const ERROR_JOURNAL_ENTRY_DELETED: u32 = 1181;

/// Records read from the MFT per call.
const CHUNK_BYTES: usize = 1 << 20;
/// Largest `$ATTRIBUTE_LIST` of `$MFT` accepted.
const MAX_ATTR_LIST_BYTES: u64 = 1 << 20;
/// Most journal events gathered in one catch-up before giving up and asking for a rebuild.
pub const MAX_CATCH_UP_EVENTS: usize = 4_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeError {
    /// The volume cannot be opened for raw reading: the process is not elevated. Use the service or the scan.
    NotAvailable,
    /// No such volume, or it is not ready.
    NotFound,
    /// The volume is not NTFS.
    NotNtfs,
    /// The volume has no active change journal.
    NoJournal,
    /// The requested journal position or journal ID is no longer valid.
    JournalReset,
    /// On-disk structures were not as expected.
    Corrupt(&'static str),
    Cancelled,
    /// Any other Win32 error code.
    Os(u32),
}

impl std::fmt::Display for VolumeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for VolumeError {}

fn map_error(e: &windows::core::Error) -> VolumeError {
    match (e.code().0 as u32) & 0xFFFF {
        ERROR_ACCESS_DENIED => VolumeError::NotAvailable,
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_NOT_READY => VolumeError::NotFound,
        ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED => VolumeError::NotNtfs,
        ERROR_JOURNAL_NOT_ACTIVE | ERROR_JOURNAL_DELETE_IN_PROGRESS => VolumeError::NoJournal,
        ERROR_JOURNAL_ENTRY_DELETED | ERROR_INVALID_PARAMETER => VolumeError::JournalReset,
        code => VolumeError::Os(code),
    }
}

/// Something that can be read at byte offsets like a raw volume.
pub trait BlockSource {
    /// Fills `buf` from `offset`. Offsets and lengths are multiples of the sector size.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), VolumeError>;
}

/// The numbers needed to find and walk the MFT (from `FSCTL_GET_NTFS_VOLUME_DATA`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtfsGeometry {
    pub bytes_per_cluster: u64,
    pub bytes_per_record: usize,
    pub mft_start_lcn: u64,
    pub mft_valid_data_length: u64,
}

/// A contiguous piece of the MFT: `clusters` clusters of the file starting at `vcn` live at `lcn` on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Extent {
    vcn: u64,
    lcn: u64,
    clusters: u64,
}

/// Appends `runs` (which must start exactly where `extents` ends) to `extents`.
fn append_runs(extents: &mut Vec<Extent>, start_vcn: u64, runs: &[Run]) -> Result<(), VolumeError> {
    let mut vcn = extents.last().map_or(0, |e| e.vcn + e.clusters);
    if vcn != start_vcn {
        return Err(VolumeError::Corrupt("$MFT data runs are not contiguous"));
    }
    for run in runs {
        let lcn = run.lcn.ok_or(VolumeError::Corrupt("$MFT has a sparse run"))?;
        extents.push(Extent {
            vcn,
            lcn,
            clusters: run.clusters,
        });
        vcn = vcn
            .checked_add(run.clusters)
            .ok_or(VolumeError::Corrupt("$MFT run overflow"))?;
    }
    Ok(())
}

/// Reads fixed-size FILE records out of a (possibly fragmented) MFT.
pub struct MftReader<'s, S: BlockSource> {
    source: &'s S,
    geometry: NtfsGeometry,
    extents: Vec<Extent>,
    records: u64,
}

impl<'s, S: BlockSource> MftReader<'s, S> {
    /// Locates the MFT: reads record 0 (`$MFT` itself) at `mft_start_lcn`, decodes its unnamed `$DATA` runs, and
    /// follows its `$ATTRIBUTE_LIST` if the run list is spread over extension records.
    pub fn new(source: &'s S, geometry: NtfsGeometry) -> Result<Self, VolumeError> {
        let rs = geometry.bytes_per_record;
        let cluster = geometry.bytes_per_cluster;
        if !(512..=65_536).contains(&rs)
            || !rs.is_multiple_of(512)
            || cluster == 0
            || !cluster.is_multiple_of(512)
            || cluster > (1 << 26)
        {
            return Err(VolumeError::Corrupt("implausible NTFS geometry"));
        }
        let mft_offset = geometry
            .mft_start_lcn
            .checked_mul(cluster)
            .ok_or(VolumeError::Corrupt("MFT offset overflow"))?;
        let mut rec0 = vec![0u8; rs];
        source.read_at(mft_offset, &mut rec0)?;
        mft::apply_fixups(&mut rec0).map_err(|_| VolumeError::Corrupt("$MFT record 0 is not a valid FILE record"))?;

        let mut reader = Self {
            source,
            geometry,
            extents: Vec::new(),
            records: 0,
        };
        let mut attr_list: Option<Vec<u8>> = None;
        for attr in mft::attributes(&rec0) {
            if attr.type_code == ATTR_DATA && attr.name_len == 0 && attr.start_vcn() == Some(0) {
                let runs = attr.run_bytes().ok_or(VolumeError::Corrupt("$MFT $DATA has no runs"))?;
                let runs = mft::decode_runs(runs).map_err(|_| VolumeError::Corrupt("$MFT data runs are malformed"))?;
                append_runs(&mut reader.extents, 0, &runs)?;
            } else if attr.type_code == ATTR_ATTRIBUTE_LIST {
                attr_list = Some(reader.read_attribute_value(&attr)?);
            }
        }
        if reader.extents.is_empty() {
            return Err(VolumeError::Corrupt("$MFT has no $DATA runs in record 0"));
        }
        if let Some(list) = attr_list {
            let mut pieces: Vec<_> = mft::parse_attribute_list(&list)
                .into_iter()
                .filter(|e| e.type_code == ATTR_DATA && e.name_len == 0 && e.start_vcn != 0)
                .collect();
            pieces.sort_by_key(|e| e.start_vcn);
            let mut rec = vec![0u8; rs];
            for piece in pieces {
                // The extension record must lie in the part of the MFT mapped so far (NTFS guarantees this).
                reader.read_mft_bytes(
                    (piece.segment & FRN_RECORD_MASK)
                        .checked_mul(rs as u64)
                        .ok_or(VolumeError::Corrupt("record offset overflow"))?,
                    &mut rec,
                )?;
                mft::apply_fixups(&mut rec).map_err(|_| VolumeError::Corrupt("$MFT extension record is invalid"))?;
                let attr = mft::attributes(&rec)
                    .find(|a| a.type_code == ATTR_DATA && a.name_len == 0 && a.start_vcn() == Some(piece.start_vcn))
                    .ok_or(VolumeError::Corrupt(
                        "$MFT extension record lacks the listed $DATA piece",
                    ))?;
                let runs = attr.run_bytes().ok_or(VolumeError::Corrupt("$MFT $DATA has no runs"))?;
                let runs = mft::decode_runs(runs).map_err(|_| VolumeError::Corrupt("$MFT data runs are malformed"))?;
                append_runs(&mut reader.extents, piece.start_vcn, &runs)?;
            }
        }
        let mapped_bytes = reader
            .extents
            .last()
            .map_or(0, |e| e.vcn + e.clusters)
            .saturating_mul(cluster);
        reader.records = geometry.mft_valid_data_length.min(mapped_bytes) / rs as u64;
        Ok(reader)
    }

    /// Value of an attribute of record 0, resident or not (bounded by [`MAX_ATTR_LIST_BYTES`]).
    fn read_attribute_value(&self, attr: &mft::Attribute<'_>) -> Result<Vec<u8>, VolumeError> {
        if let Some(v) = attr.resident_value() {
            return Ok(v.to_vec());
        }
        let size = attr
            .non_resident_size()
            .ok_or(VolumeError::Corrupt("attribute list header is malformed"))?;
        if size > MAX_ATTR_LIST_BYTES {
            return Err(VolumeError::Corrupt("attribute list is implausibly large"));
        }
        let runs = attr
            .run_bytes()
            .ok_or(VolumeError::Corrupt("attribute list has no runs"))?;
        let runs = mft::decode_runs(runs).map_err(|_| VolumeError::Corrupt("attribute list runs are malformed"))?;
        let cluster = self.geometry.bytes_per_cluster;
        let mut out = Vec::new();
        for run in runs {
            if out.len() as u64 >= size {
                break;
            }
            let lcn = run.lcn.ok_or(VolumeError::Corrupt("attribute list has a sparse run"))?;
            let want = (size - out.len() as u64).div_ceil(cluster).min(run.clusters) * cluster;
            let start = out.len();
            out.resize(start + want as usize, 0);
            let offset = lcn
                .checked_mul(cluster)
                .ok_or(VolumeError::Corrupt("attribute list offset overflow"))?;
            self.source.read_at(offset, &mut out[start..])?;
        }
        if (out.len() as u64) < size {
            return Err(VolumeError::Corrupt("attribute list runs are shorter than its size"));
        }
        out.truncate(size as usize);
        Ok(out)
    }

    /// Reads `buf.len()` bytes of the MFT file starting at file offset `offset`, across extents.
    fn read_mft_bytes(&self, mut offset: u64, buf: &mut [u8]) -> Result<(), VolumeError> {
        let cluster = self.geometry.bytes_per_cluster;
        let mut done = 0usize;
        while done < buf.len() {
            let vcn = offset / cluster;
            // Extents are sorted and contiguous: find the one containing `vcn`.
            let i = self.extents.partition_point(|e| e.vcn + e.clusters <= vcn);
            let e = self
                .extents
                .get(i)
                .ok_or(VolumeError::Corrupt("read beyond the mapped MFT"))?;
            let within = offset - e.vcn * cluster;
            let available = e.clusters * cluster - within;
            let n = ((buf.len() - done) as u64).min(available) as usize;
            let disk = e
                .lcn
                .checked_mul(cluster)
                .and_then(|b| b.checked_add(within))
                .ok_or(VolumeError::Corrupt("MFT extent offset overflow"))?;
            self.source.read_at(disk, &mut buf[done..done + n])?;
            done += n;
            offset += n as u64;
        }
        Ok(())
    }

    /// Number of record slots in the MFT (used or not).
    pub fn record_count(&self) -> u64 {
        self.records
    }

    pub fn record_size(&self) -> usize {
        self.geometry.bytes_per_record
    }

    /// Reads raw records (fixups not applied) starting at record `first`. `buf.len()` must be a multiple of the
    /// record size and the range must lie within [`Self::record_count`].
    pub fn read_records(&self, first: u64, buf: &mut [u8]) -> Result<(), VolumeError> {
        let rs = self.geometry.bytes_per_record as u64;
        let count = buf.len() as u64 / rs;
        if !(buf.len() as u64).is_multiple_of(rs) || first.checked_add(count).is_none_or(|end| end > self.records) {
            return Err(VolumeError::Corrupt("record range out of bounds"));
        }
        self.read_mft_bytes(first * rs, buf)
    }
}

/// Reads the whole MFT from `source` and builds an index rooted at `root_path` (e.g. `C:\`).
pub fn build_index_from<S: BlockSource>(
    source: &S,
    geometry: NtfsGeometry,
    root_path: &str,
    cancel: &AtomicBool,
) -> Result<(Index, MftStats), VolumeError> {
    let reader = MftReader::new(source, geometry)?;
    let rs = reader.record_size();
    let total = reader.record_count();
    let mut builder = MftBuilder::new(root_path);
    builder.reserve(usize::try_from(total).unwrap_or(usize::MAX).min(1 << 20));
    let per_chunk = (CHUNK_BYTES / rs).max(1) as u64;
    let mut buf = vec![0u8; per_chunk as usize * rs];
    let mut first = 0u64;
    while first < total {
        if cancel.load(Ordering::Relaxed) {
            return Err(VolumeError::Cancelled);
        }
        let n = per_chunk.min(total - first) as usize;
        reader.read_records(first, &mut buf[..n * rs])?;
        for (i, record) in buf[..n * rs].chunks_exact_mut(rs).enumerate() {
            builder.push_raw(record, first + i as u64);
        }
        first += n as u64;
    }
    let stats = builder.stats();
    Ok((builder.finish(), stats))
}

/// An open raw volume handle (`\\.\X:`). Read-only.
pub struct Volume {
    handle: HANDLE,
    letter: u8,
}

// SAFETY: the wrapped kernel handle may be used from any thread; all reads pass explicit offsets, so there is no
// shared file-pointer state.
unsafe impl Send for Volume {}
// SAFETY: as above; every method takes `&self` and performs independent positional I/O or IOCTLs.
unsafe impl Sync for Volume {}

impl Drop for Volume {
    fn drop(&mut self) {
        // SAFETY: `handle` was returned by CreateFileW, is owned by this struct and is closed exactly once.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Journal reads use a `u64` buffer so that the records the kernel writes are 8-byte aligned.
struct AlignedBuf(Vec<u64>);

impl AlignedBuf {
    fn new(bytes: usize) -> Self {
        Self(vec![0u64; bytes.div_ceil(8)])
    }
    fn byte_len(&self) -> usize {
        self.0.len() * 8
    }
    fn bytes(&self, len: usize) -> &[u8] {
        let len = len.min(self.byte_len());
        // SAFETY: the pointer covers `self.0.len() * 8` initialised bytes, `len` is clamped to that, and `u8` has
        // no alignment requirement. The borrow of `self` keeps the allocation alive.
        unsafe { std::slice::from_raw_parts(self.0.as_ptr().cast::<u8>(), len) }
    }
}

impl Volume {
    /// Opens the volume with drive letter `letter` (`'C'`). Fails with [`VolumeError::NotAvailable`] when the
    /// process is not elevated; this never prompts for elevation.
    pub fn open(letter: char) -> Result<Self, VolumeError> {
        if !letter.is_ascii_alphabetic() {
            return Err(VolumeError::NotFound);
        }
        let letter = letter.to_ascii_uppercase();
        let path: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain(Some(0)).collect();
        // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the call; all other arguments are plain
        // values. The returned handle is owned by the new `Volume`.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map_err(|e| map_error(&e))?;
        Ok(Self {
            handle,
            letter: letter as u8,
        })
    }

    /// Uppercase drive letter.
    pub fn letter(&self) -> char {
        self.letter as char
    }

    /// Root path such as `C:\`.
    pub fn root_path(&self) -> String {
        format!("{}:\\", self.letter as char)
    }

    /// The raw handle, for Win32 calls that need a volume hint (`OpenFileById`). Do not close it.
    pub fn raw_handle(&self) -> *mut core::ffi::c_void {
        self.handle.0
    }

    /// Geometry of the NTFS volume. [`VolumeError::NotNtfs`] for other file systems.
    pub fn geometry(&self) -> Result<NtfsGeometry, VolumeError> {
        let mut data = NTFS_VOLUME_DATA_BUFFER::default();
        let mut returned = 0u32;
        // SAFETY: the output pointer and size describe `data`, a plain-old-data struct that lives across the
        // call; `returned` is a valid out pointer; the handle is open.
        unsafe {
            DeviceIoControl(
                self.handle,
                FSCTL_GET_NTFS_VOLUME_DATA,
                None,
                0,
                Some((&raw mut data).cast()),
                size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
                Some(&raw mut returned),
                None,
            )
        }
        .map_err(|e| map_error(&e))?;
        let positive = |v: i64| u64::try_from(v).map_err(|_| VolumeError::Corrupt("negative NTFS volume data"));
        Ok(NtfsGeometry {
            bytes_per_cluster: u64::from(data.BytesPerCluster),
            bytes_per_record: data.BytesPerFileRecordSegment as usize,
            mft_start_lcn: positive(data.MftStartLcn)?,
            mft_valid_data_length: positive(data.MftValidDataLength)?,
        })
    }

    /// Current state of the change journal. [`VolumeError::NoJournal`] if none is active.
    pub fn query_journal(&self) -> Result<JournalInfo, VolumeError> {
        let mut data = USN_JOURNAL_DATA_V0::default();
        let mut returned = 0u32;
        // SAFETY: as in `geometry`: the output buffer is `data`, sized correctly and alive across the call.
        unsafe {
            DeviceIoControl(
                self.handle,
                FSCTL_QUERY_USN_JOURNAL,
                None,
                0,
                Some((&raw mut data).cast()),
                size_of::<USN_JOURNAL_DATA_V0>() as u32,
                Some(&raw mut returned),
                None,
            )
        }
        .map_err(|e| map_error(&e))?;
        Ok(JournalInfo {
            journal_id: data.UsnJournalID,
            first_usn: data.FirstUsn,
            next_usn: data.NextUsn,
        })
    }

    /// One `FSCTL_READ_USN_JOURNAL` call. Returns the number of bytes written to `buf` (next USN, then records).
    fn read_journal(&self, journal_id: u64, start_usn: i64, buf: &mut AlignedBuf) -> Result<usize, VolumeError> {
        let request = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: start_usn,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: journal_id,
        };
        let mut returned = 0u32;
        // SAFETY: the input pointer and size describe `request`; the output pointer and size describe the
        // exclusively borrowed buffer; both outlive the call; `returned` is a valid out pointer.
        unsafe {
            DeviceIoControl(
                self.handle,
                FSCTL_READ_USN_JOURNAL,
                Some((&raw const request).cast()),
                size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                Some(buf.0.as_mut_ptr().cast()),
                buf.byte_len() as u32,
                Some(&raw mut returned),
                None,
            )
        }
        .map_err(|e| map_error(&e))?;
        Ok(returned as usize)
    }

    /// Reads journal events with `from <= usn < upto`. Returns the events and the USN to continue from.
    /// [`VolumeError::JournalReset`] if the range is no longer available or holds more than
    /// [`MAX_CATCH_UP_EVENTS`] events (the caller should rebuild).
    pub fn read_events(&self, journal_id: u64, from: i64, upto: i64) -> Result<(Vec<UsnEvent>, i64), VolumeError> {
        let mut buf = AlignedBuf::new(256 * 1024);
        let mut events = Vec::new();
        let mut fresh = Vec::new();
        let mut usn = from;
        while usn < upto {
            let n = self.read_journal(journal_id, usn, &mut buf)?;
            let Some((next, records)) = usn::split_read_output(buf.bytes(n)) else {
                break;
            };
            // Keep only what precedes `upto`, so the result matches the position we report.
            fresh.clear();
            usn::parse_usn_records(records, &mut fresh);
            events.extend(fresh.drain(..).filter(|ev| ev.usn < upto));
            if events.len() > MAX_CATCH_UP_EVENTS {
                return Err(VolumeError::JournalReset);
            }
            if next <= usn {
                break;
            }
            usn = next;
        }
        Ok((events, usn.min(upto).max(from)))
    }

    /// Builds an index of this volume from its MFT, then replays the journal entries written while the MFT was
    /// being read, so the result is consistent with the returned index's [`Index::journal`] position.
    /// The index has no journal state if the volume has no active journal.
    pub fn build_index(&self, cancel: &AtomicBool) -> Result<Index, VolumeError> {
        let journal = match self.query_journal() {
            Ok(info) => Some(JournalState {
                journal_id: info.journal_id,
                next_usn: info.next_usn,
            }),
            Err(VolumeError::NoJournal) => None,
            Err(e) => return Err(e),
        };
        let geometry = self.geometry()?;
        let (mut index, _stats) = build_index_from(self, geometry, &self.root_path(), cancel)?;
        index.set_journal(journal);
        if journal.is_some() {
            self.catch_up(&mut index)?;
        }
        Ok(index)
    }

    /// Brings `index` up to date from the journal.
    pub fn catch_up(&self, index: &mut Index) -> Result<CatchUp, VolumeError> {
        let Some(state) = index.journal() else {
            return Ok(CatchUp::RebuildRequired);
        };
        let info = match self.query_journal() {
            Ok(info) => info,
            Err(VolumeError::NoJournal) => return Ok(CatchUp::RebuildRequired),
            Err(e) => return Err(e),
        };
        if usn::must_rebuild(&state, &info) {
            return Ok(CatchUp::RebuildRequired);
        }
        match self.read_events(state.journal_id, state.next_usn, info.next_usn) {
            Ok((events, next_usn)) => {
                let stats = usn::apply_events(index, &events);
                index.set_journal(Some(JournalState {
                    journal_id: state.journal_id,
                    next_usn,
                }));
                Ok(CatchUp::Applied(stats))
            }
            Err(VolumeError::JournalReset) => Ok(CatchUp::RebuildRequired),
            Err(e) => Err(e),
        }
    }
}

/// Outcome of [`Volume::catch_up`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatchUp {
    Applied(ApplyStats),
    /// The journal was recreated or has wrapped past the index's position: build the index again.
    RebuildRequired,
}

impl BlockSource for Volume {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), VolumeError> {
        let mut done = 0usize;
        while done < buf.len() {
            let pos = offset + done as u64;
            let mut overlapped = OVERLAPPED {
                Anonymous: OVERLAPPED_0 {
                    Anonymous: OVERLAPPED_0_0 {
                        Offset: pos as u32,
                        OffsetHigh: (pos >> 32) as u32,
                    },
                },
                ..Default::default()
            };
            let chunk = (buf.len() - done).min(1 << 30);
            let mut read = 0u32;
            // SAFETY: the buffer slice is valid for writes of its length; `overlapped` (used only to pass the
            // file offset on this synchronous handle) and `read` live across the call.
            unsafe {
                ReadFile(
                    self.handle,
                    Some(&mut buf[done..done + chunk]),
                    Some(&raw mut read),
                    Some(&raw mut overlapped),
                )
            }
            .map_err(|e| map_error(&e))?;
            if read == 0 {
                return Err(VolumeError::Corrupt("unexpected end of volume"));
            }
            done += read as usize;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mft::synth::{Data, Name, Record, build};

    const CLUSTER: usize = 4096;
    const RS: usize = 1024;

    struct Image(Vec<u8>);

    impl BlockSource for Image {
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), VolumeError> {
            assert!(
                offset.is_multiple_of(512) && buf.len().is_multiple_of(512),
                "unaligned volume read"
            );
            let start = usize::try_from(offset).unwrap();
            let src = self
                .0
                .get(start..start + buf.len())
                .ok_or(VolumeError::Corrupt("read past end of image"))?;
            buf.copy_from_slice(src);
            Ok(())
        }
    }

    /// Encodes runs given as `(absolute lcn, clusters)`.
    fn encode_runs(runs: &[(u64, u64)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut prev = 0i64;
        for &(lcn, clusters) in runs {
            let delta = lcn as i64 - prev;
            prev = lcn as i64;
            out.push(0x44);
            out.extend_from_slice(&(clusters as u32).to_le_bytes());
            out.extend_from_slice(&(delta as i32).to_le_bytes());
        }
        out.push(0);
        out
    }

    fn frn(seq: u16, n: u64) -> u64 {
        (u64::from(seq) << 48) | n
    }

    fn file(parent: u64, name: &str, size: usize) -> Record {
        Record {
            sequence: 1,
            in_use: true,
            std_info: Some((777, 0x20)),
            names: vec![Name {
                parent,
                namespace: 1,
                name: name.into(),
            }],
            data: vec![Data::Resident(vec![0; size])],
            ..Default::default()
        }
    }

    fn dir(parent: u64, name: &str) -> Record {
        Record {
            sequence: 1,
            in_use: true,
            is_dir: true,
            names: vec![Name {
                parent,
                namespace: 1,
                name: name.into(),
            }],
            ..Default::default()
        }
    }

    /// Lays `records` (index = record number; `None` = never-used slot) out over the MFT `runs` in a fresh image.
    fn image_with(records: &[Option<Record>], runs: &[(u64, u64)], total_clusters: usize) -> Image {
        let mut img = vec![0u8; total_clusters * CLUSTER];
        let mut mft = Vec::new();
        for r in records {
            match r {
                Some(r) => mft.extend(build(r, RS)),
                None => mft.extend(vec![0u8; RS]),
            }
        }
        let mut off = 0;
        for &(lcn, clusters) in runs {
            let len = (clusters as usize * CLUSTER).min(mft.len() - off);
            let at = lcn as usize * CLUSTER;
            img[at..at + len].copy_from_slice(&mft[off..off + len]);
            off += len;
        }
        assert_eq!(off, mft.len(), "runs too small for the records");
        Image(img)
    }

    fn user_records(root: u64) -> Vec<(u64, Record)> {
        vec![
            (24, dir(root, "Users")),
            (25, dir(frn(1, 24), "me")),
            (26, file(frn(1, 25), "first-extent.txt", 11)),
            // Records 32..39 live in the second extent and 40..47 in the third.
            (33, file(frn(1, 25), "second-extent.txt", 22)),
            (40, file(root, "third-extent.bin", 33)),
        ]
    }

    fn check_index(ix: &Index) {
        let path = |n: u64| ix.path_string(ix.slot_of(frn(1, n)).unwrap()).unwrap();
        assert_eq!(ix.len(), 5);
        assert_eq!(path(25), "T:\\Users\\me");
        assert_eq!(path(26), "T:\\Users\\me\\first-extent.txt");
        assert_eq!(path(33), "T:\\Users\\me\\second-extent.txt");
        assert_eq!(path(40), "T:\\third-extent.bin");
        assert_eq!(ix.size(ix.slot_of(frn(1, 33)).unwrap()), 22);
        assert_eq!(ix.mtime(ix.slot_of(frn(1, 40)).unwrap()), 777);
    }

    #[test]
    fn reads_a_fragmented_mft_from_an_image() {
        let root = frn(5, 5);
        // 48 records = 12 clusters (4 records each), in three runs placed out of order on "disk".
        let runs = [(10u64, 8u64), (3, 2), (20, 2)];
        let mut records: Vec<Option<Record>> = vec![None; 48];
        let mft_size = (48 * RS) as u64;
        records[0] = Some(Record {
            sequence: 1,
            in_use: true,
            names: vec![Name {
                parent: root,
                namespace: 3,
                name: "$MFT".into(),
            }],
            data: vec![Data::NonResident(0, mft_size, encode_runs(&runs))],
            ..Default::default()
        });
        records[5] = Some(Record {
            sequence: 5,
            ..dir(root, ".")
        });
        for (n, r) in user_records(root) {
            records[n as usize] = Some(r);
        }
        let image = image_with(&records, &runs, 32);
        let geometry = NtfsGeometry {
            bytes_per_cluster: CLUSTER as u64,
            bytes_per_record: RS,
            mft_start_lcn: 10,
            mft_valid_data_length: mft_size,
        };

        let reader = MftReader::new(&image, geometry).unwrap();
        assert_eq!(reader.record_count(), 48);
        let mut two = vec![0u8; 2 * RS];
        // Records 31 and 32 straddle the first and second extents.
        reader.read_records(31, &mut two).unwrap();
        assert_eq!(&two[RS..RS + 4], &[0u8; 4]);
        reader.read_records(33, &mut two[..RS]).unwrap();
        assert_eq!(&two[..4], b"FILE");
        assert!(reader.read_records(47, &mut two).is_err());
        assert!(reader.read_records(0, &mut two[..100]).is_err());

        let never = AtomicBool::new(false);
        let (ix, stats) = build_index_from(&image, geometry, "T:\\", &never).unwrap();
        assert_eq!(stats.records_seen, 48);
        assert_eq!(ix.root_frn(), root);
        check_index(&ix);

        let cancelled = AtomicBool::new(true);
        assert_eq!(
            build_index_from(&image, geometry, "T:\\", &cancelled).unwrap_err(),
            VolumeError::Cancelled
        );
    }

    #[test]
    fn follows_the_attribute_list_of_a_heavily_fragmented_mft() {
        let root = frn(5, 5);
        let runs = [(10u64, 8u64), (3, 2), (20, 2)];
        let mut records: Vec<Option<Record>> = vec![None; 48];
        let mft_size = (48 * RS) as u64;
        // Record 0 maps only the first run; record 16 (an extension record inside the first run) maps the rest.
        let mut list = Vec::new();
        for (ty, vcn, seg) in [(0x30u32, 0u64, frn(1, 0)), (0x80, 0, frn(1, 0)), (0x80, 8, frn(1, 16))] {
            let mut e = vec![0u8; 0x20];
            e[0..4].copy_from_slice(&ty.to_le_bytes());
            e[4..6].copy_from_slice(&0x20u16.to_le_bytes());
            e[8..16].copy_from_slice(&vcn.to_le_bytes());
            e[16..24].copy_from_slice(&seg.to_le_bytes());
            list.extend(e);
        }
        records[0] = Some(Record {
            sequence: 1,
            in_use: true,
            names: vec![Name {
                parent: root,
                namespace: 3,
                name: "$MFT".into(),
            }],
            extra: vec![(ATTR_ATTRIBUTE_LIST, list)],
            data: vec![Data::NonResident(0, mft_size, encode_runs(&runs[..1]))],
            ..Default::default()
        });
        // Second piece: runs relative to nothing (first run of this piece is absolute).
        records[16] = Some(Record {
            sequence: 1,
            in_use: true,
            base_frn: frn(1, 0),
            data: vec![Data::NonResident(8, 0, encode_runs(&runs[1..]))],
            ..Default::default()
        });
        records[5] = Some(Record {
            sequence: 5,
            ..dir(root, ".")
        });
        for (n, r) in user_records(root) {
            records[n as usize] = Some(r);
        }
        let image = image_with(&records, &runs, 32);
        let geometry = NtfsGeometry {
            bytes_per_cluster: CLUSTER as u64,
            bytes_per_record: RS,
            mft_start_lcn: 10,
            mft_valid_data_length: mft_size,
        };
        let never = AtomicBool::new(false);
        let (ix, _) = build_index_from(&image, geometry, "T:\\", &never).unwrap();
        check_index(&ix);
    }

    #[test]
    fn broken_images_give_errors_not_panics() {
        let never = AtomicBool::new(false);
        let geometry = NtfsGeometry {
            bytes_per_cluster: CLUSTER as u64,
            bytes_per_record: RS,
            mft_start_lcn: 1,
            mft_valid_data_length: 1 << 20,
        };
        // All zeros: record 0 is not a FILE record.
        let blank = Image(vec![0u8; 16 * CLUSTER]);
        assert!(matches!(
            build_index_from(&blank, geometry, "T:\\", &never),
            Err(VolumeError::Corrupt(_))
        ));
        // MFT start beyond the image.
        let far = NtfsGeometry {
            mft_start_lcn: 1 << 40,
            ..geometry
        };
        assert!(build_index_from(&blank, far, "T:\\", &never).is_err());
        // Implausible geometry.
        for bad in [
            NtfsGeometry {
                bytes_per_record: 0,
                ..geometry
            },
            NtfsGeometry {
                bytes_per_record: 1000,
                ..geometry
            },
            NtfsGeometry {
                bytes_per_cluster: 0,
                ..geometry
            },
        ] {
            assert!(matches!(MftReader::new(&blank, bad), Err(VolumeError::Corrupt(_))));
        }
        // Record 0 whose runs point outside the image, and one with a sparse run.
        for runs in [encode_runs(&[(1, 1), (5000, 4)]), vec![0x01, 0x08, 0x00]] {
            let rec0 = Record {
                sequence: 1,
                in_use: true,
                data: vec![Data::NonResident(0, 1 << 20, runs)],
                ..Default::default()
            };
            let mut img = vec![0u8; 16 * CLUSTER];
            img[CLUSTER..CLUSTER + RS].copy_from_slice(&build(&rec0, RS));
            assert!(build_index_from(&Image(img), geometry, "T:\\", &never).is_err());
        }
    }

    #[test]
    fn opening_a_volume_unelevated_reports_not_available() {
        // Opens (or fails to open) a handle only: no MFT or journal data is read here.
        match Volume::open('C') {
            Err(e) => assert!(
                matches!(e, VolumeError::NotAvailable | VolumeError::NotFound),
                "unexpected error {e:?}"
            ),
            Ok(v) => {
                eprintln!("note: test process is elevated; raw volume access is available");
                assert_eq!(v.letter(), 'C');
            }
        }
        assert_eq!(Volume::open('1').err(), Some(VolumeError::NotFound));
        assert_eq!(Volume::open('é').err(), Some(VolumeError::NotFound));
    }
}
