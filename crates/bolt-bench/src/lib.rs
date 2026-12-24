//! Benchmarks and fixtures. Fixtures are only ever created inside temp folders.

use std::path::Path;
use std::time::Duration;

/// Creates `count` empty files in `dir`, which must be inside the system temp folder.
pub fn make_flat_fixture(dir: &Path, count: usize) {
    let temp = std::env::temp_dir().canonicalize().expect("temp dir");
    let target = dir.canonicalize().expect("fixture dir");
    assert!(
        target.starts_with(&temp),
        "fixtures may only be written inside the temp folder"
    );
    const EXTS: [&str; 8] = ["txt", "png", "rs", "pdf", "json", "mp4", "docx", "log"];
    for i in 0..count {
        // Mixed names so natural sorting has real work to do.
        let name = format!(
            "{}_{:06}.{}",
            ["report", "IMG", "draft", "Notes"][i % 4],
            (i * 7919) % count,
            EXTS[i % 8]
        );
        std::fs::File::create(dir.join(name)).expect("create fixture file");
    }
}

pub struct Stats {
    pub min: Duration,
    pub median: Duration,
    pub max: Duration,
}

pub fn stats(mut samples: Vec<Duration>) -> Stats {
    samples.sort();
    Stats {
        min: samples[0],
        median: samples[samples.len() / 2],
        max: samples[samples.len() - 1],
    }
}

pub fn ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1000.0)
}
