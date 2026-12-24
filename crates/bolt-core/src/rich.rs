//! Previews of files that are not plain text or pictures: the first page of a PDF,
//! the text of an Office document, and a frame plus length for video and audio.
//! Everything here blocks and uses COM or a system tool: call it from a background thread.
//!
//! Nothing here plays media or lays out an Office document; see `docs/explorer-parity.md`.
//! A cloud placeholder is never opened: that would download it.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::Win32::Foundation::{PROPERTYKEY, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP,
    ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    IShellItem2, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

const RECALL_FLAGS: u32 = 0x0040_0000 | 0x0004_0000 | 0x0000_1000; // recall on data access, recall on open, offline
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const MEDIA_PROPS: GUID = GUID::from_u128(0x64440490_4c8b_11d1_8b70_080036b11a03);
const VIDEO_PROPS: GUID = GUID::from_u128(0x64440491_4c8b_11d1_8b70_080036b11a03);
/// Length in 100 ns units.
const DURATION: PROPERTYKEY = PROPERTYKEY {
    fmtid: MEDIA_PROPS,
    pid: 3,
};
const FRAME_WIDTH: PROPERTYKEY = PROPERTYKEY {
    fmtid: VIDEO_PROPS,
    pid: 3,
};
const FRAME_HEIGHT: PROPERTYKEY = PROPERTYKEY {
    fmtid: VIDEO_PROPS,
    pid: 4,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    /// A zipped XML document; the string is the part that holds its text.
    Office(&'static str),
    /// Video or audio: a frame or cover from the system, and its length.
    Media,
    /// Older documents (Word 97, Excel 97, PowerPoint 97, RTF): text through the filter Windows
    /// Search uses for them.
    Filtered,
}

/// What kind of preview a file with this extension gets, if any.
pub fn kind_of(ext: &str) -> Option<Kind> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "pdf" => Kind::Pdf,
        "docx" | "docm" | "dotx" => Kind::Office("word/document.xml"),
        "pptx" | "pptm" | "ppsx" => Kind::Office("ppt/slides/slide*.xml"),
        "xlsx" | "xlsm" => Kind::Office("xl/sharedStrings.xml"),
        "odt" | "ods" | "odp" => Kind::Office("content.xml"),
        "doc" | "dot" | "xls" | "xlt" | "ppt" | "pps" | "rtf" => Kind::Filtered,
        "mp4" | "mkv" | "mov" | "avi" | "wmv" | "webm" | "m4v" | "mpg" | "mpeg" | "mp3" | "flac" | "wav" | "m4a"
        | "wma" | "aac" | "ogg" | "opus" => Kind::Media,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureFormat {
    Png,
    Bmp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rich {
    /// An encoded picture to show.
    pub picture: Option<(PictureFormat, Vec<u8>)>,
    /// Text to show when there is no picture.
    pub text: Option<String>,
    /// One line under the preview, such as "Page 1 of 12".
    pub caption: String,
    /// How many pages there are to turn through (0 when the preview has no pages).
    pub pages: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Width a PDF page is drawn at, and the largest side asked of a media frame.
    pub picture_px: u32,
    /// Larger PDF and Office files are not opened.
    pub max_file_bytes: u64,
    /// Longest text kept, in characters.
    pub text_chars: usize,
}

/// Loads the preview for `path`. `Err` carries a short reason to show instead.
pub fn load(path: &Path, kind: Kind, limits: Limits) -> Result<Rich, String> {
    load_page(path, kind, limits, 0)
}

/// [`load`] for one page of a document with pages (counted from 0; past the end shows the last).
pub fn load_page(path: &Path, kind: Kind, limits: Limits, page: u32) -> Result<Rich, String> {
    let meta = std::fs::metadata(path).map_err(|_| "Can\u{2019}t read this file".to_string())?;
    if meta.file_attributes() & RECALL_FLAGS != 0 {
        return Err("Online-only file: not downloaded for preview".into());
    }
    if !matches!(kind, Kind::Media) && meta.len() > limits.max_file_bytes {
        return Err("Too large to preview".into());
    }
    match kind {
        Kind::Filtered => on_single_thread(|| filter_text(path, limits.text_chars))
            .map(|text| Rich {
                text: Some(text),
                ..Rich::default()
            })
            .ok_or_else(|| "Windows has no text reader for this file type".to_string()),
        Kind::Pdf => on_com_thread(|| pdf_page(path, limits.picture_px, page))
            .map_err(|_| "Can\u{2019}t preview this PDF (it may be protected or damaged)".to_string()),
        Kind::Office(part) => office_text(path, part, limits.text_chars),
        Kind::Media => Ok(on_com_thread(|| Ok(media(path, limits.picture_px))).unwrap_or_default()),
    }
}

/// Runs `work` on a thread of its own in a single-threaded apartment. The filters for older
/// documents are apartment-threaded: from the multithreaded apartment they can only be reached
/// through a proxy, and `IFilter` has none.
fn on_single_thread<T: Send>(work: impl FnOnce() -> Option<T> + Send) -> Option<T> {
    use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                // SAFETY: balanced below on this same thread, after `work` has dropped its COM objects.
                let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                let result = work();
                if init.is_ok() {
                    // SAFETY: pairs with the successful CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
                result
            })
            .join()
            .ok()
            .flatten()
    })
}

