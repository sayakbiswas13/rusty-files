//! Client side of the service protocol: what the (never elevated) app uses to get an MFT-built index.
//!
//! [`ServiceClient`] is generic over the transport so that the conversation logic is tested in memory;
//! [`ServiceClient::connect`] opens the real named pipe.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::index::{Index, IndexSource, NewEntry};
use crate::proto::{self, ErrorCode, ProtoError, Request, Response};
use crate::usn::{self, ApplyStats, JournalInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// The service is not installed or not running (the pipe does not exist or cannot be opened).
    /// Fall back to [`crate::scan::scan`].
    ServiceUnavailable,
    /// The service answered with an error code.
    Service(ErrorCode),
    /// The conversation broke: transport failure or a malformed or unexpected frame.
    Protocol(ProtoError),
    /// The service sent a frame that is valid but not an answer to the request.
    UnexpectedResponse,
    /// The index was not built from an MFT, or has no journal position, so it cannot be updated from the journal.
    NotUpdatable,
    Cancelled,
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ClientError {}

impl From<ProtoError> for ClientError {
    fn from(e: ProtoError) -> Self {
        Self::Protocol(e)
    }
}

/// Outcome of [`ServiceClient::update_index`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    Applied(ApplyStats),
    /// The journal was recreated or wrapped: call [`ServiceClient::build_index`] again.
    RebuildRequired,
}

/// A connection to `bolt-service`.
pub struct ServiceClient<S: Read + Write> {
    stream: S,
}

fn drive_byte(drive: char) -> Result<u8, ClientError> {
    if drive.is_ascii_alphabetic() {
        Ok(drive.to_ascii_uppercase() as u8)
    } else {
        Err(ClientError::Protocol(ProtoError::BadVolume))
    }
}

impl ServiceClient<std::fs::File> {
    /// Connects to the service's pipe ([`proto::PIPE_NAME`]).
    pub fn connect() -> Result<Self, ClientError> {
        Self::connect_to(proto::PIPE_NAME)
    }

    /// Connects to a pipe by name.
    ///
    /// The pipe is opened with only the rights the service's DACL grants interactive users (read data, write
    /// data, read attributes). The default impersonation level is left in place on purpose: the service must
    /// impersonate the caller to decide what the caller may see.
    pub fn connect_to(pipe_name: &str) -> Result<Self, ClientError> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_READ_DATA: u32 = 0x0001;
        const FILE_WRITE_DATA: u32 = 0x0002;
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        const SYNCHRONIZE: u32 = 0x0010_0000;
        const ERROR_PIPE_BUSY: i32 = 231;
        for attempt in 0..20 {
            match std::fs::OpenOptions::new()
                .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
                .share_mode(0)
                .open(pipe_name)
            {
                Ok(file) => return Ok(Self { stream: file }),
                // All instances are busy: wait briefly for one to free up.
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && attempt < 19 => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(_) => return Err(ClientError::ServiceUnavailable),
            }
        }
        Err(ClientError::ServiceUnavailable)
    }
}

impl<S: Read + Write> ServiceClient<S> {
    /// Wraps an already connected transport.
    pub fn new(stream: S) -> Self {
        Self { stream }
    }

    pub fn into_inner(self) -> S {
        self.stream
    }

    fn send(&mut self, req: &Request) -> Result<(), ClientError> {
        proto::write_frame(&mut self.stream, &proto::encode_request(req))?;
        self.stream.flush().map_err(|e| ProtoError::Io(e.kind()))?;
        Ok(())
    }

    fn receive(&mut self) -> Result<Response, ClientError> {
        let frame = proto::read_frame(&mut self.stream, proto::MAX_RESPONSE_FRAME)?;
        match proto::parse_response(&frame)? {
            Response::Error(code) => Err(ClientError::Service(code)),
            other => Ok(other),
        }
    }

