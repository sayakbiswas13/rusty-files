//! Wire protocol between the unelevated app and `bolt-service`, spoken over a local named pipe.
//!
//! Every message is one frame:
//!
//! ```text
//! u32 LE  length of everything after this field (4 + body length)
//! u16 LE  protocol version
//! u16 LE  message type
//! ...     body
//! ```
//!
//! The message set is **read-only by construction**: a request can ask for the protocol version, a volume's
//! journal state, a stream of index entries, or journal changes since a USN. There is no request that writes,
//! deletes or executes anything, and no request carries a path: a volume is named by a single drive letter.
//!
//! Requests are tiny and strictly bounded ([`MAX_REQUEST_FRAME`]); the service reads the length prefix first and
//! refuses anything larger before reading more. Parsing is pure ([`parse_request`], [`parse_response`]) and
//! treats its input as hostile.

use std::io::{Read, Write};

use crate::usn::{JournalInfo, JournalState, UsnEvent, UsnEventKind};

/// Name of the service's pipe.
pub const PIPE_NAME: &str = r"\\.\pipe\bolt-index-v1";
pub const PROTOCOL_VERSION: u16 = 1;
/// Bytes before the body: length, version, type.
pub const HEADER_LEN: usize = 8;
/// Largest request frame (including the length prefix) the service accepts.
pub const MAX_REQUEST_FRAME: usize = HEADER_LEN + 24;
/// Largest response frame (including the length prefix) a client accepts.
pub const MAX_RESPONSE_FRAME: usize = 1 << 20;
/// A batch is flushed once its frame would exceed this size.
pub const BATCH_TARGET: usize = 256 * 1024;
/// Longest name carried in an entry or event (255 UTF-16 units encode to at most 765 WTF-8 bytes).
pub const MAX_NAME_LEN: usize = 1024;

const REQ_HELLO: u16 = 1;
const REQ_QUERY_VOLUME: u16 = 2;
const REQ_STREAM_INDEX: u16 = 3;
const REQ_READ_USN: u16 = 4;

const RESP_HELLO: u16 = 0x81;
const RESP_VOLUME_INFO: u16 = 0x82;
const RESP_INDEX_BATCH: u16 = 0x83;
const RESP_INDEX_END: u16 = 0x84;
const RESP_USN_BATCH: u16 = 0x85;
const RESP_USN_END: u16 = 0x86;
const RESP_ERROR: u16 = 0xFF;

const ENTRY_FIXED: usize = 8 + 8 + 8 + 8 + 4 + 2;
const EVENT_FIXED: usize = 1 + 8 + 8 + 8 + 8 + 4 + 4 + 2;

/// A request from the app to the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Ask for the service's protocol and build version.
    Hello,
    /// Ask for the change-journal state of a volume. `volume` is an uppercase ASCII drive letter.
    QueryVolume { volume: u8 },
    /// Ask for every index entry of a volume that the caller may see.
    StreamIndex { volume: u8 },
    /// Ask for the changes recorded in the journal `journal_id` from `start_usn` on.
    ReadUsn {
        volume: u8,
        journal_id: u64,
        start_usn: i64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtoError {
    /// Fewer bytes than the header or the declared length.
    Truncated,
    /// The declared length disagrees with the number of bytes given, or is smaller than a header.
    LengthMismatch,
    /// The frame is larger than the limit for its direction.
    TooLarge,
    BadVersion(u16),
    UnknownType(u16),
    /// The body has the wrong size or invalid contents for its message type.
    BadBody,
    /// The volume is not a drive letter.
    BadVolume,
    /// The transport failed or closed.
    Io(std::io::ErrorKind),
}

impl std::fmt::Display for ProtoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ProtoError {}

/// Error codes the service can return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum ErrorCode {
    /// The request could not be parsed. The service closes the connection after sending this.
    BadRequest = 1,
    UnsupportedVersion = 2,
    /// The volume is not a local fixed NTFS volume.
    VolumeNotEligible = 3,
    /// The service could not open the volume or read its MFT or journal.
    NotAvailable = 4,
    /// The journal position in the request is no longer valid: rebuild with `StreamIndex`.
    RebuildRequired = 5,
    /// The service could not impersonate the caller, so nothing can be shown.
    AccessCheckFailed = 6,
    Internal = 7,
}