/// Runs `work` on a thread of its own that has joined the multithreaded apartment.
/// The caller's thread belongs to a pool and may already be set up differently.
fn on_com_thread<T: Send>(work: impl FnOnce() -> windows::core::Result<T> + Send) -> windows::core::Result<T> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                // SAFETY: balanced below on this same thread, after `work` has dropped its COM objects.
                let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let result = work();
                if init.is_ok() {
                    // SAFETY: pairs with the successful CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
                result
            })
            .join()
            .unwrap_or_else(|_| Err(windows::core::Error::empty()))
    })
}

/// Draws one page with the PDF reader that ships with Windows and returns it as a PNG.
fn pdf_page(path: &Path, width: u32, page: u32) -> windows::core::Result<Rich> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
    let document = PdfDocument::LoadFromFileAsync(&file)?.join()?;
    let pages = document.PageCount()?;
    let number = page.min(pages.saturating_sub(1));
    let page = document.GetPage(number)?;
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
    let size = u32::try_from(stream.Size()?).map_err(|_| windows::core::Error::empty())?;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut png = vec![0u8; size as usize];
    reader.ReadBytes(&mut png)?;
    Ok(Rich {
        picture: Some((PictureFormat::Png, png)),
        text: None,
        caption: if pages == 1 {
            "1 page".into()
        } else {
            format!("Page {} of {pages}", number + 1)
        },
        pages,
    })
}

/// The frame or cover the system has for a media file, and its length and size.
/// Each part is optional: a file with neither still previews as its icon.
fn media(path: &Path, side: u32) -> Rich {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let Ok(item) = (unsafe { SHCreateItemFromParsingName::<_, _, IShellItem2>(PCWSTR(wide.as_ptr()), None) }) else {
        return Rich::default();
    };
    // SAFETY: plain property reads on a live shell item.
    let (ticks, width, height) = unsafe {
        (
            item.GetUInt64(&DURATION).unwrap_or(0),
            item.GetUInt32(&FRAME_WIDTH).unwrap_or(0),
            item.GetUInt32(&FRAME_HEIGHT).unwrap_or(0),
        )
    };
    let mut parts = Vec::new();
    if ticks > 0 {
        parts.push(clock(ticks / 10_000_000));
    }
    if width > 0 && height > 0 {
        parts.push(format!("{width} \u{00D7} {height}"));
    }
    let side = side.min(i32::MAX as u32) as i32;
    let picture = item.cast::<IShellItemImageFactory>().ok().and_then(|factory| {
        // SAFETY: the bitmap returned is ours; `bitmap_file` copies it and it is deleted right after.
        unsafe {
            let bitmap = factory
                .GetImage(SIZE { cx: side, cy: side }, SIIGBF_THUMBNAILONLY)
                .ok()?;
            let file = bitmap_file(bitmap);
            let _ = DeleteObject(bitmap.into());
            file
        }
    });
    Rich {
        picture: picture.map(|bmp| (PictureFormat::Bmp, bmp)),
        text: None,
        caption: parts.join("  \u{00B7}  "),
        pages: 0,
    }
}

/// `75` → `1:15`, `3725` → `1:02:05`.
fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Largest frame copied, per side.
const MAX_SIDE: i32 = 4096;

