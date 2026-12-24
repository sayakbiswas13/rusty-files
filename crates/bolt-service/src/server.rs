//! The named-pipe server: accepts local clients, parses their requests with `bolt_index::proto`, and answers with
//! index entries and journal changes filtered to what each caller may see.
//!
//! Security model
//! --------------
//! * The pipe is local only (`PIPE_REJECT_REMOTE_CLIENTS`, and the DACL denies the NETWORK SID) and its DACL
//!   ([`PIPE_SDDL`]) lets interactive users read and write data but **not** create pipe instances, so another
//!   process cannot pose as the service once it is running. The first instance is created with
//!   `FILE_FLAG_FIRST_PIPE_INSTANCE`, so the service refuses to start if someone else already owns the name.
//! * Requests are at most `proto::MAX_REQUEST_FRAME` bytes; the length prefix is checked before the body is read.
//!   Any malformed request gets an error frame and the connection is closed.
//! * The protocol has no request that writes, deletes or executes; this process opens volumes read-only.
//! * A volume is served only if it is a local fixed NTFS volume ([`is_local_fixed_ntfs`]).
//! * Before anything about a volume's contents is sent, the thread impersonates the pipe client and every entry
//!   is checked with [`ChainFilter`]: all directories from the entry's parent up to the root must open for
//!   list+traverse access **as the caller** ([`can_list_directory`]). Impersonation always ends through the
//!   [`Impersonation`] guard; if `RevertToSelf` ever fails the process aborts rather than continue as the client.
//!
//! Limits of the access filter (known, deliberate or accepted)
//! -----------------------------------------------------------
//! * It answers "may the caller list this directory chain **now**". Results are cached per directory per
//!   connection (and dropped whenever the journal has moved), so an ACL change is honoured on the next request
//!   after any file-system activity, not instantly. An index the client already holds (or has saved) is not
//!   revoked when ACLs change later.
//! * It is stricter than Windows for users holding "bypass traverse checking" (the default): a listable folder
//!   below a non-listable one is hidden.
//! * Only the name's parent chain is checked, as for a directory listing: the name, size, time and attributes of
//!   a file are shown if its folder is listable even when the file's own ACL denies the caller, exactly as
//!   Explorer shows them. For a file with several hard links only the indexed link's parent chain is checked.
//! * Directories are opened with `FILE_FLAG_BACKUP_SEMANTICS` (required to open a directory). A caller whose own
//!   token has `SeBackupPrivilege` enabled (an elevated administrator) therefore passes every check, which
//!   matches what that caller can already do.
//! * A client that connects with an impersonation level below "impersonation" fails every check and sees
//!   nothing.
//! * Delete events are forwarded for every FRN (with no name or parent), and a change the caller may not see is
//!   forwarded as such a nameless delete. This reveals that *some* file with that reference number changed.
//! * When a directory moves out of the caller's view, the client is told to drop the directory but not each of
//!   its descendants; their paths stop resolving on the client, but their names stay searchable there until the
//!   next rebuild.
//!
//! Other limits
//! ------------
//! * There is no read timeout: an idle client holds one of [`MAX_CONNECTIONS`] connection slots.
//! * The service keeps one index per served volume in memory and never unloads it.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use bolt_index::Index;
use bolt_index::access::ChainFilter;
use bolt_index::proto::{self, EntryBatch, ErrorCode, ProtoError, Request, Response, WireEntry};
use bolt_index::usn::{self, JournalState, UsnEvent, UsnEventKind};
use bolt_index::volume::{CatchUp, Volume, VolumeError};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, RevertToSelf, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0,
    FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FileIdType,
    GetDriveTypeW, GetVolumeInformationW, OpenFileById, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, ImpersonateNamedPipeClient, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::core::PCWSTR;

/// Reported in the `Hello` reply.
pub const SERVICE_VERSION: u32 = 1;
/// Simultaneous client connections (also the pipe's instance limit).
pub const MAX_CONNECTIONS: u32 = 16;

/// DACL of the pipe, most specific first:
/// * deny everything to NETWORK logons (`NU`),
/// * full access for SYSTEM (`SY`) and Administrators (`BA`),
/// * for INTERACTIVE users (`IU`) exactly `0x12008B` = `FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_EA |
///   FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE`. That is "read/write" without `FILE_CREATE_PIPE_INSTANCE`
///   (which `GENERIC_WRITE` would include), so users can talk to the pipe but cannot create instances of it.
pub const PIPE_SDDL: &str = "D:(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12008B;;;IU)";