impl ErrorCode {
    fn from_u16(v: u16) -> Option<Self> {
        Some(match v {
            1 => Self::BadRequest,
            2 => Self::UnsupportedVersion,
            3 => Self::VolumeNotEligible,
            4 => Self::NotAvailable,
            5 => Self::RebuildRequired,
            6 => Self::AccessCheckFailed,
            7 => Self::Internal,
            _ => return None,
        })
    }
}

/// One index entry inside an [`Response::IndexBatch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireEntry<'a> {
    pub frn: u64,
    pub parent: u64,
    pub size: u64,
    pub mtime: i64,
    pub attrs: u32,
    /// WTF-8 name.
    pub name: &'a [u8],
}

/// A validated batch of entries in wire form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryBatch {
    count: u32,
    data: Vec<u8>,
}

impl EntryBatch {
    pub fn new() -> Self {
        Self {
            count: 0,
            data: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.count as usize
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// True once the batch is large enough to send.
    pub fn is_full(&self) -> bool {
        self.data.len() >= BATCH_TARGET
    }

    /// Adds an entry. Returns false (and adds nothing) if the name is longer than [`MAX_NAME_LEN`].
    pub fn push(&mut self, e: &WireEntry<'_>) -> bool {
        if e.name.len() > MAX_NAME_LEN {
            return false;
        }
        self.data.extend_from_slice(&e.frn.to_le_bytes());
        self.data.extend_from_slice(&e.parent.to_le_bytes());
        self.data.extend_from_slice(&e.size.to_le_bytes());
        self.data.extend_from_slice(&e.mtime.to_le_bytes());
        self.data.extend_from_slice(&e.attrs.to_le_bytes());
        self.data.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        self.data.extend_from_slice(e.name);
        self.count += 1;
        true
    }

    pub fn clear(&mut self) {
        self.count = 0;
        self.data.clear();
    }

    /// Iterates over the entries.
    pub fn iter(&self) -> impl Iterator<Item = WireEntry<'_>> {
        let mut cur = Cursor { b: &self.data, off: 0 };
        (0..self.count).map_while(move |_| read_entry(&mut cur))
    }

    fn validate(count: u32, data: &[u8]) -> Result<(), ProtoError> {
        let mut cur = Cursor { b: data, off: 0 };
        for _ in 0..count {
            read_entry(&mut cur).ok_or(ProtoError::BadBody)?;
        }
        if cur.off != data.len() {
            return Err(ProtoError::BadBody);
        }
        Ok(())
    }
}

impl Default for EntryBatch {
    fn default() -> Self {
        Self::new()
    }
}

/// A response from the service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Hello {
        service_version: u32,
    },
    VolumeInfo(JournalInfo),
    /// Part of the answer to `StreamIndex`; more batches or an `IndexEnd` follow.
    IndexBatch(EntryBatch),
    /// End of a `StreamIndex` answer. `journal` is the position the entries are consistent with.
    IndexEnd {
        root_frn: u64,
        journal: JournalState,
        entries: u64,
    },
    /// Part of the answer to `ReadUsn`; more batches or a `UsnEnd` follow.
    UsnBatch(Vec<UsnEvent>),
    /// End of a `ReadUsn` answer: the position to ask from next time.
    UsnEnd(JournalState),
    Error(ErrorCode),
}

struct Cursor<'a> {
    b: &'a [u8],
    off: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.off..self.off.checked_add(n)?)?;
        self.off += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn i64(&mut self) -> Option<i64> {
        Some(self.u64()? as i64)
    }
    fn done(&self) -> bool {
        self.off == self.b.len()
    }
}

