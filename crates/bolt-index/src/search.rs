//! Name search over an [`Index`].
//!
//! The query is split on whitespace into terms; an entry matches if its case-folded name contains **every** term.
//! Results are ranked: a name equal to the whole query first, then names starting with the first term, then other
//! matches; within a class shorter names first, then lower slots (so the order is deterministic).
//!
//! A term of the form `key:value` narrows the search instead of matching the name:
//! `ext:pdf` (several with commas), `kind:folder` or `kind:file`, `size:>10mb` or `size:<1kb`, and
//! `date:today`, `date:week`, `date:month`, `date:year` for when the item was last changed.
//! A query of filters alone lists everything they allow.
//!
//! The scan runs over the folded name pool on several threads, each keeping only its best `limit` hits, and
//! checks a cancellation flag every few thousand entries.

use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::index::{Index, Slot, TOMBSTONE};
use crate::wtf8;

/// Below this many slots the scan runs on the calling thread.
const PARALLEL_THRESHOLD: usize = 32_768;
/// Entries scanned between cancellation checks.
const CANCEL_STRIDE: usize = 4096;
const MAX_THREADS: usize = 16;

const CLASS_EXACT: u64 = 0;
const CLASS_PREFIX: u64 = 1;
const CLASS_SUBSTRING: u64 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResults {
    /// Best matches, best first, at most `limit`.
    pub slots: Vec<Slot>,
    /// Number of entries that matched (only of the part scanned, if cancelled).
    pub total_matches: u64,
    /// True if the cancellation flag was seen; the results are then incomplete.
    pub cancelled: bool,
}

/// A query prepared for matching.
struct Query {
    /// Folded terms, longest first (the longest term rejects the most names).
    terms: Vec<Vec<u8>>,
    /// The folded first term as typed, for prefix ranking.
    first: Vec<u8>,
    /// The folded whole query with single spaces, for exact ranking.
    whole: Vec<u8>,
    filters: Filters,
}

/// What the `key:value` terms of a query ask for.
#[derive(Default, PartialEq)]
struct Filters {
    /// Folded endings such as `.pdf`; a name must end with one of them.
    exts: Vec<Vec<u8>>,
    /// Folders only, or files only.
    dir: Option<bool>,
    min_size: Option<u64>,
    max_size: Option<u64>,
    /// Changed at or after this FILETIME.
    since: Option<i64>,
}

/// FILETIME ticks (100 ns) in a day.
const DAY: i64 = 24 * 60 * 60 * 10_000_000;

fn filetime_now() -> i64 {
    const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    UNIX_EPOCH_TICKS + (since.as_nanos() / 100) as i64
}

/// `10mb`, `1.5 gb`, `300` (bytes).
fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().to_ascii_lowercase();
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = match &text[digits.len()..] {
        "" | "b" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1024.0 * 1024.0,
        "g" | "gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    let number: f64 = digits.trim().parse().ok()?;
    (number >= 0.0).then_some((number * unit) as u64)
}

impl Filters {
    /// Takes `term` if it is a filter. Anything else, including a filter with a value that makes no sense,
    /// stays an ordinary name term.
    fn take(&mut self, term: &str, now: i64) -> bool {
        let Some((key, value)) = term.split_once(':') else {
            return false;
        };
        match (key.to_ascii_lowercase().as_str(), value.to_ascii_lowercase().as_str()) {
            (_, "") => false,
            ("ext", list) => {
                for ext in list.split(',').filter(|e| !e.is_empty()) {
                    let dotted = format!(".{}", ext.trim_start_matches('.'));
                    self.exts.push(wtf8::fold(dotted.as_bytes()));
                }
                true
            }
            ("kind" | "type", "folder" | "folders" | "dir") => {
                self.dir = Some(true);
                true
            }
            ("kind" | "type", "file" | "files") => {
                self.dir = Some(false);
                true
            }
            ("size", bound) => {
                let (more, number) = match bound.as_bytes()[0] {
                    b'>' => (true, &bound[1..]),
                    b'<' => (false, &bound[1..]),
                    _ => return false,
                };
                let Some(bytes) = parse_size(number) else { return false };
                if more {
                    self.min_size = Some(bytes);
                } else {
                    self.max_size = Some(bytes);
                }
                true
            }
            ("date" | "modified", when) => {
                let days = match when {
                    "today" => 1,
                    "week" => 7,
                    "month" => 30,
                    "year" => 365,
                    _ => return false,
                };
                self.since = Some(now - days * DAY);
                true
            }
            _ => false,
        }
    }

