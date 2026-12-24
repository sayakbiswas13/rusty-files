//! Times `list_dir` on a folder given on the command line. Read-only.
use bolt_core::{CancelToken, ListOptions, Listing, list_dir};
use std::time::Instant;

fn main() {
    let path = std::path::PathBuf::from(std::env::args().nth(1).expect("folder"));
    let watch = std::env::args().nth(2).is_some();
    let _watcher = watch.then(|| bolt_core::watch::Watcher::new(&path, || {}).ok());
    let mut times = Vec::new();
    for _ in 0..15 {
        let mut listing = Listing::new();
        let began = Instant::now();
        list_dir(&path, ListOptions::default(), &CancelToken::new(), &mut listing, |_| {}).expect("list");
        times.push((began.elapsed().as_secs_f64() * 1000.0, listing.len()));
    }
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!(
        "watch={watch} rows={} min {:.1} median {:.1} max {:.1} ms",
        times[0].1, times[0].0, times[7].0, times[14].0
    );
}