/// Copies a GDI bitmap into the bytes of a 24-bit `.bmp` file.
///
/// # Safety
/// `bitmap` must be a valid bitmap handle owned by the caller.
unsafe fn bitmap_file(bitmap: HBITMAP) -> Option<Vec<u8>> {
    const HEADERS: usize = 14 + size_of::<BITMAPINFOHEADER>();
    // SAFETY: `bitmap` is valid per the contract; every buffer is a local sized for its call, and the
    // screen DC is released before returning.
    unsafe {
        let mut shape = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut shape).cast())) == 0 {
            return None;
        }
        let (width, height) = (shape.bmWidth, shape.bmHeight.abs());
        if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
            return None;
        }
        // Rows are padded to four bytes, bottom row first: exactly what the file format stores.
        let row = (width as usize * 3).next_multiple_of(4);
        let pixels = row * height as usize;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: height,
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB.0,
                biSizeImage: pixels as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut file = vec![0u8; HEADERS + pixels];
        let dc = GetDC(None);
        let rows = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(file[HEADERS..].as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        if rows != height {
            return None;
        }
        file[0..2].copy_from_slice(b"BM");
        file[2..6].copy_from_slice(&((HEADERS + pixels) as u32).to_le_bytes());
        file[10..14].copy_from_slice(&(HEADERS as u32).to_le_bytes());
        let header = &info.bmiHeader;
        file[14..18].copy_from_slice(&header.biSize.to_le_bytes());
        file[18..22].copy_from_slice(&width.to_le_bytes());
        file[22..26].copy_from_slice(&height.to_le_bytes());
        file[26..28].copy_from_slice(&1u16.to_le_bytes());
        file[28..30].copy_from_slice(&24u16.to_le_bytes());
        file[34..38].copy_from_slice(&(pixels as u32).to_le_bytes());
        Some(file)
    }
}

/// Pulls one part out of a zipped document with the system's `tar.exe` and keeps its text.
fn office_text(path: &Path, part: &str, max_chars: usize) -> Result<Rich, String> {
    let text = office_plain(path, part, max_chars).ok_or("No text to preview in this document")?;
    Ok(Rich {
        picture: None,
        text: Some(text),
        caption: "Text only".into(),
        pages: 0,
    })
}

/// The text of one part of a zipped document, or `None` when there is none.
pub fn office_plain(path: &Path, part: &str, max_chars: usize) -> Option<String> {
    let output = Command::new(crate::archive::system_tool("tar.exe"))
        .arg("-x")
        .arg("-O")
        .arg("-f")
        .arg(path)
        .arg(part)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = xml_text(&String::from_utf8_lossy(&output.stdout), max_chars);
    (!text.is_empty()).then_some(text)
}

/// The text of a document, for searching: Office files through their XML, PDFs through the
/// text filter Windows has installed for them (none installed: `None`). Never for cloud placeholders.
pub fn document_text(path: &Path, max_chars: usize) -> Option<String> {
    let ext = path.extension()?.to_string_lossy().into_owned();
    match kind_of(&ext)? {
        Kind::Office(part) => office_plain(path, part, max_chars),
        Kind::Pdf => on_com_thread(|| Ok(filter_text(path, max_chars))).ok().flatten(),
        Kind::Filtered => on_single_thread(|| filter_text(path, max_chars)),
        Kind::Media => None,
    }
}

/// A default string value under HKEY_CLASSES_ROOT.
fn class_string(key: &str) -> Option<Vec<u16>> {
    use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
    let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let mut buffer = [0u16; 128];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: the key is NUL-terminated; the buffer is `bytes` bytes and writable.
    let code = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            PCWSTR(key.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    let len = buffer.iter().position(|unit| *unit == 0)?;
    (code.0 == 0 && len > 0).then(|| buffer[..=len].to_vec())
}

/// The text filter registered for this file's type, created directly and given the file as a stream.
fn stream_filter(path: &Path, wide: &[u16]) -> Option<windows::Win32::Storage::IndexServer::IFilter> {
    use windows::Win32::Storage::IndexServer::IFilter;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CLSIDFromString, CoCreateInstance};
    use windows::Win32::UI::Shell::PropertiesSystem::IInitializeWithStream;
    use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
    const FILTER_SLOT: &str = "{89BCB740-6119-101A-BCB7-00DD010655AF}";
    let ext = path.extension()?.to_string_lossy().into_owned();
    let handler = String::from_utf16_lossy(&class_string(&format!(".{ext}\\PersistentHandler"))?);
    let handler = handler.trim_end_matches('\0');
    let class = class_string(&format!("CLSID\\{handler}\\PersistentAddinsRegistered\\{FILTER_SLOT}"))?;
    // SAFETY: the strings are NUL-terminated; the stream is opened read-only (mode 0) and the
    // filter keeps its own reference to it.
    unsafe {
        let class = CLSIDFromString(PCWSTR(class.as_ptr())).ok()?;
        let filter: IFilter = CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = SHCreateStreamOnFileEx(PCWSTR(wide.as_ptr()), 0, 0, false, None).ok()?;
        filter
            .cast::<IInitializeWithStream>()
            .ok()?
            .Initialize(&stream, 0)
            .ok()?;
        Some(filter)
    }
}