const DRIVE_FIXED: u32 = 3;
const ERROR_BROKEN_PIPE: u32 = 109;
const ERROR_NO_DATA: u32 = 232;
const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
const ERROR_PIPE_CONNECTED: u32 = 535;

fn win32_code(e: &windows::core::Error) -> u32 {
    (e.code().0 as u32) & 0xFFFF
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A security descriptor allocated by the system from an SDDL string.
pub struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    pub fn from_sddl(sddl: &str) -> windows::core::Result<Self> {
        let sddl = wide(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is NUL-terminated and outlives the call; `sd` is a valid out pointer. On success the
        // system allocates the descriptor with LocalAlloc and this struct takes ownership of it.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &raw mut sd,
                None,
            )?
        };
        Ok(Self(sd))
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: the pointer came from ConvertStringSecurityDescriptorToSecurityDescriptorW, which documents
        // LocalFree as its deallocator, and it is freed exactly once.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

/// The server end of one pipe instance.
pub struct Pipe(HANDLE);

// SAFETY: a pipe handle is a kernel object reference that may be used from any thread; each `Pipe` is owned and
// used by exactly one thread at a time.
unsafe impl Send for Pipe {}

impl Pipe {
    /// Creates a pipe instance. `name` must be NUL-terminated UTF-16. `first` adds `FILE_FLAG_FIRST_PIPE_INSTANCE`, which fails if the name exists.
    pub fn create(name: &[u16], sd: &SecurityDescriptor, first: bool) -> windows::core::Result<Self> {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0.0,
            bInheritHandle: false.into(),
        };
        let mut open_mode = PIPE_ACCESS_DUPLEX;
        if first {
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // SAFETY: `name` is NUL-terminated (callers build it with `wide`), `attributes` and the
        // descriptor it points to outlive the call, and the remaining arguments are plain values.
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                MAX_CONNECTIONS,
                64 * 1024,
                4 * 1024,
                0,
                Some(&raw const attributes),
            )
        };
        if handle.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        Ok(Self(handle))
    }

    /// Blocks until a client connects to this instance.
    pub fn accept(&self) -> windows::core::Result<()> {
        // SAFETY: the handle is a valid pipe instance owned by `self`; no OVERLAPPED is used (blocking call).
        match unsafe { ConnectNamedPipe(self.0, None) } {
            Ok(()) => Ok(()),
            // The client connected between CreateNamedPipe and ConnectNamedPipe: that is a success.
            Err(e) if win32_code(&e) == ERROR_PIPE_CONNECTED => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // Closing without DisconnectNamedPipe lets the client still read what was already written (for example a
        // final error frame) and does not block on a client that never reads.
        // SAFETY: the handle is owned by `self` and closed exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut read = 0u32;
        // SAFETY: `buf` is valid for writes of its length and `read` is a valid out pointer for the call.
        match unsafe { ReadFile(self.0, Some(buf), Some(&raw mut read), None) } {
            Ok(()) => Ok(read as usize),
            Err(e) if matches!(win32_code(&e), ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED) => Ok(0),
            Err(e) => Err(io::Error::from_raw_os_error(win32_code(&e) as i32)),
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut written = 0u32;
        // SAFETY: `buf` is valid for reads of its length and `written` is a valid out pointer for the call.
        match unsafe { WriteFile(self.0, Some(buf), Some(&raw mut written), None) } {
            Ok(()) => Ok(written as usize),
            Err(e)
                if matches!(
                    win32_code(&e),
                    ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED
                ) =>
            {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            Err(e) => Err(io::Error::from_raw_os_error(win32_code(&e) as i32)),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// While this guard lives, the current thread runs with the pipe client's identity.
pub struct Impersonation(());

impl Impersonation {
    /// Starts impersonating the client of `pipe`. At least one request must have been read from the pipe.
    pub fn begin(pipe: &Pipe) -> windows::core::Result<Self> {
        // SAFETY: the handle is a connected server-side pipe instance owned by `pipe`.
        unsafe { ImpersonateNamedPipeClient(pipe.raw())? };
        Ok(Self(()))
    }
}

impl Drop for Impersonation {
    fn drop(&mut self) {
        // SAFETY: no arguments; restores the thread's own token.
        if unsafe { RevertToSelf() }.is_err() {
            // Carrying on would run service code under the client's identity (or serve the next client with this
            // one's): stop the whole process instead.
            std::process::abort();
        }
    }
}

/// True if `letter:` is a local fixed disk formatted as NTFS. Removable, network, optical, RAM and unmounted
/// drives, and other file systems, are refused.
pub fn is_local_fixed_ntfs(letter: u8) -> bool {
    if !letter.is_ascii_alphabetic() {
        return false;
    }
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: `root` is a NUL-terminated UTF-16 string that lives across the call.
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
        return false;
    }
    let mut fs_name = [0u16; 32];
    // SAFETY: `root` is NUL-terminated; the only out buffer is `fs_name`, passed as a slice with its length.
    if unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, Some(&mut fs_name)) }.is_err() {
        return false;
    }
    let len = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
    String::from_utf16_lossy(&fs_name[..len]) == "NTFS"
}

/// True if the directory with file ID `frn` can be opened for listing and traversal **by the current thread's
/// identity** (the impersonated client). `volume_hint` is any open handle on the same volume.
pub fn can_list_directory(volume_hint: HANDLE, frn: u64) -> bool {
    let id = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: frn as i64 },
    };
    // SAFETY: `id` is a fully initialised descriptor that lives across the call; `volume_hint` is an open handle
    // owned by the caller. The returned handle is closed below.
    let opened = unsafe {
        OpenFileById(
            volume_hint,
            &raw const id,
            FILE_LIST_DIRECTORY.0 | FILE_TRAVERSE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAG_BACKUP_SEMANTICS,
        )
    };
    match opened {
        Ok(handle) => {
            // SAFETY: `handle` was just returned by OpenFileById and is closed exactly once.
            unsafe {
                let _ = CloseHandle(handle);
            }
            true
        }
        Err(_) => false,
    }
}

