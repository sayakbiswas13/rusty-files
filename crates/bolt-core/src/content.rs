//! Looking for text inside the files of a folder and its subfolders.
//! Blocking file work: call from a background thread.
//!
//! Only files that look like text are read, and never a cloud placeholder:
//! opening one would download it.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const ATTR_REPARSE_POINT: u32 = 0x400;
const ATTR_OFFLINE: u32 = 0x1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
const NOT_LOCAL: u32 = ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentHit {
    pub path: PathBuf,
    /// 1-based line of the first match in the file.
    pub line: usize,
    /// That line, trimmed and shortened.
    pub text: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Larger files are skipped.
    pub max_file_bytes: u64,
    /// Stop after this many files have matched.
    pub max_hits: usize,
    /// Stop after looking at this many files.
    pub max_files: usize,
    /// Longest snippet kept, in characters.
    pub snippet_chars: usize,
    /// Office documents and PDFs larger than this are skipped.
    pub max_document_bytes: u64,
    /// How much of a document's text is looked at.
    pub document_chars: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files_read: usize,
    /// A limit ended the search before the whole folder was covered.
    pub stopped_early: bool,
}

/// The text of a file, if it is text: UTF-8 (or plain ASCII) without NUL bytes, or UTF-16 with a byte-order mark.
fn decode(bytes: &[u8]) -> Option<String> {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => {
            let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes(*p)).collect();
            Some(String::from_utf16_lossy(&units))
        }
        [0xFE, 0xFF, rest @ ..] => {
            let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|p| u16::from_be_bytes(*p)).collect();
            Some(String::from_utf16_lossy(&units))
        }
        _ if bytes.contains(&0) => None,
        _ => Some(String::from_utf8_lossy(bytes).into_owned()),
    }
}

/// The first line of `text` that contains `needle` (already lower-case), ignoring case.
fn first_match(text: &str, needle: &str, snippet_chars: usize) -> Option<(usize, String)> {
    text.lines().enumerate().find_map(|(ix, line)| {
        line.to_lowercase().contains(needle).then(|| {
            let trimmed = line.trim();
            let mut snippet: String = trimmed.chars().take(snippet_chars).collect();
            if trimmed.chars().count() > snippet_chars {
                snippet.push('\u{2026}');
            }
            (ix + 1, snippet)
        })
    })
}

/// Searches every text file, Office document and PDF under `root` for `needle`, ignoring case, and calls `found` for each file
/// that contains it. Junctions and symlinks are not followed. Set `cancel` to stop.
pub fn search(
    root: &Path,
    needle: &str,
    limits: Limits,
    cancel: &AtomicBool,
    mut found: impl FnMut(ContentHit),
) -> Summary {
    let needle = needle.to_lowercase();
    let mut summary = Summary::default();
    if needle.is_empty() {
        return summary;
    }
    let (mut hits, mut seen) = (0, 0);
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue; // No access, or gone: nothing to search there.
        };
        for entry in entries.flatten() {
            if cancel.load(Ordering::Relaxed) {
                summary.stopped_early = true;
                return summary;
            }
            // On Windows this comes with the directory entry: no extra call per file.
            let Ok(meta) = entry.metadata() else { continue };
            let attrs = meta.file_attributes();
            if attrs & ATTR_REPARSE_POINT != 0 {
                continue;
            }
            if meta.is_dir() {
                pending.push(entry.path());
                continue;
            }
            seen += 1;
            if seen > limits.max_files {
                summary.stopped_early = true;
                return summary;
            }
            if attrs & NOT_LOCAL != 0 || meta.len() == 0 {
                continue;
            }
            let path = entry.path();
            let document = path
                .extension()
                .and_then(|ext| crate::rich::kind_of(&ext.to_string_lossy()))
                .is_some_and(|kind| !matches!(kind, crate::rich::Kind::Media));
            let text = if document {
                if meta.len() > limits.max_document_bytes {
                    continue;
                }
                crate::rich::document_text(&path, limits.document_chars)
            } else {
                if meta.len() > limits.max_file_bytes {
                    continue;
                }
                std::fs::read(&path).ok().and_then(|bytes| decode(&bytes))
            };
            summary.files_read += 1;
            let Some((line, text)) = text.and_then(|text| first_match(&text, &needle, limits.snippet_chars)) else {
                continue;
            };
            found(ContentHit { path, line, text });
            hits += 1;
            if hits >= limits.max_hits {
                summary.stopped_early = true;
                return summary;
            }
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        max_file_bytes: 1024,
        max_hits: 10,
        max_files: 100,
        snippet_chars: 12,
        max_document_bytes: 1024 * 1024,
        document_chars: 10_000,
    };

    #[test]
    fn finds_text_in_nested_files_and_skips_what_is_not_text() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("a.txt"), "first\n  The Needle is here, on line two\n").unwrap();
        std::fs::write(root.join("sub").join("b.md"), "nothing\n").unwrap();
        std::fs::write(root.join("sub").join("c.log"), "x\ny\nneedle\n").unwrap();
        std::fs::write(root.join("binary.bin"), b"needle\0needle").unwrap();
        std::fs::write(root.join("big.txt"), "needle ".repeat(400)).unwrap();
        let wide: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("wide NEEDLE".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        std::fs::write(root.join("wide.txt"), wide).unwrap();

        let mut hits = Vec::new();
        let never = AtomicBool::new(false);
        let summary = search(root, "needle", LIMITS, &never, |hit| hits.push(hit));
        hits.sort_by(|a, b| a.path.cmp(&b.path));
        let seen: Vec<(String, usize, &str)> = hits
            .iter()
            .map(|h| {
                (
                    h.path.file_name().unwrap().to_string_lossy().into_owned(),
                    h.line,
                    h.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("a.txt".to_string(), 2, "The Needle i\u{2026}"),
                ("c.log".to_string(), 3, "needle"),
                ("wide.txt".to_string(), 1, "wide NEEDLE"),
            ]
        );
        assert!(!summary.stopped_early);
        // The file over the size limit was never opened.
        assert_eq!(summary.files_read, 5);

        let stop = AtomicBool::new(true);
        assert!(search(root, "needle", LIMITS, &stop, |_| panic!("cancelled")).stopped_early);
        let one = Limits { max_hits: 1, ..LIMITS };
        let mut count = 0;
        assert!(search(root, "needle", one, &never, |_| count += 1).stopped_early);
        assert_eq!(count, 1);
    }

    #[test]
    fn finds_words_inside_a_word_document() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("word")).unwrap();
        let xml = "<w:document><w:body><w:p><w:r><w:t>Quarterly budget review</w:t></w:r></w:p></w:body></w:document>";
        std::fs::write(root.join("word").join("document.xml"), xml).unwrap();
        let zipped = crate::archive::compress(&[root.join("word")]).unwrap();
        let docx = root.join("report.docx");
        assert!(zipped.starts_with(root) && docx.starts_with(root));
        std::fs::rename(&zipped, &docx).unwrap();
        std::fs::remove_dir_all(root.join("word")).unwrap();
        let mut hits = Vec::new();
        search(root, "BUDGET", LIMITS, &AtomicBool::new(false), |hit| hits.push(hit));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, docx);
    }
}
