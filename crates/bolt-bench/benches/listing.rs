//! Measures listing and sorting of a large flat folder.
//! `cargo bench -p bolt-bench --bench listing -- [file_count]`

use bolt_bench::{make_flat_fixture, ms, stats};
use bolt_core::{CancelToken, ListOptions, Listing, SortKey, SortSpec, list_dir, sorted_order};
use std::time::{Duration, Instant};

fn main() {
    let count: usize = std::env::args()
        .filter_map(|a| a.parse().ok())
        .next()
        .unwrap_or(100_000);
    let tmp = tempfile::tempdir().expect("temp dir");
    eprintln!("creating {count} files in {} ...", tmp.path().display());
    let t = Instant::now();
    make_flat_fixture(tmp.path(), count);
    eprintln!("fixture ready in {:.1} s", t.elapsed().as_secs_f64());

    const RUNS: usize = 15;
    let (mut first, mut first_sorted, mut total, mut sort_name, mut sort_size) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut first_rows = 0;
    let mut bytes = 0;
    for _ in 0..RUNS {
        let mut listing = Listing::new();
        let start = Instant::now();
        let mut t_first: Option<(Duration, Duration, usize)> = None;
        list_dir(
            tmp.path(),
            ListOptions::default(),
            &CancelToken::new(),
            &mut listing,
            |l| {
                if t_first.is_none() {
                    let raw = start.elapsed();
                    // What the app does before showing first rows: sort the first chunk.
                    let order = sorted_order(l, SortSpec::default());
                    std::hint::black_box(&order);
                    t_first = Some((raw, start.elapsed(), l.len()));
                }
            },
        )
        .expect("list");
        total.push(start.elapsed());
        let (raw, sorted, rows) = t_first.expect("at least one chunk");
        first.push(raw);
        first_sorted.push(sorted);
        first_rows = rows;
        assert_eq!(listing.len(), count);
        bytes = listing.heap_bytes();

        let t = Instant::now();
        std::hint::black_box(sorted_order(&listing, SortSpec::default()));
        sort_name.push(t.elapsed());
        let t = Instant::now();
        std::hint::black_box(sorted_order(
            &listing,
            SortSpec {
                key: SortKey::Size,
                descending: true,
                dirs_first: true,
                group: None,
            },
        ));
        sort_size.push(t.elapsed());
    }

    println!("files: {count}   runs: {RUNS}   (min / median / max)");
    let line = |name: &str, v: Vec<Duration>| {
        let s = stats(v);
        println!(
            "{name:<34} {:>10} / {:>10} / {:>10}",
            ms(s.min),
            ms(s.median),
            ms(s.max)
        );
    };
    line("first chunk enumerated", first);
    line(&format!("first {first_rows} rows sorted, ready"), first_sorted);
    line("full enumeration", total);
    line("sort by name (natural)", sort_name);
    line("sort by size", sort_size);
    println!(
        "listing memory: {:.1} MB ({:.0} bytes per file)",
        bytes as f64 / 1e6,
        bytes as f64 / count as f64
    );
}