fn read_entry<'a>(cur: &mut Cursor<'a>) -> Option<WireEntry<'a>> {
    let frn = cur.u64()?;
    let parent = cur.u64()?;
    let size = cur.u64()?;
    let mtime = cur.i64()?;
    let attrs = cur.u32()?;
    let name_len = usize::from(cur.u16()?);
    if name_len > MAX_NAME_LEN {
        return None;
    }
    let name = cur.take(name_len)?;
    Some(WireEntry {
        frn,
        parent,
        size,
        mtime,
        attrs,
        name,
    })
}

/// Checks the frame header against `max_frame` and returns `(message type, body)`.
fn split_frame(frame: &[u8], max_frame: usize) -> Result<(u16, &[u8]), ProtoError> {
    if frame.len() < 4 {
        return Err(ProtoError::Truncated);
    }
    let declared = u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
    if declared > max_frame - 4 {
        return Err(ProtoError::TooLarge);
    }
    if declared < HEADER_LEN - 4 {
        return Err(ProtoError::LengthMismatch);
    }
    if frame.len() - 4 < declared {
        return Err(ProtoError::Truncated);
    }
    if frame.len() - 4 != declared {
        return Err(ProtoError::LengthMismatch);
    }
    let version = u16::from_le_bytes([frame[4], frame[5]]);
    if version != PROTOCOL_VERSION {
        return Err(ProtoError::BadVersion(version));
    }
    let ty = u16::from_le_bytes([frame[6], frame[7]]);
    Ok((ty, &frame[HEADER_LEN..]))
}

fn volume_letter(b: u8) -> Result<u8, ProtoError> {
    if b.is_ascii_alphabetic() {
        Ok(b.to_ascii_uppercase())
    } else {
        Err(ProtoError::BadVolume)
    }
}

/// Parses one complete request frame (length prefix included). Pure; never panics on any input.
pub fn parse_request(frame: &[u8]) -> Result<Request, ProtoError> {
    let (ty, body) = split_frame(frame, MAX_REQUEST_FRAME)?;
    match ty {
        REQ_HELLO => {
            if !body.is_empty() {
                return Err(ProtoError::BadBody);
            }
            Ok(Request::Hello)
        }
        REQ_QUERY_VOLUME | REQ_STREAM_INDEX => {
            if body.len() != 1 {
                return Err(ProtoError::BadBody);
            }
            let volume = volume_letter(body[0])?;
            Ok(if ty == REQ_QUERY_VOLUME {
                Request::QueryVolume { volume }
            } else {
                Request::StreamIndex { volume }
            })
        }
        REQ_READ_USN => {
            if body.len() != 17 {
                return Err(ProtoError::BadBody);
            }
            let volume = volume_letter(body[0])?;
            let mut cur = Cursor { b: &body[1..], off: 0 };
            let journal_id = cur.u64().ok_or(ProtoError::BadBody)?;
            let start_usn = cur.i64().ok_or(ProtoError::BadBody)?;
            if start_usn < 0 {
                return Err(ProtoError::BadBody);
            }
            Ok(Request::ReadUsn {
                volume,
                journal_id,
                start_usn,
            })
        }
        other => Err(ProtoError::UnknownType(other)),
    }
}