    /// Returns the service's build version after checking that it speaks this protocol version.
    pub fn hello(&mut self) -> Result<u32, ClientError> {
        self.send(&Request::Hello)?;
        match self.receive()? {
            Response::Hello { service_version } => Ok(service_version),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Change-journal state of a volume.
    pub fn query_volume(&mut self, drive: char) -> Result<JournalInfo, ClientError> {
        self.send(&Request::QueryVolume {
            volume: drive_byte(drive)?,
        })?;
        match self.receive()? {
            Response::VolumeInfo(info) => Ok(info),
            _ => Err(ClientError::UnexpectedResponse),
        }
    }

    /// Asks the service for the index of `drive` (built from the MFT, filtered to what this user may see).
    /// If `cancel` is set the function returns [`ClientError::Cancelled`]; the connection must then be dropped,
    /// because the rest of the stream is still in flight.
    pub fn build_index(&mut self, drive: char, cancel: &AtomicBool) -> Result<Index, ClientError> {
        let volume = drive_byte(drive)?;
        self.send(&Request::StreamIndex { volume })?;
        let mut index = Index::new(
            &format!("{}:\\", volume as char),
            crate::index::NTFS_ROOT_FRN,
            IndexSource::Mft,
        );
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ClientError::Cancelled);
            }
            match self.receive()? {
                Response::IndexBatch(batch) => {
                    for e in batch.iter() {
                        index.insert(NewEntry {
                            frn: e.frn,
                            parent: e.parent,
                            name: e.name,
                            size: e.size,
                            mtime: e.mtime,
                            attrs: e.attrs,
                        });
                    }
                }
                Response::IndexEnd { root_frn, journal, .. } => {
                    index.set_root_frn(root_frn);
                    index.set_journal(Some(journal));
                    return Ok(index);
                }
                _ => return Err(ClientError::UnexpectedResponse),
            }
        }
    }

    /// Applies the journal changes since the index's saved position. The index is only modified once the whole
    /// answer has arrived, so a broken connection leaves it unchanged.
    pub fn update_index(&mut self, index: &mut Index) -> Result<UpdateOutcome, ClientError> {
        let (Some(state), IndexSource::Mft) = (index.journal(), index.source()) else {
            return Err(ClientError::NotUpdatable);
        };
        let volume = index
            .root_path()
            .bytes()
            .next()
            .filter(u8::is_ascii_alphabetic)
            .ok_or(ClientError::NotUpdatable)?;
        self.send(&Request::ReadUsn {
            volume: volume.to_ascii_uppercase(),
            journal_id: state.journal_id,
            start_usn: state.next_usn,
        })?;
        let mut events = Vec::new();
        loop {
            match self.receive() {
                Ok(Response::UsnBatch(batch)) => events.extend(batch),
                Ok(Response::UsnEnd(new_state)) => {
                    let stats = usn::apply_events(index, &events);
                    index.set_journal(Some(new_state));
                    return Ok(UpdateOutcome::Applied(stats));
                }
                Ok(_) => return Err(ClientError::UnexpectedResponse),
                Err(ClientError::Service(ErrorCode::RebuildRequired)) => return Ok(UpdateOutcome::RebuildRequired),
                Err(e) => return Err(e),
            }
        }
    }
}

/// Connects to the service and builds the index of `drive`. [`ClientError::ServiceUnavailable`] means the
/// service is not there: use [`crate::scan::scan`] instead.
pub fn build_via_service(drive: char, cancel: &AtomicBool) -> Result<Index, ClientError> {
    ServiceClient::connect()?.build_index(drive, cancel)
}

