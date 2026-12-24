//! A file's own details (title, tags, comment, rating), read and written through the shell's
//! property system. Only file types with a writable property handler can hold them
//! (JPEG, MP3, MP4, modern Office documents and similar); for the rest writing is refused.
//!
//! Everything here blocks and uses COM: call it from a background thread.
//! A cloud placeholder is never opened: that would download it.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::StructuredStorage::{
    InitPropVariantFromStringVector, PROPVARIANT, PropVariantToUInt32WithDefault,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx};
use windows::Win32::UI::Shell::PropertiesSystem::{
    GETPROPERTYSTOREFLAGS, GPS_DEFAULT, GPS_READWRITE, IPropertyStore, PDFF_DEFAULT, PSFormatForDisplayAlloc,
    SHGetPropertyStoreFromParsingName,
};
use windows::core::{GUID, PCWSTR};

const RECALL_FLAGS: u32 = 0x0040_0000 | 0x0004_0000 | 0x0000_1000; // recall on data access, recall on open, offline
const SUMMARY: GUID = GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9);
const MEDIA: GUID = GUID::from_u128(0x64440492_4c8b_11d1_8b70_080036b11a03);
const RATING: PROPERTYKEY = PROPERTYKEY { fmtid: MEDIA, pid: 9 };
/// What Windows stores for one to five stars.
const STARS: [u32; 6] = [0, 1, 25, 50, 75, 99];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Title,
    /// Several values, written here separated by semicolons.
    Tags,
    Comment,
}

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Field::Title => "Title",
            Field::Tags => "Tags",
            Field::Comment => "Comment",
        }
    }

    fn key(self) -> PROPERTYKEY {
        let pid = match self {
            Field::Title => 2,
            Field::Tags => 5,
            Field::Comment => 6,
        };
        PROPERTYKEY { fmtid: SUMMARY, pid }
    }
}

/// Opens the file's property store, runs `work`, and tidies COM up on this thread.
fn with_store<T>(
    path: &Path,
    flags: GETPROPERTYSTOREFLAGS,
    work: impl FnOnce(&IPropertyStore) -> windows::core::Result<T>,
) -> Result<T, String> {
    let meta = std::fs::metadata(path).map_err(|_| "Can\u{2019}t read this file".to_string())?;
    if meta.is_dir() {
        return Err("Folders have no details to edit".into());
    }
    if meta.file_attributes() & RECALL_FLAGS != 0 {
        return Err("Online-only file: download it first".into());
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: COM is initialised and uninitialised on this thread only; `wide` is NUL-terminated
    // and outlives the call; the store is released before COM is torn down.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result =
            SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(PCWSTR(wide.as_ptr()), None::<&IBindCtx>, flags)
                .and_then(|store| work(&store));
        if init.is_ok() {
            CoUninitialize();
        }
        result.map_err(|_| {
            if flags == GPS_READWRITE {
                "This file can\u{2019}t hold that detail (its type doesn\u{2019}t store it, or it is in use)"
                    .to_string()
            } else {
                "Can\u{2019}t read this file\u{2019}s details".to_string()
            }
        })
    }
}

/// The value of one detail; empty when it is not set. Tags come back separated by "; ".
pub fn read(path: &Path, field: Field) -> Result<String, String> {
    with_store(path, GPS_DEFAULT, |store| {
        // SAFETY: a plain read on a live store; the value frees itself when dropped.
        let value = unsafe { store.GetValue(&field.key())? };
        Ok(value.to_string())
    })
}

/// One to five stars, or 0 for none.
pub fn rating(path: &Path) -> Result<u8, String> {
    with_store(path, GPS_DEFAULT, |store| {
        // SAFETY: a plain read on a live store; the value frees itself when dropped.
        let raw = unsafe { PropVariantToUInt32WithDefault(&store.GetValue(&RATING)?, 0) };
        Ok(STARS.iter().rposition(|least| raw >= *least).unwrap_or(0) as u8)
    })
}

/// How many values [`extras`] reads for a file.
pub const EXTRAS: usize = 7;
/// Dimensions, Authors, Title, Album, Length, Date taken, Camera model: any may be empty.
pub type Extras = [String; EXTRAS];