fn frame(ty: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + body.len());
    out.extend_from_slice(&((4 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// Encodes a request as one frame.
pub fn encode_request(req: &Request) -> Vec<u8> {
    match *req {
        Request::Hello => frame(REQ_HELLO, &[]),
        Request::QueryVolume { volume } => frame(REQ_QUERY_VOLUME, &[volume]),
        Request::StreamIndex { volume } => frame(REQ_STREAM_INDEX, &[volume]),
        Request::ReadUsn {
            volume,
            journal_id,
            start_usn,
        } => {
            let mut body = vec![volume];
            body.extend_from_slice(&journal_id.to_le_bytes());
            body.extend_from_slice(&start_usn.to_le_bytes());
            frame(REQ_READ_USN, &body)
        }
    }
}

fn kind_to_u8(kind: UsnEventKind) -> u8 {
    match kind {
        UsnEventKind::Create => 1,
        UsnEventKind::Delete => 2,
        UsnEventKind::Rename => 3,
        UsnEventKind::Change => 4,
    }
}

fn kind_from_u8(v: u8) -> Option<UsnEventKind> {
    Some(match v {
        1 => UsnEventKind::Create,
        2 => UsnEventKind::Delete,
        3 => UsnEventKind::Rename,
        4 => UsnEventKind::Change,
        _ => return None,
    })
}

/// Encoded size of one event inside a `UsnBatch`.
pub fn event_wire_len(ev: &UsnEvent) -> usize {
    EVENT_FIXED + ev.name.len()
}

/// Encodes a response as one frame. Events whose names exceed [`MAX_NAME_LEN`] are left out.
/// The caller keeps batches under [`MAX_RESPONSE_FRAME`] (see [`EntryBatch::is_full`], [`event_wire_len`]).
pub fn encode_response(resp: &Response) -> Vec<u8> {
    match resp {
        Response::Hello { service_version } => {
            let mut body = PROTOCOL_VERSION.to_le_bytes().to_vec();
            body.extend_from_slice(&service_version.to_le_bytes());
            frame(RESP_HELLO, &body)
        }
        Response::VolumeInfo(info) => {
            let mut body = info.journal_id.to_le_bytes().to_vec();
            body.extend_from_slice(&info.first_usn.to_le_bytes());
            body.extend_from_slice(&info.next_usn.to_le_bytes());
            frame(RESP_VOLUME_INFO, &body)
        }
        Response::IndexBatch(batch) => {
            let mut body = Vec::with_capacity(4 + batch.data.len());
            body.extend_from_slice(&batch.count.to_le_bytes());
            body.extend_from_slice(&batch.data);
            frame(RESP_INDEX_BATCH, &body)
        }
        Response::IndexEnd {
            root_frn,
            journal,
            entries,
        } => {
            let mut body = root_frn.to_le_bytes().to_vec();
            body.extend_from_slice(&journal.journal_id.to_le_bytes());
            body.extend_from_slice(&journal.next_usn.to_le_bytes());
            body.extend_from_slice(&entries.to_le_bytes());
            frame(RESP_INDEX_END, &body)
        }
        Response::UsnBatch(events) => {
            let mut body = vec![0u8; 4];
            let mut count = 0u32;
            for ev in events.iter().filter(|ev| ev.name.len() <= MAX_NAME_LEN) {
                body.push(kind_to_u8(ev.kind));
                body.extend_from_slice(&ev.frn.to_le_bytes());
                body.extend_from_slice(&ev.parent.to_le_bytes());
                body.extend_from_slice(&ev.usn.to_le_bytes());
                body.extend_from_slice(&ev.timestamp.to_le_bytes());
                body.extend_from_slice(&ev.reason.to_le_bytes());
                body.extend_from_slice(&ev.attrs.to_le_bytes());
                body.extend_from_slice(&(ev.name.len() as u16).to_le_bytes());
                body.extend_from_slice(&ev.name);
                count += 1;
            }
            body[..4].copy_from_slice(&count.to_le_bytes());
            frame(RESP_USN_BATCH, &body)
        }
        Response::UsnEnd(state) => {
            let mut body = state.journal_id.to_le_bytes().to_vec();
            body.extend_from_slice(&state.next_usn.to_le_bytes());
            frame(RESP_USN_END, &body)
        }
        Response::Error(code) => frame(RESP_ERROR, &(*code as u16).to_le_bytes()),
    }
}

/// Parses one complete response frame (length prefix included). Pure; never panics on any input.
pub fn parse_response(frame: &[u8]) -> Result<Response, ProtoError> {
    let (ty, body) = split_frame(frame, MAX_RESPONSE_FRAME)?;
    let mut cur = Cursor { b: body, off: 0 };
    let bad = ProtoError::BadBody;
    let resp = match ty {
        RESP_HELLO => {
            let version = cur.u16().ok_or(bad)?;
            if version != PROTOCOL_VERSION {
                return Err(ProtoError::BadVersion(version));
            }
            Response::Hello {
                service_version: cur.u32().ok_or(bad)?,
            }
        }
        RESP_VOLUME_INFO => Response::VolumeInfo(JournalInfo {
            journal_id: cur.u64().ok_or(bad)?,
            first_usn: cur.i64().ok_or(bad)?,
            next_usn: cur.i64().ok_or(bad)?,
        }),
        RESP_INDEX_BATCH => {
            let count = cur.u32().ok_or(bad)?;
            let data = &body[4..];
            // Each entry needs at least ENTRY_FIXED bytes, so an inflated count is rejected before any work.
            if (count as usize)
                .checked_mul(ENTRY_FIXED)
                .is_none_or(|min| min > data.len())
            {
                return Err(bad);
            }
            EntryBatch::validate(count, data)?;
            return Ok(Response::IndexBatch(EntryBatch {
                count,
                data: data.to_vec(),
            }));
        }
        RESP_INDEX_END => Response::IndexEnd {
            root_frn: cur.u64().ok_or(bad)?,
            journal: JournalState {
                journal_id: cur.u64().ok_or(bad)?,
                next_usn: cur.i64().ok_or(bad)?,
            },
            entries: cur.u64().ok_or(bad)?,
        },
        RESP_USN_BATCH => {
            let count = cur.u32().ok_or(bad)? as usize;
            if count.checked_mul(EVENT_FIXED).is_none_or(|min| min > body.len() - 4) {
                return Err(bad);
            }
            let mut events = Vec::with_capacity(count);
            for _ in 0..count {
                let kind = kind_from_u8(cur.u8().ok_or(bad)?).ok_or(bad)?;
                let frn = cur.u64().ok_or(bad)?;
                let parent = cur.u64().ok_or(bad)?;
                let usn = cur.i64().ok_or(bad)?;
                let timestamp = cur.i64().ok_or(bad)?;
                let reason = cur.u32().ok_or(bad)?;
                let attrs = cur.u32().ok_or(bad)?;
                let name_len = usize::from(cur.u16().ok_or(bad)?);
                if name_len > MAX_NAME_LEN {
                    return Err(bad);
                }
                let name = cur.take(name_len).ok_or(bad)?.to_vec();
                events.push(UsnEvent {
                    kind,
                    frn,
                    parent,
                    usn,
                    timestamp,
                    reason,
                    attrs,
                    name,
                });
            }
            Response::UsnBatch(events)
        }
        RESP_USN_END => Response::UsnEnd(JournalState {
            journal_id: cur.u64().ok_or(bad)?,
            next_usn: cur.i64().ok_or(bad)?,
        }),
        RESP_ERROR => Response::Error(ErrorCode::from_u16(cur.u16().ok_or(bad)?).ok_or(bad)?),
        other => return Err(ProtoError::UnknownType(other)),
    };
    if !cur.done() {
        return Err(bad);
    }
    Ok(resp)
}

/// Reads one frame from a stream, refusing frames larger than `max_frame` **before** reading their body.
/// Returns the whole frame including the length prefix. A clean end of stream before the first byte yields
/// `Io(UnexpectedEof)`.
pub fn read_frame<R: Read>(reader: &mut R, max_frame: usize) -> Result<Vec<u8>, ProtoError> {
    let mut len = [0u8; 4];
    reader.read_exact(&mut len).map_err(|e| ProtoError::Io(e.kind()))?;
    let declared = u32::from_le_bytes(len) as usize;
    if declared > max_frame - 4 {
        return Err(ProtoError::TooLarge);
    }
    if declared < HEADER_LEN - 4 {
        return Err(ProtoError::LengthMismatch);
    }
    let mut frame = vec![0u8; 4 + declared];
    frame[..4].copy_from_slice(&len);
    reader
        .read_exact(&mut frame[4..])
        .map_err(|e| ProtoError::Io(e.kind()))?;
    Ok(frame)
}

/// Writes one already-encoded frame.
pub fn write_frame<W: Write>(writer: &mut W, frame: &[u8]) -> Result<(), ProtoError> {
    writer.write_all(frame).map_err(|e| ProtoError::Io(e.kind()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn all_requests() -> Vec<Request> {
        vec![
            Request::Hello,
            Request::QueryVolume { volume: b'C' },
            Request::StreamIndex { volume: b'D' },
            Request::ReadUsn {
                volume: b'Z',
                journal_id: 0x0123_4567_89AB_CDEF,
                start_usn: 987_654_321,
            },
        ]
    }

    #[test]
    fn requests_round_trip_and_fit_the_limit() {
        for req in all_requests() {
            let bytes = encode_request(&req);
            assert!(bytes.len() <= MAX_REQUEST_FRAME);
            assert_eq!(parse_request(&bytes), Ok(req));
        }
        // Lowercase letters are normalised.
        let mut f = encode_request(&Request::QueryVolume { volume: b'C' });
        f[8] = b'c';
        assert_eq!(parse_request(&f), Ok(Request::QueryVolume { volume: b'C' }));
    }

    #[test]
    fn truncated_requests_are_rejected() {
        for req in all_requests() {
            let bytes = encode_request(&req);
            for cut in 0..bytes.len() {
                assert_eq!(
                    parse_request(&bytes[..cut]),
                    Err(ProtoError::Truncated),
                    "{req:?} cut at {cut}"
                );
            }
            let mut longer = bytes.clone();
            longer.push(0);
            assert_eq!(parse_request(&longer), Err(ProtoError::LengthMismatch));
        }
    }

    #[test]
    fn oversized_wrong_version_and_unknown_requests_are_rejected() {
        // Declares a huge length.
        let mut f = encode_request(&Request::Hello);
        f[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse_request(&f), Err(ProtoError::TooLarge));
        // One byte over the limit, with a consistent length.
        let body = vec![0u8; MAX_REQUEST_FRAME - HEADER_LEN + 1];
        assert_eq!(parse_request(&frame(REQ_HELLO, &body)), Err(ProtoError::TooLarge));
        // Length smaller than a header.
        assert_eq!(parse_request(&[2, 0, 0, 0, 1, 0]), Err(ProtoError::LengthMismatch));
        // Wrong version.
        let mut f = encode_request(&Request::Hello);
        f[4] = 2;
        assert_eq!(parse_request(&f), Err(ProtoError::BadVersion(2)));
        f[4] = 0;
        assert_eq!(parse_request(&f), Err(ProtoError::BadVersion(0)));
        // Unknown types, including every response type and anything that might mean "write".
        for ty in [0u16, 5, 6, 100, RESP_HELLO, RESP_INDEX_BATCH, RESP_ERROR, u16::MAX] {
            assert_eq!(parse_request(&frame(ty, &[])), Err(ProtoError::UnknownType(ty)));
        }
        // Bodies of the wrong size.
        assert_eq!(parse_request(&frame(REQ_HELLO, &[0])), Err(ProtoError::BadBody));
        assert_eq!(parse_request(&frame(REQ_QUERY_VOLUME, &[])), Err(ProtoError::BadBody));
        assert_eq!(parse_request(&frame(REQ_STREAM_INDEX, b"CD")), Err(ProtoError::BadBody));
        assert_eq!(
            parse_request(&frame(REQ_READ_USN, &[b'C'; 16])),
            Err(ProtoError::BadBody)
        );
        // Volumes that are not drive letters.
        for v in [
            0u8, b'1', b'\\', b':', b'.', b'/', b'*', b'?', 0x80, 0xFF, b'@', b'[', b'`', b'{',
        ] {
            assert_eq!(
                parse_request(&frame(REQ_QUERY_VOLUME, &[v])),
                Err(ProtoError::BadVolume)
            );
            assert_eq!(
                parse_request(&frame(REQ_STREAM_INDEX, &[v])),
                Err(ProtoError::BadVolume)
            );
        }
        // Negative start USN.
        let mut body = vec![b'C'];
        body.extend_from_slice(&1u64.to_le_bytes());
        body.extend_from_slice(&(-1i64).to_le_bytes());
        assert_eq!(parse_request(&frame(REQ_READ_USN, &body)), Err(ProtoError::BadBody));
    }

    #[test]
    fn every_parsed_request_is_read_only_and_names_a_drive_letter() {
        // Exhaustive over message types for each valid body size: whatever parses must be one of the four
        // read-only requests with an uppercase drive letter.
        let mut accepted = 0;
        for ty in 0..=u16::MAX {
            for body_len in [0usize, 1, 17] {
                let body = vec![b'q'; body_len];
                if let Ok(req) = parse_request(&frame(ty, &body)) {
                    accepted += 1;
                    match req {
                        Request::Hello => {}
                        Request::QueryVolume { volume }
                        | Request::StreamIndex { volume }
                        | Request::ReadUsn { volume, .. } => {
                            assert_eq!(volume, b'Q')
                        }
                    }
                }
            }
        }
        assert_eq!(accepted, 4);
    }

    #[test]
    fn random_request_bytes_never_panic() {
        let mut rng = Rng(0x0123_4567_89AB_CDEF);
        let valid: Vec<Vec<u8>> = all_requests().iter().map(encode_request).collect();
        let mut ok = 0u32;
        for round in 0..300_000u32 {
            let bytes: Vec<u8> = match round % 3 {
                // Pure noise of random length.
                0 => {
                    let len = (rng.next() % 64) as usize;
                    (0..len).map(|_| rng.next() as u8).collect()
                }
                // A valid frame with a few bytes changed.
                1 => {
                    let mut b = valid[(rng.next() % 4) as usize].clone();
                    for _ in 0..(1 + rng.next() % 3) {
                        let pos = (rng.next() % b.len() as u64) as usize;
                        b[pos] = rng.next() as u8;
                    }
                    b
                }
                // A consistent header with a random type and body.
                _ => {
                    let len = (rng.next() % 40) as usize;
                    let body: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
                    frame((rng.next() % 8) as u16, &body)
                }
            };
            if let Ok(req) = parse_request(&bytes) {
                ok += 1;
                // Anything accepted re-encodes to an equivalent canonical request.
                assert_eq!(parse_request(&encode_request(&req)), Ok(req));
            }
        }
        assert!(ok > 0);
    }

    fn sample_responses() -> Vec<Response> {
        let mut batch = EntryBatch::new();
        assert!(batch.push(&WireEntry {
            frn: 1,
            parent: 5,
            size: 10,
            mtime: -3,
            attrs: 0x20,
            name: b"a.txt"
        }));
        assert!(batch.push(&WireEntry {
            frn: 2,
            parent: 5,
            size: u64::MAX,
            mtime: 7,
            attrs: 0x10,
            name: "dïr".as_bytes()
        }));
        assert!(batch.push(&WireEntry {
            frn: 3,
            parent: 2,
            size: 0,
            mtime: 0,
            attrs: 0,
            name: b""
        }));
        assert!(!batch.push(&WireEntry {
            frn: 4,
            parent: 2,
            size: 0,
            mtime: 0,
            attrs: 0,
            name: &[b'x'; MAX_NAME_LEN + 1]
        }));
        let ev = |kind, name: &str| UsnEvent {
            kind,
            frn: 9,
            parent: 5,
            usn: 100,
            timestamp: 200,
            reason: 0x100,
            attrs: 0x20,
            name: name.into(),
        };
        vec![
            Response::Hello { service_version: 3 },
            Response::VolumeInfo(JournalInfo {
                journal_id: 77,
                first_usn: 10,
                next_usn: 90,
            }),
            Response::IndexBatch(batch),
            Response::IndexBatch(EntryBatch::new()),
            Response::IndexEnd {
                root_frn: 5,
                journal: JournalState {
                    journal_id: 77,
                    next_usn: 90,
                },
                entries: 3,
            },
            Response::UsnBatch(vec![
                ev(UsnEventKind::Create, "new.txt"),
                ev(UsnEventKind::Delete, ""),
                ev(UsnEventKind::Rename, "b"),
                ev(UsnEventKind::Change, "c"),
            ]),
            Response::UsnEnd(JournalState {
                journal_id: 77,
                next_usn: 95,
            }),
            Response::Error(ErrorCode::RebuildRequired),
        ]
    }

    #[test]
    fn responses_round_trip() {
        for resp in sample_responses() {
            let bytes = encode_response(&resp);
            assert_eq!(parse_response(&bytes).as_ref(), Ok(&resp));
            for cut in 0..bytes.len() {
                assert!(parse_response(&bytes[..cut]).is_err());
            }
        }
        if let Response::IndexBatch(b) = &sample_responses()[2] {
            let names: Vec<&[u8]> = b.iter().map(|e| e.name).collect();
            assert_eq!(names, vec![&b"a.txt"[..], "dïr".as_bytes(), b""]);
            assert_eq!(b.len(), 3);
        }
    }

    #[test]
    fn hostile_responses_are_rejected_without_panic() {
        // A batch claiming four billion entries in a few bytes.
        let mut body = u32::MAX.to_le_bytes().to_vec();
        body.extend_from_slice(&[0u8; 64]);
        assert_eq!(
            parse_response(&frame(RESP_INDEX_BATCH, &body)),
            Err(ProtoError::BadBody)
        );
        assert_eq!(parse_response(&frame(RESP_USN_BATCH, &body)), Err(ProtoError::BadBody));
        assert_eq!(
            parse_response(&frame(RESP_ERROR, &99u16.to_le_bytes())),
            Err(ProtoError::BadBody)
        );
        let big = vec![0u8; MAX_RESPONSE_FRAME];
        assert_eq!(
            parse_response(&frame(RESP_INDEX_BATCH, &big)),
            Err(ProtoError::TooLarge)
        );

        let mut rng = Rng(0xFEED_FACE_CAFE_BEEF);
        let valid: Vec<Vec<u8>> = sample_responses().iter().map(encode_response).collect();
        for round in 0..200_000u32 {
            let bytes: Vec<u8> = if round % 2 == 0 {
                let mut b = valid[(rng.next() % valid.len() as u64) as usize].clone();
                for _ in 0..(1 + rng.next() % 4) {
                    let pos = (rng.next() % b.len() as u64) as usize;
                    b[pos] = rng.next() as u8;
                }
                b
            } else {
                let len = (rng.next() % 96) as usize;
                let body: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
                frame(0x80 + (rng.next() % 8) as u16, &body)
            };
            if let Ok(Response::IndexBatch(b)) = parse_response(&bytes) {
                assert_eq!(b.iter().count(), b.len());
            }
        }
    }

    #[test]
    fn read_frame_refuses_large_frames_before_reading_them() {
        let good = encode_request(&Request::StreamIndex { volume: b'C' });
        let mut stream = std::io::Cursor::new(good.clone());
        assert_eq!(read_frame(&mut stream, MAX_REQUEST_FRAME), Ok(good));
        assert_eq!(
            read_frame(&mut stream, MAX_REQUEST_FRAME),
            Err(ProtoError::Io(std::io::ErrorKind::UnexpectedEof))
        );

        // Only the length prefix is present; a reader that tried to read the body would hit EOF instead.
        let mut stream = std::io::Cursor::new(1_000_000u32.to_le_bytes().to_vec());
        assert_eq!(read_frame(&mut stream, MAX_REQUEST_FRAME), Err(ProtoError::TooLarge));
        let mut stream = std::io::Cursor::new(vec![1, 0, 0, 0, 9]);
        assert_eq!(
            read_frame(&mut stream, MAX_REQUEST_FRAME),
            Err(ProtoError::LengthMismatch)
        );
        let mut stream = std::io::Cursor::new(vec![9, 0, 0, 0, 1, 0]);
        assert_eq!(
            read_frame(&mut stream, MAX_REQUEST_FRAME),
            Err(ProtoError::Io(std::io::ErrorKind::UnexpectedEof))
        );
    }
}