fn send<W: Write>(out: &mut W, resp: &Response) -> io::Result<()> {
    out.write_all(&proto::encode_response(resp))
}

/// Sends every entry of `index` whose parent chain passes `probe`, in `IndexBatch` frames. Returns the number of
/// entries sent. The caller sends the closing `IndexEnd`.
pub fn stream_visible_entries<W: Write>(
    out: &mut W,
    index: &Index,
    filter: &mut ChainFilter,
    probe: &mut dyn FnMut(u64) -> bool,
    stop: &AtomicBool,
) -> io::Result<u64> {
    let mut batch = EntryBatch::new();
    let mut sent = 0u64;
    for slot in index.slots() {
        if !filter.dir_visible(index, index.parent(slot), probe) {
            continue;
        }
        let entry = WireEntry {
            frn: index.frn(slot),
            parent: index.parent(slot),
            size: index.size(slot),
            mtime: index.mtime(slot),
            attrs: index.attrs(slot),
            name: index.name_bytes(slot),
        };
        if batch.push(&entry) {
            sent += 1;
        }
        if batch.is_full() {
            if stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            send(out, &Response::IndexBatch(std::mem::take(&mut batch)))?;
        }
    }
    if !batch.is_empty() {
        send(out, &Response::IndexBatch(batch))?;
    }
    Ok(sent)
}

/// A delete event carries nothing but the FRN.
fn nameless_delete(ev: &UsnEvent) -> UsnEvent {
    UsnEvent {
        kind: UsnEventKind::Delete,
        frn: ev.frn,
        parent: 0,
        usn: ev.usn,
        timestamp: ev.timestamp,
        reason: usn::USN_REASON_FILE_DELETE,
        attrs: 0,
        name: Vec::new(),
    }
}

/// Sends `events` in `UsnBatch` frames. An event whose (new) parent chain does not pass `probe` is replaced by
/// a nameless delete, so a file that moved out of the caller's view disappears from the caller's index.
pub fn stream_visible_events<W: Write>(
    out: &mut W,
    index: &Index,
    events: &[UsnEvent],
    filter: &mut ChainFilter,
    probe: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    let mut batch: Vec<UsnEvent> = Vec::new();
    let mut bytes = 0usize;
    for ev in events {
        let visible = ev.kind != UsnEventKind::Delete
            && ev.name.len() <= proto::MAX_NAME_LEN
            && filter.dir_visible(index, ev.parent, probe);
        let out_ev = if visible { ev.clone() } else { nameless_delete(ev) };
        bytes += proto::event_wire_len(&out_ev);
        batch.push(out_ev);
        if bytes >= proto::BATCH_TARGET {
            send(out, &Response::UsnBatch(std::mem::take(&mut batch)))?;
            bytes = 0;
        }
    }
    if !batch.is_empty() {
        send(out, &Response::UsnBatch(batch))?;
    }
    Ok(())
}