/// What the columns that are read from each file show: `["1920 \u{00D7} 1080", "A. Writer", ...]`.
/// Pictures and videos have dimensions; documents and music have authors and titles; music has an
/// album; music and video a length; photos the date taken and the camera.
pub fn extras(path: &Path) -> Extras {
    const IMAGE: GUID = GUID::from_u128(0x6444048f_4c8b_11d1_8b70_080036b11a03);
    const VIDEO: GUID = GUID::from_u128(0x64440491_4c8b_11d1_8b70_080036b11a03);
    const AUDIO: GUID = GUID::from_u128(0x64440490_4c8b_11d1_8b70_080036b11a03);
    const MUSIC: GUID = GUID::from_u128(0x56a3372e_ce9c_11d2_9f0e_006097c686f6);
    const PHOTO: GUID = GUID::from_u128(0x14b81da1_0135_4d31_96d9_6cbfc9671a99);
    const AUTHOR: PROPERTYKEY = PROPERTYKEY { fmtid: SUMMARY, pid: 4 };
    // Shown the way Windows shows them: title, album, length, date taken, camera model.
    const SHOWN: [PROPERTYKEY; 5] = [
        PROPERTYKEY { fmtid: SUMMARY, pid: 2 },
        PROPERTYKEY { fmtid: MUSIC, pid: 4 },
        PROPERTYKEY { fmtid: AUDIO, pid: 3 },
        PROPERTYKEY {
            fmtid: PHOTO,
            pid: 36867,
        },
        PROPERTYKEY { fmtid: PHOTO, pid: 272 },
    ];
    with_store(path, GPS_DEFAULT, |store| {
        let number = |fmtid: GUID, pid: u32| {
            // SAFETY: a plain read on a live store; the value frees itself when dropped.
            unsafe {
                store
                    .GetValue(&PROPERTYKEY { fmtid, pid })
                    .map(|value| PropVariantToUInt32WithDefault(&value, 0))
                    .unwrap_or(0)
            }
        };
        let size = match (number(IMAGE, 3), number(IMAGE, 4)) {
            (0, _) | (_, 0) => (number(VIDEO, 3), number(VIDEO, 4)),
            found => found,
        };
        let dimensions = match size {
            (0, _) | (_, 0) => String::new(),
            (width, height) => format!("{width} \u{00D7} {height}"),
        };
        // SAFETY: as above.
        let author = unsafe { store.GetValue(&AUTHOR) }
            .map(|value| value.to_string())
            .unwrap_or_default();
        let shown = |key: &PROPERTYKEY| {
            // SAFETY: the value is live for the call; the returned string is copied, then freed
            // with the allocator the property system used for it.
            unsafe {
                let Ok(value) = store.GetValue(key) else {
                    return String::new();
                };
                if value.is_empty() {
                    return String::new();
                }
                let Ok(text) = PSFormatForDisplayAlloc(key, &value, PDFF_DEFAULT) else {
                    return String::new();
                };
                let copy = text.to_string().unwrap_or_default();
                CoTaskMemFree(Some(text.0.cast()));
                // Windows wraps dates in invisible direction marks.
                copy.chars().filter(|c| !matches!(c, '\u{200E}' | '\u{200F}')).collect()
            }
        };
        let [title, album, length, taken, camera] = SHOWN.each_ref().map(shown);
        Ok([dimensions, author, title, album, length, taken, camera])
    })
    .unwrap_or_default()
}

/// Sets one detail; empty text removes it. Tags are split at semicolons and commas.
pub fn write(path: &Path, field: Field, text: &str) -> Result<(), String> {
    let text = text.trim();
    let parts: Vec<Vec<u16>> = text
        .split([';', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| part.encode_utf16().chain(Some(0)).collect())
        .collect();
    with_store(path, GPS_READWRITE, |store| {
        let value = if text.is_empty() || (field == Field::Tags && parts.is_empty()) {
            PROPVARIANT::default()
        } else if field == Field::Tags {
            let pointers: Vec<PCWSTR> = parts.iter().map(|part| PCWSTR(part.as_ptr())).collect();
            // SAFETY: every pointer is to a NUL-terminated string that outlives the call.
            unsafe { InitPropVariantFromStringVector(Some(&pointers))? }
        } else {
            PROPVARIANT::from(text)
        };
        // SAFETY: the key and value are valid for the calls; Commit writes the file once.
        unsafe {
            store.SetValue(&field.key(), &value)?;
            store.Commit()
        }
    })
}

/// Sets the star rating; 0 removes it.
pub fn rate(path: &Path, stars: u8) -> Result<(), String> {
    let stars = usize::from(stars.min(5));
    with_store(path, GPS_READWRITE, |store| {
        let value = if stars == 0 {
            PROPVARIANT::default()
        } else {
            PROPVARIANT::from(STARS[stars])
        };
        // SAFETY: the key and value are valid for the calls; Commit writes the file once.
        unsafe {
            store.SetValue(&RATING, &value)?;
            store.Commit()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_text_file_is_refused_and_left_alone() {
        let temp = tempfile::TempDir::new().unwrap();
        let file = temp.path().join("note.txt");
        assert!(file.starts_with(temp.path()));
        std::fs::write(&file, b"unchanged").unwrap();
        assert!(write(&file, Field::Title, "A title").is_err());
        assert!(rate(&file, 4).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"unchanged");
        assert!(write(temp.path(), Field::Title, "x").is_err());
    }
}
