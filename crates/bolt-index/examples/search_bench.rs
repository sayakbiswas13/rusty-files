//! Search benchmark: builds 1,000,000 synthetic entries in memory and times 20 queries of varying selectivity.
//!
//! Run in release: `cargo run --release -p bolt-index --example search_bench`.
//! Nothing touches the disk. Each query is run `RUNS` times; the table shows the median and the worst run, and the
//! summary gives min / median / max over the 20 queries for both.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use bolt_index::index::{ATTR_DIRECTORY, Index, IndexSource, NewEntry};
use bolt_index::search::search_with_threads;

const ENTRIES: u64 = 1_000_000;
const RUNS: usize = 7;
const LIMIT: usize = 100;

const WORDS: &[&str] = &[
    "report",
    "invoice",
    "holiday",
    "photo",
    "budget",
    "draft",
    "final",
    "notes",
    "meeting",
    "project",
    "backup",
    "archive",
    "summary",
    "contract",
    "resume",
    "presentation",
    "screenshot",
    "download",
    "setup",
    "config",
    "readme",
    "license",
    "index",
    "main",
    "module",
    "test",
    "data",
    "export",
    "import",
    "scan",
    "letter",
    "receipt",
    "manual",
    "guide",
    "plan",
    "roadmap",
    "design",
    "mockup",
    "icon",
    "banner",
    "track",
    "album",
    "movie",
    "clip",
    "render",
    "texture",
    "shader",
    "level",
    "save",
    "profile",
    "cache",
    "thumb",
    "log",
    "trace",
    "dump",
    "patch",
    "release",
    "build",
    "package",
    "bundle",
    "library",
    "vendor",
    "sample",
    "Übersicht",
];
const EXTS: &[&str] = &[
    "txt", "docx", "xlsx", "pdf", "jpg", "png", "rs", "toml", "json", "dll", "exe", "mp3", "mp4", "zip", "log", "dat",
    "html", "css", "js", "h",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[(self.next() % list.len() as u64) as usize]
    }
}

fn build() -> Index {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let root = 5u64;
    let mut ix = Index::new("C:\\", root, IndexSource::Mft);
    ix.reserve(ENTRIES as usize, ENTRIES as usize * 24);
    let mut dirs: Vec<u64> = vec![root];
    let mut name = String::new();
    for i in 0..ENTRIES {
        let frn = 1000 + i;
        let parent = dirs[(rng.next() % dirs.len() as u64) as usize];
        name.clear();
        let is_dir = i % 12 == 0;
        // Mixed shapes and capitalisation, like real folders: "Report_final_0001234.docx", "IMG_0001234.jpg", ...
        match rng.next() % 5 {
            0 => name.push_str(&format!("IMG_{i:07}")),
            1 => name.push_str(&format!("{}-{}", rng.pick(WORDS), i)),
            2 => name.push_str(&format!(
                "{} {} {}",
                rng.pick(WORDS),
                rng.pick(WORDS),
                2000 + rng.next() % 27
            )),
            3 => {
                let w = rng.pick(WORDS);
                let mut c = w.chars();
                let first = c.next().unwrap().to_uppercase().collect::<String>();
                name.push_str(&format!("{first}{}_{}_{i:07}", c.as_str(), rng.pick(WORDS)));
            }
            _ => name.push_str(&format!("{}{:x}", rng.pick(WORDS).to_uppercase(), rng.next() as u32)),
        }
        if !is_dir {
            name.push('.');
            name.push_str(rng.pick(EXTS));
        }
        ix.insert(NewEntry {
            frn,
            parent,
            name: name.as_bytes(),
            size: rng.next() % 10_000_000,
            mtime: i as i64,
            attrs: if is_dir { ATTR_DIRECTORY } else { 0x20 },
        });
        if is_dir && dirs.len() < 50_000 {
            dirs.push(frn);
        }
    }
    ix.insert(NewEntry {
        frn: 1,
        parent: root,
        name: b"the-only-needle-in-the-haystack.cfg",
        size: 1,
        mtime: 1,
        attrs: 0x20,
    });
    ix
}

fn main() {
    let t = Instant::now();
    let index = build();
    let name_bytes: usize = index.slots().map(|s| index.name_bytes(s).len()).sum();
    println!(
        "built {} entries, {} name bytes (avg {:.1}), in {:.0?}",
        index.len(),
        name_bytes,
        name_bytes as f64 / index.len() as f64,
        t.elapsed()
    );
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    println!(
        "logical cores: {threads}; search threads: {}; result limit: {LIMIT}; runs per query: {RUNS}",
        threads.min(16)
    );
    if cfg!(debug_assertions) {
        println!("WARNING: debug build; these numbers are not meaningful. Use --release.");
    }

    // Twenty queries, from "matches almost everything" to "matches nothing".
    let queries = [
        "e",
        "a",
        ".",
        "re",
        "img",
        "report",
        ".txt",
        "photo",
        "2024",
        "final",
        "report final",
        "img_0001",
        "budget 2019 xlsx",
        "e a o",
        "übersicht",
        "holiday photo 20",
        "needle haystack",
        "the-only-needle-in-the-haystack.cfg",
        "zzzzqqqq",
        "screenshot-123456",
    ];
    let never = AtomicBool::new(false);
    // Warm-up.
    for q in queries {
        std::hint::black_box(search_with_threads(&index, q, LIMIT, &never, 0));
    }

    println!("\n{:<40} {:>10} {:>10} {:>10}", "query", "matches", "median", "worst");
    let mut medians: Vec<Duration> = Vec::new();
    let mut worsts: Vec<Duration> = Vec::new();
    for q in queries {
        let mut times = Vec::with_capacity(RUNS);
        let mut matches = 0;
        for _ in 0..RUNS {
            let t = Instant::now();
            let r = search_with_threads(&index, q, LIMIT, &never, 0);
            times.push(t.elapsed());
            matches = r.total_matches;
            std::hint::black_box(r);
        }
        times.sort();
        let (median, worst) = (times[RUNS / 2], times[RUNS - 1]);
        println!(
            "{:<40} {:>10} {:>10.2?} {:>10.2?}",
            format!("{q:?}"),
            matches,
            median,
            worst
        );
        medians.push(median);
        worsts.push(worst);
    }
    medians.sort();
    worsts.sort();
    println!(
        "\nper-query median, over {} queries: min {:.2?}  median {:.2?}  max {:.2?}",
        queries.len(),
        medians[0],
        medians[queries.len() / 2],
        medians[queries.len() - 1]
    );
    println!(
        "per-query worst run, over {} queries: min {:.2?}  median {:.2?}  max {:.2?}",
        queries.len(),
        worsts[0],
        worsts[queries.len() / 2],
        worsts[queries.len() - 1]
    );

    // Single-threaded reference for the heaviest and the most selective query.
    for q in ["e", "zzzzqqqq"] {
        let t = Instant::now();
        std::hint::black_box(search_with_threads(&index, q, LIMIT, &never, 1));
        println!("single thread {q:?}: {:.2?}", t.elapsed());
    }
}
