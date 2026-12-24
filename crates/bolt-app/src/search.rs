//! The index thread: owns the in-memory file index and answers searches.
//!
//! There is one index thread and one index for the whole app; every window holds a
//! [`SearchHandle`] onto it. A window only sends requests and receives results over
//! channels. Each query carries a generation number and cancels that window's previous one.

use bolt_index::{Index, client, persist, scan, search};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// One search result, with its path already built.
#[derive(Clone)]
pub struct Hit {
    pub path: PathBuf,
    pub name: String,
    pub parent: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum IndexStatus {
    /// Nothing loaded yet.
    Idle,
    /// First build in progress; `files` are searchable so far (from a saved index).
    Building {
        files: u64,
    },
    Ready {
        files: u64,
    },
}

pub enum SearchMsg {
    Status(IndexStatus),
    Results {
        generation: u64,
        hits: Vec<Hit>,
        total: u64,
        took: Duration,
    },
}

enum Req {
    /// A window wants status updates; it is told the current status at once.
    Join(async_channel::Sender<SearchMsg>),
    /// Building has begun.
    Started,
    Query {
        /// Which window asked: a newer question replaces only that window's older one.
        client: u64,
        reply: async_channel::Sender<SearchMsg>,
        text: String,
        generation: u64,
        limit: usize,
        cancel: Arc<AtomicBool>,
        asked: Instant,
    },
    /// A fresh or loaded index for root number `root`; `done` when the first build of all roots has finished.
    Built { root: usize, index: Box<Index>, done: bool },
}

pub struct SearchHandle {
    client: u64,
    cancel: Arc<AtomicBool>,
    out: async_channel::Sender<SearchMsg>,
}

/// The one index thread's inbox, and whether building has been started.
struct Shared {
    tx: mpsc::Sender<Req>,
    started: AtomicBool,
    clients: std::sync::atomic::AtomicU64,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Req>();
        let _ = std::thread::Builder::new()
            .name("index".into())
            .spawn(move || index_thread(rx));
        Shared {
            tx,
            started: AtomicBool::new(false),
            clients: Default::default(),
        }
    })
}

/// What to index: `RUSTY_FILES_INDEX_ROOTS` (semicolon-separated, for tests), else the given drive roots.
fn roots(drives: Vec<PathBuf>) -> Vec<PathBuf> {
    match std::env::var_os("RUSTY_FILES_INDEX_ROOTS") {
        Some(list) => std::env::split_paths(&list).filter(|p| p.is_absolute()).collect(),
        None => drives,
    }
}

fn cache_file(root: &Path) -> Option<PathBuf> {
    let name: String = root
        .to_string_lossy()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    Some(bolt_core::pins::config_dir()?.join(format!("index-{name}.bin")))
}

/// `C:\` gives `C`; anything deeper is not a whole volume.
fn drive_letter(root: &Path) -> Option<char> {
    let text = root.to_str()?;
    let mut chars = text.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    matches!(chars.as_str(), ":\\" | ":").then_some(letter)
}

impl SearchHandle {
    pub fn new(out: async_channel::Sender<SearchMsg>) -> Self {
        let shared = shared();
        let _ = shared.tx.send(Req::Join(out.clone()));
        Self {
            client: shared.clients.fetch_add(1, Ordering::Relaxed),
            cancel: Arc::default(),
            out,
        }
    }