struct VolumeState {
    volume: Volume,
    /// Shared with connections that are streaming it; updated copy-on-write.
    index: Option<Arc<Index>>,
}

/// State shared by all connections.
pub struct Shared {
    pub stop: AtomicBool,
    volumes: Mutex<HashMap<u8, Arc<Mutex<VolumeState>>>>,
    active: Mutex<u32>,
    slot_freed: Condvar,
}

impl Shared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            stop: AtomicBool::new(false),
            volumes: Mutex::new(HashMap::new()),
            active: Mutex::new(0),
            slot_freed: Condvar::new(),
        })
    }

    /// Asks [`run`] to return: sets the flag, then unblocks the accept loop by connecting to the pipe once.
    pub fn request_stop(&self, pipe_name: &str) {
        self.stop.store(true, Ordering::SeqCst);
        self.slot_freed.notify_all();
        drop(bolt_index::client::ServiceClient::connect_to(pipe_name));
    }

    fn volume(&self, letter: u8) -> Result<Arc<Mutex<VolumeState>>, ErrorCode> {
        // Checked on every request: a letter can be reassigned while the service runs.
        if !is_local_fixed_ntfs(letter) {
            lock(&self.volumes).remove(&letter);
            return Err(ErrorCode::VolumeNotEligible);
        }
        let mut volumes = lock(&self.volumes);
        if let Some(state) = volumes.get(&letter) {
            return Ok(state.clone());
        }
        let volume = Volume::open(letter as char).map_err(|_| ErrorCode::NotAvailable)?;
        let state = Arc::new(Mutex::new(VolumeState { volume, index: None }));
        volumes.insert(letter, state.clone());
        Ok(state)
    }

    fn forget_volume(&self, letter: u8) {
        lock(&self.volumes).remove(&letter);
    }
}

fn volume_error_code(e: VolumeError) -> ErrorCode {
    match e {
        VolumeError::NotNtfs => ErrorCode::VolumeNotEligible,
        VolumeError::JournalReset => ErrorCode::RebuildRequired,
        VolumeError::NotAvailable | VolumeError::NotFound | VolumeError::NoJournal | VolumeError::Cancelled => {
            ErrorCode::NotAvailable
        }
        VolumeError::Corrupt(_) | VolumeError::Os(_) => ErrorCode::Internal,
    }
}

/// Brings the volume's index up to date (building it on first use or when the journal demands a rebuild) and
/// returns a snapshot. Runs as the service itself, never while impersonating.
fn refresh(state: &mut VolumeState, stop: &AtomicBool) -> Result<Arc<Index>, VolumeError> {
    if let Some(current) = state.index.as_mut() {
        let info = state.volume.query_journal()?;
        if current.journal()
            == Some(JournalState {
                journal_id: info.journal_id,
                next_usn: info.next_usn,
            })
        {
            return Ok(current.clone());
        }
        // Copy-on-write: a connection still streaming the old snapshot keeps it unchanged.
        if let CatchUp::Applied(_) = state.volume.catch_up(Arc::make_mut(current))? {
            return Ok(current.clone());
        }
    }
    state.index = None;
    let index = state.volume.build_index(stop)?;
    if index.journal().is_none() {
        // Without a journal the index could never be updated or handed out consistently.
        return Err(VolumeError::NoJournal);
    }
    let index = Arc::new(index);
    state.index = Some(index.clone());
    Ok(index)
}

/// Per-connection state: one visibility cache per volume, valid for one journal position.
#[derive(Default)]
struct Connection {
    filters: HashMap<u8, (JournalState, ChainFilter)>,
}

impl Connection {
    fn filter(&mut self, letter: u8, at: JournalState) -> &mut ChainFilter {
        let entry = self.filters.entry(letter).or_insert_with(|| (at, ChainFilter::new()));
        if entry.0 != at {
            // The tree may have changed since the cache was filled.
            *entry = (at, ChainFilter::new());
        }
        &mut entry.1
    }
}

