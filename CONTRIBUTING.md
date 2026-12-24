# Contributing to Rusty Files

Thanks for wanting to help. Bug reports, ideas and pull requests are all welcome.

## Reporting a bug or asking for a feature

Open an issue and pick the matching template. For a bug, say what you did, what you expected, what happened, and
your Windows build (`winver`). A screenshot helps for anything visual.

Security problems do not go in public issues: see [SECURITY.md](SECURITY.md).

## Making a change

1. Fork the repository and make a branch from `main`.
2. For anything larger than a small fix, open an issue first so the approach can be agreed before you write it.
3. Make the change, then run the checks below.
4. Open a pull request against `main` and fill in the template. Only maintainers merge.

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

All three must pass. A first debug build takes about five minutes.

## Rules the code follows

- **The UI thread never touches the disk, the network or the shell.** That work goes to a background thread and
  comes back as a message.
- **Every list is virtualized.** Drawing cost must not depend on how many items a folder has.
- **All colours, sizes, spacing and durations live in `crates/bolt-app/src/theme.rs`.** No literal values elsewhere
  in `bolt-app`.
- **File safety:** use `IFileOperation`; delete goes to the Recycle Bin; never overwrite silently; permanent delete
  always asks first.
- **Tests only modify files inside temporary folders they create** (`tempfile::TempDir`). A test must never touch
  the real Recycle Bin, clipboard, registry or user folders.
- **`unsafe` only at Win32 and COM boundaries**, each block with a `// SAFETY:` comment.
- **GPUI is pre-1.0 and pinned.** Read the pinned source before using an API, and do not change the pinned
  versions in a feature pull request.
- **No speed claims without a measurement.** If a change is about performance, say how you measured it and on
  what machine; results are recorded in `docs/perf.md`.
- `bolt-core` and `bolt-index` must not depend on the UI.

When a feature lands, update its row in `docs/explorer-parity.md`.

## Licence

By contributing you agree that your contribution is licensed under the [MIT licence](LICENSE).