    #[inline]
    fn allow(&self, index: &Index, slot: usize, name: &[u8]) -> bool {
        let is_dir = index.attrs[slot] & crate::index::ATTR_DIRECTORY != 0;
        if self.dir.is_some_and(|want| want != is_dir) {
            return false;
        }
        if !self.exts.is_empty() && (is_dir || !self.exts.iter().any(|ext| name.ends_with(ext))) {
            return false;
        }
        if self.min_size.is_some() || self.max_size.is_some() {
            // Sizes describe files; a folder has none to compare.
            let size = index.size[slot];
            if is_dir || self.min_size.is_some_and(|min| size < min) || self.max_size.is_some_and(|max| size > max) {
                return false;
            }
        }
        self.since.is_none_or(|since| index.mtime[slot] >= since)
    }
}

impl Query {
    fn new(query: &str) -> Option<Self> {
        let mut filters = Filters::default();
        let now = filetime_now();
        let folded: Vec<Vec<u8>> = query
            .split_whitespace()
            .filter(|term| !filters.take(term, now))
            .map(|t| wtf8::fold(t.as_bytes()))
            .collect();
        if folded.is_empty() && filters == Filters::default() {
            return None;
        }
        let first = folded.first().cloned().unwrap_or_default();
        let whole = folded.join(&b' ');
        let mut terms = folded;
        terms.sort_by_key(|t| std::cmp::Reverse(t.len()));
        terms.dedup();
        Some(Self {
            terms,
            first,
            whole,
            filters,
        })
    }
}