fn handle_stream_index(
    pipe: &mut Pipe,
    shared: &Shared,
    conn: &mut Connection,
    letter: u8,
) -> io::Result<Result<(), ErrorCode>> {
    let state = match shared.volume(letter) {
        Ok(s) => s,
        Err(code) => return Ok(Err(code)),
    };
    let (index, hint) = {
        let mut guard = lock(&state);
        match refresh(&mut guard, &shared.stop) {
            Ok(index) => (index, HANDLE(guard.volume.raw_handle())),
            Err(e) => {
                shared.forget_volume(letter);
                return Ok(Err(volume_error_code(e)));
            }
        }
    };
    // `hint` stays valid: `state` (and the Volume inside it) is kept alive by this function's Arc.
    let Some(journal) = index.journal() else {
        return Ok(Err(ErrorCode::Internal));
    };
    let filter = conn.filter(letter, journal);
    let sent = {
        let Ok(_as_client) = Impersonation::begin(pipe) else {
            return Ok(Err(ErrorCode::AccessCheckFailed));
        };
        stream_visible_entries(
            pipe,
            &index,
            filter,
            &mut |frn| can_list_directory(hint, frn),
            &shared.stop,
        )?
    };
    send(
        pipe,
        &Response::IndexEnd {
            root_frn: index.root_frn(),
            journal,
            entries: sent,
        },
    )?;
    Ok(Ok(()))
}

fn handle_read_usn(
    pipe: &mut Pipe,
    shared: &Shared,
    conn: &mut Connection,
    letter: u8,
    journal_id: u64,
    start_usn: i64,
) -> io::Result<Result<(), ErrorCode>> {
    let state = match shared.volume(letter) {
        Ok(s) => s,
        Err(code) => return Ok(Err(code)),
    };
    let gathered = {
        let mut guard = lock(&state);
        (|| -> Result<_, VolumeError> {
            let index = refresh(&mut guard, &shared.stop)?;
            let journal = index.journal().ok_or(VolumeError::NoJournal)?;
            let info = guard.volume.query_journal()?;
            let asked = JournalState {
                journal_id,
                next_usn: start_usn,
            };
            if journal.journal_id != journal_id || start_usn > journal.next_usn || usn::must_rebuild(&asked, &info) {
                return Err(VolumeError::JournalReset);
            }
            // Only up to the position the index snapshot reflects, so visibility is judged on a matching tree.
            let (events, next_usn) = guard.volume.read_events(journal_id, start_usn, journal.next_usn)?;
            Ok((index, journal, events, next_usn, HANDLE(guard.volume.raw_handle())))
        })()
    };
    let (index, journal, events, next_usn, hint) = match gathered {
        Ok(g) => g,
        Err(VolumeError::JournalReset) => return Ok(Err(ErrorCode::RebuildRequired)),
        Err(e) => {
            shared.forget_volume(letter);
            return Ok(Err(volume_error_code(e)));
        }
    };
    let filter = conn.filter(letter, journal);
    {
        let Ok(_as_client) = Impersonation::begin(pipe) else {
            return Ok(Err(ErrorCode::AccessCheckFailed));
        };
        stream_visible_events(pipe, &index, &events, filter, &mut |frn| can_list_directory(hint, frn))?;
    }
    send(pipe, &Response::UsnEnd(JournalState { journal_id, next_usn }))?;
    Ok(Ok(()))
}

/// Serves one client until it disconnects, misbehaves, or the service stops.
fn serve(mut pipe: Pipe, shared: &Shared) {
    let mut conn = Connection::default();
    while !shared.stop.load(Ordering::Relaxed) {
        let frame = match proto::read_frame(&mut pipe, proto::MAX_REQUEST_FRAME) {
            Ok(frame) => frame,
            Err(ProtoError::Io(_)) => return, // the client went away
            Err(_) => {
                let _ = send(&mut pipe, &Response::Error(ErrorCode::BadRequest));
                return;
            }
        };
        let request = match proto::parse_request(&frame) {
            Ok(request) => request,
            Err(e) => {
                let code = if matches!(e, ProtoError::BadVersion(_)) {
                    ErrorCode::UnsupportedVersion
                } else {
                    ErrorCode::BadRequest
                };
                let _ = send(&mut pipe, &Response::Error(code));
                return;
            }
        };
        let outcome = match request {
            Request::Hello => send(
                &mut pipe,
                &Response::Hello {
                    service_version: SERVICE_VERSION,
                },
            )
            .map(Ok),
            Request::QueryVolume { volume } => {
                let info = shared
                    .volume(volume)
                    .and_then(|state| lock(&state).volume.query_journal().map_err(volume_error_code));
                match info {
                    Ok(info) => send(&mut pipe, &Response::VolumeInfo(info)).map(Ok),
                    Err(code) => Ok(Err(code)),
                }
            }
            Request::StreamIndex { volume } => handle_stream_index(&mut pipe, shared, &mut conn, volume),
            Request::ReadUsn {
                volume,
                journal_id,
                start_usn,
            } => handle_read_usn(&mut pipe, shared, &mut conn, volume, journal_id, start_usn),
        };
        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(code)) => {
                if send(&mut pipe, &Response::Error(code)).is_err() {
                    return;
                }
            }
            Err(_) => return, // could not write to the client
        }
    }
}

