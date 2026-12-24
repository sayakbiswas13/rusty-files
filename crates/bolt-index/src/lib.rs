//! NTFS index and search for Bolt. No UI dependency.
//!
//! * [`index`]: the in-memory store ([`Index`]): struct-of-arrays, one WTF-8 name pool, paths built on demand.
//! * [`mft`]: parser for raw NTFS FILE records and the builder that turns them into an index.
//! * [`usn`]: USN journal record parsing, journal state, applying changes to an index.
//! * [`volume`]: raw volume access (MFT streaming, journal reads). Works only when elevated, i.e. in the service.
//! * [`scan`]: fallback parallel directory walk for non-NTFS drives or when there is no service.
//! * [`search`]: case-insensitive multi-term substring search with ranking and cancellation.
//! * [`persist`]: single-file save/load with checksum.
//! * [`proto`], [`client`]: the read-only wire protocol and the client the app uses to talk to `bolt-service`.
//! * [`access`]: the parent-chain visibility walk the service uses to filter what a caller may see.
//!
//! Typical use from the app (never elevated), on a background thread:
//!
//! ```no_run
//! use std::sync::atomic::AtomicBool;
//! use bolt_index::{client, persist, scan, search};
//!
//! let cancel = AtomicBool::new(false);
//! let cache = std::path::Path::new(r"C:\Users\me\AppData\Local\Bolt\c.boltidx");
//! let mut index = match persist::load(cache) {
//!     Ok(index) => index,
//!     Err(_) => match client::build_via_service('C', &cancel) {
//!         Ok(index) => index,
//!         Err(_) => scan::scan(std::path::Path::new(r"C:\"), &cancel, 0).unwrap().index,
//!     },
//! };
//! let _ = client::update_via_service(&mut index); // RebuildRequired => build again
//! let hits = search::search(&index, "report 2024", 100, &cancel);
//! for slot in hits.slots {
//!     println!("{:?}", index.path_of(slot));
//! }
//! let _ = persist::save(&index, cache);
//! ```

pub mod access;
pub mod client;
pub mod index;
pub mod mft;
pub mod persist;
pub mod proto;
pub mod scan;
pub mod search;
pub mod usn;
pub mod volume;
pub mod wtf8;

pub use index::{Index, IndexSource, NewEntry, Slot};
pub use search::{SearchResults, search};
pub use usn::{JournalInfo, JournalState};