/// Connects to the service and brings an MFT-built index up to date.
pub fn update_via_service(index: &mut Index) -> Result<UpdateOutcome, ClientError> {
    ServiceClient::connect()?.update_index(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{EntryBatch, WireEntry, encode_response};
    use crate::usn::{JournalState, UsnEvent, UsnEventKind};

    /// A transport that replays canned response bytes and records what the client wrote.
    struct Fake {
        input: std::io::Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl Fake {
        fn new(responses: &[Response]) -> Self {
            Self {
                input: std::io::Cursor::new(responses.iter().flat_map(encode_response).collect()),
                written: Vec::new(),
            }
        }
    }

    impl Read for Fake {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Fake {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn batch(entries: &[(u64, u64, &str, u32)]) -> Response {
        let mut b = EntryBatch::new();
        for &(frn, parent, name, attrs) in entries {
            b.push(&WireEntry {
                frn,
                parent,
                size: frn,
                mtime: 1,
                attrs,
                name: name.as_bytes(),
            });
        }
        Response::IndexBatch(b)
    }

    #[test]
    fn builds_and_updates_an_index_over_a_fake_transport() {
        let journal = JournalState {
            journal_id: 9,
            next_usn: 500,
        };
        let fake = Fake::new(&[
            batch(&[(100, 77, "Users", 0x10), (101, 100, "me", 0x10)]),
            batch(&[(102, 101, "notes.txt", 0x20)]),
            Response::IndexEnd {
                root_frn: 77,
                journal,
                entries: 3,
            },
        ]);
        let mut client = ServiceClient::new(fake);
        let never = AtomicBool::new(false);
        let mut index = client.build_index('d', &never).unwrap();
        assert_eq!(
            client.into_inner().written,
            proto::encode_request(&Request::StreamIndex { volume: b'D' })
        );
        assert_eq!(index.len(), 3);
        assert_eq!(index.journal(), Some(journal));
        assert_eq!(
            index.path_string(index.slot_of(102).unwrap()).unwrap(),
            "D:\\Users\\me\\notes.txt"
        );

        let ev = |kind, frn, parent, name: &str| UsnEvent {
            kind,
            frn,
            parent,
            usn: 501,
            timestamp: 5,
            reason: 0,
            attrs: 0x20,
            name: name.into(),
        };
        let new_state = JournalState {
            journal_id: 9,
            next_usn: 900,
        };
        let fake = Fake::new(&[
            Response::UsnBatch(vec![
                ev(UsnEventKind::Create, 103, 101, "new.txt"),
                ev(UsnEventKind::Delete, 102, 0, ""),
            ]),
            Response::UsnBatch(vec![ev(UsnEventKind::Rename, 101, 77, "moved")]),
            Response::UsnEnd(new_state),
        ]);
        let mut client = ServiceClient::new(fake);
        let outcome = client.update_index(&mut index).unwrap();
        assert_eq!(
            outcome,
            UpdateOutcome::Applied(ApplyStats {
                created: 1,
                deleted: 1,
                renamed: 1,
                changed: 0
            })
        );
        assert_eq!(
            client.into_inner().written,
            proto::encode_request(&Request::ReadUsn {
                volume: b'D',
                journal_id: 9,
                start_usn: 500
            })
        );
        assert_eq!(index.journal(), Some(new_state));
        assert_eq!(
            index.path_string(index.slot_of(103).unwrap()).unwrap(),
            "D:\\moved\\new.txt"
        );
        assert!(index.slot_of(102).is_none());
    }

    #[test]
    fn errors_and_broken_streams_are_reported() {
        let never = AtomicBool::new(false);
        let mut c = ServiceClient::new(Fake::new(&[Response::Error(ErrorCode::VolumeNotEligible)]));
        assert_eq!(
            c.build_index('E', &never).unwrap_err(),
            ClientError::Service(ErrorCode::VolumeNotEligible)
        );
        // Stream ends before IndexEnd.
        let mut c = ServiceClient::new(Fake::new(&[batch(&[(100, 5, "a", 0)])]));
        assert_eq!(
            c.build_index('E', &never).unwrap_err(),
            ClientError::Protocol(ProtoError::Io(std::io::ErrorKind::UnexpectedEof))
        );
        // Wrong kind of answer.
        let mut c = ServiceClient::new(Fake::new(&[Response::Hello { service_version: 1 }]));
        assert_eq!(c.build_index('E', &never).unwrap_err(), ClientError::UnexpectedResponse);
        let mut c = ServiceClient::new(Fake::new(&[Response::Hello { service_version: 42 }]));
        assert_eq!(c.hello(), Ok(42));
        let mut c = ServiceClient::new(Fake::new(&[Response::VolumeInfo(JournalInfo {
            journal_id: 1,
            first_usn: 2,
            next_usn: 3,
        })]));
        assert_eq!(
            c.query_volume('c'),
            Ok(JournalInfo {
                journal_id: 1,
                first_usn: 2,
                next_usn: 3
            })
        );
        assert_eq!(
            c.query_volume('?').unwrap_err(),
            ClientError::Protocol(ProtoError::BadVolume)
        );
        // Garbage from the "service".
        let mut c = ServiceClient::new(Fake {
            input: std::io::Cursor::new(vec![0xFF; 64]),
            written: Vec::new(),
        });
        assert_eq!(c.hello().unwrap_err(), ClientError::Protocol(ProtoError::TooLarge));
        // Cancelled before the first frame.
        let cancelled = AtomicBool::new(true);
        let mut c = ServiceClient::new(Fake::new(&[]));
        assert_eq!(c.build_index('E', &cancelled).unwrap_err(), ClientError::Cancelled);
    }

    #[test]
    fn update_handles_rebuild_and_leaves_index_untouched_on_failure() {
        let mut index = Index::new("C:\\", 5, IndexSource::Mft);
        index.insert(NewEntry {
            frn: 10,
            parent: 5,
            name: b"keep.txt",
            size: 1,
            mtime: 1,
            attrs: 0,
        });
        // No journal position yet.
        let mut c = ServiceClient::new(Fake::new(&[]));
        assert_eq!(c.update_index(&mut index).unwrap_err(), ClientError::NotUpdatable);
        let state = JournalState {
            journal_id: 1,
            next_usn: 10,
        };
        index.set_journal(Some(state));
        let mut c = ServiceClient::new(Fake::new(&[Response::Error(ErrorCode::RebuildRequired)]));
        assert_eq!(c.update_index(&mut index), Ok(UpdateOutcome::RebuildRequired));
        // A batch arrives, then the stream dies: nothing is applied.
        let ev = UsnEvent {
            kind: UsnEventKind::Delete,
            frn: 10,
            parent: 0,
            usn: 11,
            timestamp: 0,
            reason: 0,
            attrs: 0,
            name: Vec::new(),
        };
        let mut c = ServiceClient::new(Fake::new(&[Response::UsnBatch(vec![ev])]));
        assert!(c.update_index(&mut index).is_err());
        assert_eq!(index.len(), 1);
        assert_eq!(index.journal(), Some(state));
        // A scanned index cannot be updated from the journal.
        let mut scanned = Index::new("E:\\", 1 << 63, IndexSource::Scan);
        scanned.set_journal(Some(state));
        let mut c = ServiceClient::new(Fake::new(&[]));
        assert_eq!(c.update_index(&mut scanned).unwrap_err(), ClientError::NotUpdatable);
    }

    #[test]
    fn connecting_to_a_missing_pipe_reports_service_unavailable() {
        let name = format!(r"\\.\pipe\bolt-index-test-missing-{}", std::process::id());
        assert_eq!(
            ServiceClient::connect_to(&name).err(),
            Some(ClientError::ServiceUnavailable)
        );
    }
}
