//! Creates a flat folder of empty files for manual and scripted benchmarks.
//! Always inside the system temp folder: `%TEMP%\bolt-fixture-<count>`.
//! Prints the folder path. Pass `--remove` to delete it again.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let count: usize = args.iter().filter_map(|a| a.parse().ok()).next().unwrap_or(100_000);
    let dir = std::env::temp_dir().join(format!("bolt-fixture-{count}"));
    if args.iter().any(|a| a == "--remove") {
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("remove fixture");
        }
        return;
    }
    if !dir.exists() {
        std::fs::create_dir(&dir).expect("create fixture dir");
        bolt_bench::make_flat_fixture(&dir, count);
    }
    println!("{}", dir.display());
}
