//! Reads the start of a text file for the preview panel.
//!
//! Opens file contents, so it must never be pointed at a cloud placeholder:
//! that would download the file. The check here is the last line of defence;
//! callers should also skip entries flagged in the listing.

use std::io::Read;
use std::path::Path;

const RECALL_FLAGS: u32 = 0x0040_0000 | 0x0004_0000 | 0x0000_1000; // recall on data access, recall on open, offline

/// Extensions previewed as text.
pub fn is_text_ext(ext: &str) -> bool {
    const TEXT: [&str; 34] = [
        "txt",
        "md",
        "log",
        "json",
        "toml",
        "yaml",
        "yml",
        "rs",
        "py",
        "js",
        "ts",
        "tsx",
        "jsx",
        "css",
        "html",
        "htm",
        "xml",
        "ini",
        "cfg",
        "conf",
        "csv",
        "c",
        "h",
        "cpp",
        "hpp",
        "cs",
        "go",
        "java",
        "sh",
        "ps1",
        "bat",
        "cmd",
        "sql",
        "gitignore",
    ];
    TEXT.contains(&ext.to_ascii_lowercase().as_str())
}

/// The first `max_bytes` of a text file. `Err` carries a short reason to show instead.
pub fn text_head(path: &Path, max_bytes: usize) -> Result<String, &'static str> {
    use std::os::windows::fs::MetadataExt;
    let meta = std::fs::metadata(path).map_err(|_| "Can\u{2019}t read this file")?;
    if meta.file_attributes() & RECALL_FLAGS != 0 {
        return Err("Online-only file: not downloaded for preview");
    }
    let mut bytes = Vec::with_capacity(max_bytes.min(meta.len() as usize));
    std::fs::File::open(path)
        .and_then(|file| file.take(max_bytes as u64).read_to_end(&mut bytes))
        .map_err(|_| "Can\u{2019}t read this file")?;
    if bytes.contains(&0) {
        return Err("Not a text file");
    }
    // The cut may land inside a character: drop the broken tail.
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text.to_string(),
        Err(e) if e.valid_up_to() + 4 >= bytes.len() => String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned(),
        Err(_) => String::from_utf8_lossy(&bytes).into_owned(),
    };
    Ok(text.replace('\t', "    ").replace('\r', ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_head_and_rejects_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let text = tmp.path().join("a.txt");
        std::fs::write(&text, "héllo\tworld\r\n".repeat(100)).unwrap();
        let head = text_head(&text, 64).unwrap();
        assert!(head.len() <= 80 && head.starts_with("héllo    world\n"));
        let binary = tmp.path().join("b.txt");
        std::fs::write(&binary, [1u8, 0, 2, 0]).unwrap();
        assert_eq!(text_head(&binary, 64), Err("Not a text file"));
        assert!(text_head(&tmp.path().join("missing.txt"), 64).is_err());
        assert!(is_text_ext("RS") && !is_text_ext("exe"));
    }
}