/// Runs the accept loop on `pipe_name` with the DACL `sddl` until [`Shared::request_stop`] is called.
/// Fails if the first pipe instance cannot be created (for example because the name is already taken).
pub fn run(pipe_name: &str, sddl: &str, shared: &Arc<Shared>) -> windows::core::Result<()> {
    let descriptor = SecurityDescriptor::from_sddl(sddl)?;
    let name = wide(pipe_name);
    let mut first = true;
    loop {
        {
            let mut active = lock(&shared.active);
            while *active >= MAX_CONNECTIONS && !shared.stop.load(Ordering::SeqCst) {
                active = shared.slot_freed.wait(active).unwrap_or_else(|e| e.into_inner());
            }
        }
        if shared.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        let pipe = match Pipe::create(&name, &descriptor, first) {
            Ok(pipe) => pipe,
            Err(e) if first => return Err(e),
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_millis(200));
                continue;
            }
        };
        first = false;
        if pipe.accept().is_err() {
            continue;
        }
        if shared.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        *lock(&shared.active) += 1;
        let for_thread = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("bolt-service-conn".into())
            .spawn(move || {
                serve(pipe, &for_thread);
                *lock(&for_thread.active) -= 1;
                for_thread.slot_freed.notify_all();
            });
        if spawned.is_err() {
            *lock(&shared.active) -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bolt_index::client::{ClientError, ServiceClient};
    use bolt_index::index::{ATTR_DIRECTORY, IndexSource, NewEntry};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};

    /// The production DACL plus full access for the object's owner, so that an unelevated test process (which
    /// owns the pipes it creates) may create further instances of its own test pipe.
    fn test_sddl() -> String {
        format!("{PIPE_SDDL}(A;;GA;;;OW)")
    }

    fn unique_pipe(tag: &str) -> String {
        format!(r"\\.\pipe\bolt-index-test-{tag}-{}", std::process::id())
    }

    #[test]
    fn production_sddl_is_valid() {
        SecurityDescriptor::from_sddl(PIPE_SDDL).expect("PIPE_SDDL must convert");
        assert!(SecurityDescriptor::from_sddl("D:(not sddl").is_err());
        // The interactive-user mask is read/write data without FILE_CREATE_PIPE_INSTANCE (0x4).
        assert!(PIPE_SDDL.contains("(A;;0x12008B;;;IU)"));
        assert_eq!(0x12008B & 0x4, 0);
        assert!(PIPE_SDDL.starts_with("D:(D;;GA;;;NU)"));
    }

    #[test]
    fn eligibility_only_accepts_fixed_drives() {
        for letter in b'A'..=b'Z' {
            let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
            // SAFETY: `root` is a NUL-terminated UTF-16 string.
            let drive_type = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
            if is_local_fixed_ntfs(letter) {
                assert_eq!(drive_type, DRIVE_FIXED);
            }
            if drive_type != DRIVE_FIXED {
                assert!(!is_local_fixed_ntfs(letter));
            }
        }
        for not_a_letter in [0u8, b'1', b'\\', b'.', 0xFF] {
            assert!(!is_local_fixed_ntfs(not_a_letter));
        }
    }

    /// Opens a directory (no contents are read) and returns the handle and its NTFS file ID.
    fn open_dir(path: &Path) -> (std::fs::File, u64) {
        let dir = std::fs::OpenOptions::new()
            .access_mode(0x80)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
            .unwrap();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open for the duration of the call and `info` is a valid out pointer.
        unsafe { GetFileInformationByHandle(HANDLE(dir.as_raw_handle()), &raw mut info) }.unwrap();
        (
            dir,
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        )
    }

    /// Builds an index of a small temp tree using real file IDs, plus one entry under a directory ID that cannot
    /// be opened. Returns the index and a handle to use as the volume hint.
    fn real_id_index(tmp: &Path) -> (Index, std::fs::File) {
        let sub = tmp.join("visible");
        assert!(sub.starts_with(tmp));
        std::fs::create_dir(&sub).unwrap();
        let (hint, root_id) = open_dir(tmp);
        let (_sub_handle, sub_id) = open_dir(&sub);
        let mut index = Index::new(&tmp.to_string_lossy(), root_id, IndexSource::Mft);
        index.set_journal(Some(JournalState {
            journal_id: 1,
            next_usn: 100,
        }));
        let bogus_dir = 0x7FFF_0000_0BAD_0001u64;
        index.insert(NewEntry {
            frn: sub_id,
            parent: root_id,
            name: b"visible",
            size: 0,
            mtime: 0,
            attrs: ATTR_DIRECTORY,
        });
        index.insert(NewEntry {
            frn: 9001,
            parent: sub_id,
            name: b"shown.txt",
            size: 5,
            mtime: 7,
            attrs: 0x20,
        });
        index.insert(NewEntry {
            frn: bogus_dir,
            parent: root_id,
            name: b"unopenable",
            size: 0,
            mtime: 0,
            attrs: ATTR_DIRECTORY,
        });
        index.insert(NewEntry {
            frn: 9002,
            parent: bogus_dir,
            name: b"hidden.txt",
            size: 5,
            mtime: 7,
            attrs: 0x20,
        });
        index.insert(NewEntry {
            frn: 9003,
            parent: 424_242,
            name: b"orphan.txt",
            size: 5,
            mtime: 7,
            attrs: 0x20,
        });
        (index, hint)
    }

    #[test]
    fn directory_probe_opens_real_ids_and_rejects_bogus_ones() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (index, hint) = real_id_index(tmp.path());
        let hint = HANDLE(hint.as_raw_handle());
        assert!(can_list_directory(hint, index.root_frn()));
        assert!(can_list_directory(hint, index.parent(index.slot_of(9001).unwrap())));
        assert!(!can_list_directory(hint, 0x7FFF_0000_0BAD_0001));
    }

    #[test]
    fn impersonated_stream_over_a_real_pipe_filters_by_parent_chain() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (index, hint_file) = real_id_index(tmp.path());
        let name = unique_pipe("stream");
        let descriptor = SecurityDescriptor::from_sddl(&test_sddl()).unwrap();
        let mut pipe = Pipe::create(&wide(&name), &descriptor, true).unwrap();
        // The name is taken now: a second "first instance" must fail (this is what stops pipe squatting).
        assert!(Pipe::create(&wide(&name), &descriptor, true).is_err());

        let client_name = name.clone();
        let client = std::thread::spawn(move || {
            let mut client = ServiceClient::connect_to(&client_name).unwrap();
            let never = AtomicBool::new(false);
            client.build_index('T', &never)
        });

        pipe.accept().unwrap();
        let frame = proto::read_frame(&mut pipe, proto::MAX_REQUEST_FRAME).unwrap();
        assert_eq!(proto::parse_request(&frame), Ok(Request::StreamIndex { volume: b'T' }));
        let hint = HANDLE(hint_file.as_raw_handle());
        let mut filter = ChainFilter::new();
        let stop = AtomicBool::new(false);
        let sent = {
            // Same user on both ends, so impersonation needs no privilege and the caller can list its own folder.
            let _as_client = Impersonation::begin(&pipe).unwrap();
            stream_visible_entries(
                &mut pipe,
                &index,
                &mut filter,
                &mut |frn| can_list_directory(hint, frn),
                &stop,
            )
            .unwrap()
        };
        let journal = index.journal().unwrap();
        send(
            &mut pipe,
            &Response::IndexEnd {
                root_frn: index.root_frn(),
                journal,
                entries: sent,
            },
        )
        .unwrap();

        let received = client.join().unwrap().unwrap();
        assert_eq!(sent, 3);
        let mut names: Vec<String> = received.slots().map(|s| received.name(s)).collect();
        names.sort();
        // "unopenable" itself sits in the listable root, so its name is visible; what is inside it is not.
        assert_eq!(names, ["shown.txt", "unopenable", "visible"]);
        assert_eq!(received.root_frn(), index.root_frn());
        assert_eq!(received.journal(), Some(journal));
        // Root, "visible" and the bogus directory were probed once each; the orphan's parent never was.
        assert_eq!(filter.probes(), 3);
    }

    #[test]
    fn events_outside_the_callers_view_become_nameless_deletes() {
        let mut index = Index::new("C:\\", 5, IndexSource::Mft);
        index.insert(NewEntry {
            frn: 10,
            parent: 5,
            name: b"open",
            size: 0,
            mtime: 0,
            attrs: ATTR_DIRECTORY,
        });
        index.insert(NewEntry {
            frn: 20,
            parent: 5,
            name: b"locked",
            size: 0,
            mtime: 0,
            attrs: ATTR_DIRECTORY,
        });
        let ev = |kind, frn, parent, name: &str| UsnEvent {
            kind,
            frn,
            parent,
            usn: 1,
            timestamp: 2,
            reason: 0x100,
            attrs: 0x20,
            name: name.into(),
        };
        let events = vec![
            ev(UsnEventKind::Create, 100, 10, "fine.txt"),
            ev(UsnEventKind::Create, 101, 20, "secret-name.txt"),
            ev(UsnEventKind::Rename, 100, 20, "moved-into-locked.txt"),
            ev(UsnEventKind::Delete, 102, 20, "deleted-secret.txt"),
            ev(UsnEventKind::Change, 103, 777, "parent-unknown.txt"),
        ];
        let mut out = Vec::new();
        let mut filter = ChainFilter::new();
        stream_visible_events(&mut out, &index, &events, &mut filter, &mut |frn| frn != 20).unwrap();
        let Ok(Response::UsnBatch(sent)) = proto::parse_response(&out) else {
            panic!("expected one UsnBatch")
        };
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[0], events[0]);
        for (i, frn) in [(1, 101), (2, 100), (3, 102), (4, 103)] {
            assert_eq!(sent[i].kind, UsnEventKind::Delete);
            assert_eq!((sent[i].frn, sent[i].parent, sent[i].attrs), (frn, 0, 0));
            assert!(sent[i].name.is_empty());
        }
        let leaked = out.windows(6).any(|w| w == b"secret") || out.windows(6).any(|w| w == b"locked");
        assert!(!leaked, "no hidden name may appear on the wire");
    }

    #[test]
    fn server_loop_answers_hello_rejects_garbage_and_stops() {
        let name = unique_pipe("loop");
        let shared = Shared::new();
        let (server_name, server_shared, sddl) = (name.clone(), shared.clone(), test_sddl());
        let server = std::thread::spawn(move || run(&server_name, &sddl, &server_shared));

        // Wait for the first instance to exist.
        let connect = || {
            for _ in 0..200 {
                if let Ok(c) = ServiceClient::connect_to(&name) {
                    return c;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("test pipe never appeared");
        };

        let mut client = connect();
        assert_eq!(client.hello(), Ok(SERVICE_VERSION));
        assert_eq!(client.hello(), Ok(SERVICE_VERSION));
        // A drive letter that is not a fixed NTFS volume is refused without the volume being opened.
        if let Some(letter) = (b'A'..=b'Z').find(|&l| !is_local_fixed_ntfs(l)) {
            assert_eq!(
                client.query_volume(letter as char),
                Err(ClientError::Service(ErrorCode::VolumeNotEligible))
            );
            let never = AtomicBool::new(false);
            assert_eq!(
                client.build_index(letter as char, &never).unwrap_err(),
                ClientError::Service(ErrorCode::VolumeNotEligible)
            );
        }
        // The connection survives service-level errors.
        assert_eq!(client.hello(), Ok(SERVICE_VERSION));

        // Garbage: an error frame, then the connection is closed.
        let mut raw = connect().into_inner();
        raw.write_all(&[5, 0, 0, 0, 9, 9, 9, 9, 9]).unwrap();
        let frame = proto::read_frame(&mut raw, proto::MAX_RESPONSE_FRAME).unwrap();
        assert_eq!(
            proto::parse_response(&frame),
            Ok(Response::Error(ErrorCode::UnsupportedVersion))
        );
        let mut rest = Vec::new();
        assert_eq!(raw.read_to_end(&mut rest).unwrap_or(0), 0);

        // An oversized length prefix is refused before any body is read.
        let mut raw = connect().into_inner();
        raw.write_all(&u32::MAX.to_le_bytes()).unwrap();
        let frame = proto::read_frame(&mut raw, proto::MAX_RESPONSE_FRAME).unwrap();
        assert_eq!(
            proto::parse_response(&frame),
            Ok(Response::Error(ErrorCode::BadRequest))
        );

        // A request type that does not exist (there is no write/delete/execute message).
        let mut raw = connect().into_inner();
        raw.write_all(&[4, 0, 0, 0, 1, 0, 0x40, 0]).unwrap();
        let frame = proto::read_frame(&mut raw, proto::MAX_RESPONSE_FRAME).unwrap();
        assert_eq!(
            proto::parse_response(&frame),
            Ok(Response::Error(ErrorCode::BadRequest))
        );

        drop(client);
        shared.request_stop(&name);
        server.join().unwrap().unwrap();
        // Give the instance a moment to go away, then the name must be gone.
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(
            ServiceClient::connect_to(&name).err(),
            Some(ClientError::ServiceUnavailable)
        );
    }
}