/// Position of the first occurrence of `needle` (non-empty) in `hay`.
#[inline]
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let n = needle.len();
    if n > hay.len() {
        return None;
    }
    let first = needle[0];
    let rest = &needle[1..];
    let last = hay.len() - n;
    let mut i = 0;
    while i <= last {
        if hay[i] == first && &hay[i + 1..i + n] == rest {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
fn key(class: u64, name_len: usize, slot: usize) -> u64 {
    (class << 48) | ((name_len.min(0xFFFF) as u64) << 32) | slot as u64
}

struct Partial {
    /// Max-heap of the smallest `limit` keys seen.
    best: BinaryHeap<u64>,
    total: u64,
    cancelled: bool,
}

fn scan_range(index: &Index, q: &Query, range: std::ops::Range<usize>, limit: usize, cancel: &AtomicBool) -> Partial {
    let mut out = Partial {
        best: BinaryHeap::with_capacity(limit.min(4096) + 1),
        total: 0,
        cancelled: false,
    };
    let folded = &index.folded[..];
    let offs = &index.name_off[range.clone()];
    let lens = &index.name_len[range.clone()];
    let frns = &index.frn[range.clone()];
    // With filters alone there is no name to match.
    let (longest, others): (&[u8], &[Vec<u8>]) = match q.terms.split_first() {
        Some((longest, others)) => (longest, others),
        None => (&[], &[]),
    };
    let filtered = q.filters != Filters::default();
    for (i, ((&off, &len), &frn)) in offs.iter().zip(lens).zip(frns).enumerate() {
        if i % CANCEL_STRIDE == 0 && cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        let len = usize::from(len);
        if len < longest.len() || frn == TOMBSTONE {
            continue;
        }
        let off = off as usize;
        let Some(name) = folded.get(off..off + len) else {
            continue;
        };
        if !longest.is_empty() && (find(name, longest).is_none() || !others.iter().all(|t| find(name, t).is_some())) {
            continue;
        }
        if filtered && !q.filters.allow(index, range.start + i, name) {
            continue;
        }
        out.total += 1;
        if limit == 0 {
            continue;
        }
        let class = if longest.is_empty() {
            CLASS_SUBSTRING
        } else if name == q.whole.as_slice() {
            CLASS_EXACT
        } else if name.starts_with(&q.first) {
            CLASS_PREFIX
        } else {
            CLASS_SUBSTRING
        };
        let k = key(class, len, range.start + i);
        if out.best.len() < limit {
            out.best.push(k);
        } else if let Some(mut worst) = out.best.peek_mut()
            && k < *worst
        {
            *worst = k;
        }
    }
    out
}

fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(MAX_THREADS)
}

/// Searches names for `query` and returns the best `limit` matches. See the module docs for matching and ranking.
/// An empty query matches nothing. Set `cancel` from another thread to stop early.
pub fn search(index: &Index, query: &str, limit: usize, cancel: &AtomicBool) -> SearchResults {
    search_with_threads(index, query, limit, cancel, 0)
}

/// Like [`search`] with an explicit thread count (`0` = one per core, at most 16).
pub fn search_with_threads(
    index: &Index,
    query: &str,
    limit: usize,
    cancel: &AtomicBool,
    threads: usize,
) -> SearchResults {
    let Some(q) = Query::new(query) else {
        return SearchResults::default();
    };
    let slots = index.slot_count();
    let threads = if slots < PARALLEL_THRESHOLD {
        1
    } else {
        if threads == 0 { default_threads() } else { threads }.max(1)
    };

    let partials: Vec<Partial> = if threads == 1 {
        vec![scan_range(index, &q, 0..slots, limit, cancel)]
    } else {
        let chunk = slots.div_ceil(threads);
        let q = &q;
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|t| {
                    let range = (t * chunk).min(slots)..((t + 1) * chunk).min(slots);
                    scope.spawn(move || scan_range(index, q, range, limit, cancel))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("search worker panicked"))
                .collect()
        })
    };

    let mut keys: Vec<u64> = Vec::new();
    let mut total = 0;
    let mut cancelled = false;
    for p in partials {
        total += p.total;
        cancelled |= p.cancelled;
        keys.extend(p.best);
    }
    keys.sort_unstable();
    keys.truncate(limit);
    SearchResults {
        slots: keys.into_iter().map(|k| k as u32).collect(),
        total_matches: total,
        cancelled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{IndexSource, NewEntry};

    fn index_of(names: &[&str]) -> Index {
        let mut ix = Index::new("C:\\", 5, IndexSource::Scan);
        for (i, n) in names.iter().enumerate() {
            ix.insert(NewEntry {
                frn: 100 + i as u64,
                parent: 5,
                name: n.as_bytes(),
                size: 0,
                mtime: 0,
                attrs: 0,
            });
        }
        ix
    }

    fn names(ix: &Index, r: &SearchResults) -> Vec<String> {
        r.slots.iter().map(|&s| ix.name(s)).collect()
    }

    #[test]
    fn ranking_exact_then_prefix_then_substring_then_shorter() {
        let ix = index_of(&[
            "my report final.docx",
            "Report.docx",
            "REPORT",
            "report-2024.xlsx",
            "annual report",
            "reports",
            "unrelated.txt",
        ]);
        let never = AtomicBool::new(false);
        let r = search(&ix, "report", 10, &never);
        assert_eq!(r.total_matches, 6);
        assert!(!r.cancelled);
        assert_eq!(
            names(&ix, &r),
            [
                "REPORT",
                "reports",
                "Report.docx",
                "report-2024.xlsx",
                "annual report",
                "my report final.docx"
            ]
        );
        // The limit keeps the best ones.
        let r = search(&ix, "report", 2, &never);
        assert_eq!(names(&ix, &r), ["REPORT", "reports"]);
        assert_eq!(r.total_matches, 6);
        let r = search(&ix, "report", 0, &never);
        assert!(r.slots.is_empty());
        assert_eq!(r.total_matches, 6);
    }

    #[test]
    fn filters_narrow_by_extension_kind_size_and_date() {
        let mut ix = Index::new("C:\\", 5, IndexSource::Scan);
        let now = filetime_now();
        let entries: [(&str, u64, i64, u32); 5] = [
            ("report.PDF", 2 * 1024 * 1024, now - 2 * DAY, 0),
            ("report.docx", 10, now - 400 * DAY, 0),
            ("notes.pdf", 100, now, 0),
            ("reports", 0, now, crate::index::ATTR_DIRECTORY),
            ("archive.pdf", 0, now, crate::index::ATTR_DIRECTORY),
        ];
        for (i, (name, size, mtime, attrs)) in entries.into_iter().enumerate() {
            ix.insert(NewEntry {
                frn: 100 + i as u64,
                parent: 5,
                name: name.as_bytes(),
                size,
                mtime,
                attrs,
            });
        }
        let never = AtomicBool::new(false);
        let found = |query: &str| {
            let mut got = names(&ix, &search(&ix, query, 10, &never));
            got.sort();
            got
        };
        // A folder whose name ends like an extension is not a file of that type.
        assert_eq!(found("ext:pdf"), ["notes.pdf", "report.PDF"]);
        assert_eq!(found("report ext:pdf,docx"), ["report.PDF", "report.docx"]);
        assert_eq!(found("kind:folder"), ["archive.pdf", "reports"]);
        assert_eq!(found("report kind:file"), ["report.PDF", "report.docx"]);
        assert_eq!(found("size:>1mb"), ["report.PDF"]);
        assert_eq!(found("size:<1kb ext:pdf"), ["notes.pdf"]);
        assert_eq!(found("report date:week"), ["report.PDF", "reports"]);
        // Not a filter: an unknown key or a senseless value is searched for as text.
        assert!(found("size:big").is_empty());
        assert!(search(&ix, "   ", 10, &never).slots.is_empty());
    }

    #[test]
    fn multiple_terms_are_anded_and_case_is_ignored() {
        let ix = index_of(&[
            "Holiday Photos 2023.zip",
            "photos.txt",
            "2023 budget.xlsx",
            "PHOTOS-2023-raw",
            "Ünïcode ÉCOLE.txt",
        ]);
        let never = AtomicBool::new(false);
        assert_eq!(
            names(&ix, &search(&ix, "photos 2023", 10, &never)),
            ["PHOTOS-2023-raw", "Holiday Photos 2023.zip"]
        );
        assert_eq!(
            names(&ix, &search(&ix, "  2023   PHOTOS ", 10, &never)),
            ["PHOTOS-2023-raw", "Holiday Photos 2023.zip"]
        );
        assert_eq!(names(&ix, &search(&ix, "école ünï", 10, &never)), ["Ünïcode ÉCOLE.txt"]);
        assert_eq!(
            names(&ix, &search(&ix, "2023 budget.xlsx", 10, &never)),
            ["2023 budget.xlsx"]
        );
        assert!(search(&ix, "photos 2024", 10, &never).slots.is_empty());
        assert!(search(&ix, "", 10, &never).slots.is_empty());
        assert!(search(&ix, "   ", 10, &never).slots.is_empty());
        assert_eq!(search(&ix, "o o o", 10, &never).total_matches, 4);
    }

    #[test]
    fn removed_entries_are_not_found() {
        let mut ix = index_of(&["keep.txt", "drop.txt"]);
        ix.remove(101);
        let never = AtomicBool::new(false);
        let r = search(&ix, "txt", 10, &never);
        assert_eq!(names(&ix, &r), ["keep.txt"]);
    }

    fn big_index(n: u64) -> Index {
        let mut ix = Index::new("C:\\", 5, IndexSource::Scan);
        for i in 0..n {
            let name = if i % 1000 == 7 {
                format!("needle-{i}.dat")
            } else {
                format!("file-{i:07}.bin")
            };
            ix.insert(NewEntry {
                frn: 100 + i,
                parent: 5,
                name: name.as_bytes(),
                size: 0,
                mtime: 0,
                attrs: 0,
            });
        }
        ix
    }

    #[test]
    fn parallel_and_single_threaded_agree() {
        let ix = big_index(200_000);
        let never = AtomicBool::new(false);
        let one = search_with_threads(&ix, "needle", 50, &never, 1);
        assert_eq!(one.total_matches, 200);
        assert_eq!(one.slots.len(), 50);
        for threads in [0, 2, 3, 7, 16, 64] {
            assert_eq!(
                search_with_threads(&ix, "needle", 50, &never, threads),
                one,
                "{threads} threads"
            );
        }
        let all = search_with_threads(&ix, "file bin 00", 1_000_000, &never, 5);
        assert_eq!(all.total_matches as usize, all.slots.len());
        assert_eq!(all, search_with_threads(&ix, "file bin 00", 1_000_000, &never, 1));
    }

    #[test]
    fn cancellation_stops_the_scan() {
        let ix = big_index(200_000);
        let cancelled = AtomicBool::new(true);
        let r = search(&ix, "file", 10, &cancelled);
        assert!(r.cancelled);
        assert_eq!(r.total_matches, 0);
        let r = search_with_threads(&ix, "file", 10, &cancelled, 1);
        assert!(r.cancelled);
    }
}