    /// Loads saved indexes, then rebuilds them, on a builder thread. Later calls, from any window, do nothing.
    pub fn start(&mut self, drives: Vec<PathBuf>, refresh_every: Duration) {
        let shared = shared();
        if shared.started.swap(true, Ordering::Relaxed) {
            return;
        }
        let (tx, roots) = (shared.tx.clone(), roots(drives));
        let _ = tx.send(Req::Started);
        let _ = std::thread::Builder::new().name("index-build".into()).spawn(move || {
            let never = AtomicBool::new(false);
            // Saved indexes first: search works within moments of starting.
            for (root_ix, root) in roots.iter().enumerate() {
                if let Some(index) = cache_file(root).and_then(|file| persist::load(&file).ok())
                    && tx
                        .send(Req::Built {
                            root: root_ix,
                            index: Box::new(index),
                            done: false,
                        })
                        .is_err()
                {
                    return;
                }
            }
            let mut first = true;
            loop {
                for (root_ix, root) in roots.iter().enumerate() {
                    // The service reads the MFT; without it, walk the folders (gently when refreshing).
                    let built = drive_letter(root)
                        .and_then(|letter| client::build_via_service(letter, &never).ok())
                        .or_else(|| {
                            scan::scan(root, &never, if first { 0 } else { 2 })
                                .ok()
                                .map(|o| o.index)
                        });
                    let Some(index) = built else { continue };
                    if let Some(file) = cache_file(root) {
                        let _ = file.parent().map(std::fs::create_dir_all);
                        let _ = persist::save(&index, &file);
                    }
                    let done = root_ix + 1 == roots.len();
                    if tx
                        .send(Req::Built {
                            root: root_ix,
                            index: Box::new(index),
                            done,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                first = false;
                std::thread::sleep(refresh_every);
            }
        });
    }

    /// Asks for matches; cancels the previous question.
    pub fn query(&mut self, text: String, generation: u64, limit: usize) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        let _ = shared().tx.send(Req::Query {
            client: self.client,
            reply: self.out.clone(),
            text,
            generation,
            limit,
            cancel: self.cancel.clone(),
            asked: Instant::now(),
        });
    }
}

fn index_thread(rx: mpsc::Receiver<Req>) {
    let mut indexes: Vec<Option<Index>> = Vec::new();
    let mut built_once = false;
    let mut status = IndexStatus::Idle;
    let mut windows: Vec<async_channel::Sender<SearchMsg>> = Vec::new();
    while let Ok(first) = rx.recv() {
        // Everything waiting is taken together: index swaps apply in order, and of the
        // questions only each window's newest matters.
        let mut questions = Vec::new();
        let mut next = Some(first);
        while let Some(req) = next {
            match req {
                Req::Join(window) => {
                    if window.send_blocking(SearchMsg::Status(status.clone())).is_ok() {
                        windows.push(window);
                    }
                }
                Req::Started | Req::Built { .. } => {
                    if let Req::Built { root, index, done } = req {
                        if indexes.len() <= root {
                            indexes.resize_with(root + 1, || None);
                        }
                        indexes[root] = Some(*index);
                        built_once |= done;
                    }
                    let files = indexes.iter().flatten().map(|i| i.len() as u64).sum();
                    status = if built_once {
                        IndexStatus::Ready { files }
                    } else {
                        IndexStatus::Building { files }
                    };
                    // A window that has closed drops out here.
                    windows.retain(|window| window.send_blocking(SearchMsg::Status(status.clone())).is_ok());
                }
                Req::Query { client, .. } => {
                    questions.retain(|other| !matches!(other, Req::Query { client: c, .. } if *c == client));
                    questions.push(req);
                }
            }
            next = rx.try_recv().ok();
        }
        for question in questions {
            let Req::Query {
                reply,
                text,
                generation,
                limit,
                cancel,
                asked,
                ..
            } = question
            else {
                continue;
            };
            let (mut hits, mut total) = (Vec::new(), 0);
            for index in indexes.iter().flatten() {
                let found = search(index, &text, limit, &cancel);
                total += found.total_matches;
                hits.extend(found.slots.into_iter().filter_map(|slot| {
                    let path = index.path_of(slot)?;
                    let parent = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                    Some(Hit {
                        name: index.name(slot),
                        parent,
                        is_dir: index.is_dir(slot),
                        path,
                    })
                }));
            }
            hits.truncate(limit);
            if !cancel.load(Ordering::Relaxed) {
                // A closed window's answer has nowhere to go; that is fine.
                let _ = reply.send_blocking(SearchMsg::Results {
                    generation,
                    hits,
                    total,
                    took: asked.elapsed(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_drives_use_the_service() {
        assert_eq!(drive_letter(Path::new(r"C:\")), Some('C'));
        assert_eq!(drive_letter(Path::new(r"C:\Users")), None);
        assert_eq!(drive_letter(Path::new(r"\\server\share")), None);
    }
}