/// Reads a file's text through its registered `IFilter`, as Windows Search does.
fn filter_text(path: &Path, max_chars: usize) -> Option<String> {
    use windows::Win32::Storage::IndexServer::{
        CHUNK_TEXT, FILTER_E_NO_MORE_TEXT, FILTER_S_LAST_TEXT, IFilter, LoadIFilter, STAT_CHUNK,
    };
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::core::{IUnknown, PWSTR};
    // Paragraphs, line breaks, hyphens and spaces in a plain form, and the text that an indexer
    // would be given: some filters hand out nothing unless that last one is asked for.
    const INIT_FLAGS: u32 = 1 | 2 | 4 | 8 | 16;
    const NAMED_BY_STRING: u32 = 0; // PRSPEC_LPWSTR: the chunk's property name is ours to free.
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut raw = std::ptr::null_mut();
    // SAFETY: `wide` is NUL-terminated; on success `raw` is an owned interface pointer, taken over once.
    let loaded = unsafe {
        match LoadIFilter(PCWSTR(wide.as_ptr()), None::<&IUnknown>, &mut raw) {
            Ok(()) if !raw.is_null() => IUnknown::from_raw(raw).cast::<IFilter>().ok(),
            _ => None,
        }
    };
    // Newer filters (the PDF one in Windows) only load from a stream.
    let filter = loaded.or_else(|| stream_filter(path, &wide))?;
    let mut flags = 0u32;
    // SAFETY: no attributes are asked for; `flags` is a valid out-pointer.
    if unsafe { filter.Init(INIT_FLAGS, &[], &mut flags) } < 0 {
        return None;
    }
    let mut text = String::new();
    let mut buffer = vec![0u16; 8192];
    'chunks: loop {
        let mut chunk = STAT_CHUNK::default();
        // SAFETY: `chunk` is a valid out-structure.
        if unsafe { filter.GetChunk(&mut chunk) } != 0 {
            break; // End of the document, or a part the filter cannot read.
        }
        // SAFETY: when the property is named by string, the filter allocated that string for us.
        unsafe {
            if chunk.attribute.psProperty.ulKind.0 == NAMED_BY_STRING {
                CoTaskMemFree(Some(chunk.attribute.psProperty.Anonymous.lpwstr.0 as *const _));
            }
        }
        if chunk.flags.0 & CHUNK_TEXT.0 == 0 {
            continue;
        }
        loop {
            let mut count = buffer.len() as u32;
            // SAFETY: the buffer holds `count` characters; the filter writes at most that many.
            let code = unsafe { filter.GetText(&mut count, PWSTR(buffer.as_mut_ptr())) };
            if code < 0 || code == FILTER_E_NO_MORE_TEXT.0 {
                break;
            }
            text.push_str(&String::from_utf16_lossy(&buffer[..(count as usize).min(buffer.len())]));
            if text.len() >= max_chars.saturating_mul(4) {
                break 'chunks;
            }
            if code == FILTER_S_LAST_TEXT.0 {
                break;
            }
        }
        text.push('\n');
    }
    // Older filters end paragraphs with a bare carriage return.
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text: String = text.chars().take(max_chars).collect();
    (!text.trim().is_empty()).then_some(text)
}

/// The readable text of a document's XML: tags dropped, paragraphs on their own lines.
pub fn xml_text(xml: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut rest = xml;
    // No blank runs: one line break between paragraphs, one space between words.
    fn push(out: &mut String, count: &mut usize, text: &str) {
        for c in text.chars() {
            let last = out.chars().next_back();
            if (c == '\n' && matches!(last, None | Some('\n'))) || (c == ' ' && matches!(last, None | Some(' ' | '\n')))
            {
                continue;
            }
            out.push(c);
            *count += 1;
        }
    }
    while count < max_chars && !rest.is_empty() {
        let Some(open) = rest.find('<') else {
            push(&mut out, &mut count, &unescape(rest));
            break;
        };
        push(&mut out, &mut count, &unescape(&rest[..open]));
        let Some(close) = rest[open..].find('>') else { break };
        let tag = &rest[open + 1..open + close];
        // End of a paragraph, a table row, a shared string or a slide; or a line break.
        let name = tag.trim_start_matches('/').split([' ', '/']).next().unwrap_or("");
        let local = name.rsplit(':').next().unwrap_or("");
        if (tag.starts_with('/') && matches!(local, "p" | "si" | "tr" | "sld" | "h")) || matches!(local, "br" | "cr") {
            push(&mut out, &mut count, "\n");
        } else if matches!(local, "tab") || (tag.starts_with('/') && local == "tc") {
            push(&mut out, &mut count, " ");
        }
        rest = &rest[open + close + 1..];
    }
    let mut text: String = out.trim().chars().take(max_chars).collect();
    if count >= max_chars {
        text.push('\u{2026}');
    }
    text
}

fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.replace(['\r', '\n', '\t'], "");
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|&end| end <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let name = &tail[1..end];
        let known = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name
                .strip_prefix("#x")
                .map(|hex| u32::from_str_radix(hex, 16))
                .or_else(|| name.strip_prefix('#').map(str::parse))
                .and_then(Result::ok)
                .and_then(char::from_u32),
        };
        match known {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out.replace(['\r', '\n', '\t'], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        picture_px: 200,
        max_file_bytes: 1024 * 1024,
        text_chars: 200,
    };

    #[test]
    fn xml_becomes_lines_of_text() {
        let xml = "<w:document><w:body>\r\n<w:p><w:r><w:t>Hello &amp; welcome</w:t></w:r><w:r><w:tab/><w:t>all</w:t></w:r></w:p>\
                   <w:p/><w:p><w:r><w:t xml:space=\"preserve\">Second &#233;t&#xE9; </w:t><w:br/><w:t>line &lt;3</w:t></w:r></w:p></w:body></w:document>";
        assert_eq!(
            xml_text(xml, 200),
            "Hello & welcome all\nSecond \u{e9}t\u{e9} \nline <3"
        );
        assert_eq!(xml_text(xml, 5), "Hello\u{2026}");
        assert_eq!(xml_text("<a><b/></a>", 10), "");
        assert_eq!(kind_of("PDF"), Some(Kind::Pdf));
        assert_eq!(kind_of("txt"), None);
        assert_eq!(clock(75), "1:15");
        assert_eq!(clock(3725), "1:02:05");
    }

    #[test]
    fn reads_the_text_of_a_zipped_document() {
        let tmp = tempfile::tempdir().unwrap();
        let parts = tmp.path().join("parts");
        std::fs::create_dir_all(parts.join("word")).unwrap();
        std::fs::write(
            parts.join("word").join("document.xml"),
            "<w:document><w:p><w:t>First paragraph</w:t></w:p><w:p><w:t>Second</w:t></w:p></w:document>",
        )
        .unwrap();
        let docx = tmp.path().join("letter.docx");
        // Zip the part the way Word stores it, with the system's own tar.
        let made = Command::new(crate::archive::system_tool("tar.exe"))
            .args(["-a", "-c", "--format", "zip", "-f"])
            .arg(&docx)
            .arg("-C")
            .arg(&parts)
            .arg("word/document.xml")
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        assert!(made.success());
        let kind = kind_of("docx").unwrap();
        let rich = load(&docx, kind, LIMITS).unwrap();
        assert_eq!(rich.text.as_deref(), Some("First paragraph\nSecond"));
        assert!(rich.picture.is_none());
        // A document without that part, and a file that is not there.
        assert!(load(&docx, Kind::Office("xl/sharedStrings.xml"), LIMITS).is_err());
        assert!(load(&tmp.path().join("missing.docx"), kind, LIMITS).is_err());
        let small = Limits {
            max_file_bytes: 10,
            ..LIMITS
        };
        assert_eq!(load(&docx, kind, small), Err("Too large to preview".into()));
    }

    #[test]
    fn draws_the_first_page_of_a_pdf() {
        // A one-page PDF written by hand: no text, just a page 200 x 100 points.
        let mut pdf = String::from("%PDF-1.4\n");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >>",
        ];
        let mut offsets = Vec::new();
        for (ix, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.push_str(&format!("{} 0 obj\n{body}\nendobj\n", ix + 1));
        }
        let xref = pdf.len();
        pdf.push_str("xref\n0 4\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.push_str(&format!("{offset:010} 00000 n \n"));
        }
        pdf.push_str(&format!(
            "trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
        ));
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("page.pdf");
        std::fs::write(&path, pdf).unwrap();

        let rich = load(&path, Kind::Pdf, LIMITS).unwrap();
        assert_eq!(rich.caption, "1 page");
        let (format, bytes) = rich.picture.unwrap();
        assert_eq!(format, PictureFormat::Png);
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        // The PNG header carries the size: as wide as asked, half as tall.
        assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), 200);
        assert_eq!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()), 100);

        let broken = tmp.path().join("broken.pdf");
        std::fs::write(&broken, "not a pdf").unwrap();
        assert!(load(&broken, Kind::Pdf, LIMITS).is_err());
    }
}
