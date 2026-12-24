//! Asks Windows to show a file in its folder, the way different callers do, to
//! find out which conditions the folder window must cope with.
//! `reveal_probe <file> [plain|ole1|mta|anon|nopump]`. Read-only: it changes nothing.

use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::Instant;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoInitializeEx, CoInitializeSecurity,
    EOAC_NONE, RPC_C_AUTHN_LEVEL_NONE, RPC_C_IMP_LEVEL_ANONYMOUS,
};
use windows::Win32::UI::Shell::{ILFree, SHOpenFolderAndSelectItems, SHParseDisplayName};
use windows::core::PCWSTR;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(file) = args.next().map(PathBuf::from) else {
        return eprintln!("usage: reveal_probe <file> [plain|ole1|mta|anon]");
    };
    let mode = args
        .next()
        .map(|m| m.to_string_lossy().into_owned())
        .unwrap_or("plain".into());
    let shown = mode.clone();
    // Browsers make the call on a worker thread, not the first one.
    let result = std::thread::spawn(move || {
        let wide = |p: &std::path::Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
        // SAFETY: COM is initialised on this thread first; every pointer passed is a
        // valid null-terminated string or an item list that outlives its call.
        unsafe {
            let flags = match mode.as_str() {
                "mta" => COINIT_MULTITHREADED,
                "plain" | "slash" => COINIT_APARTMENTTHREADED,
                _ => COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
            };
            let init = CoInitializeEx(None, flags);
            let security = (mode == "anon").then(|| {
                CoInitializeSecurity(
                    None,
                    -1,
                    None,
                    None,
                    RPC_C_AUTHN_LEVEL_NONE,
                    RPC_C_IMP_LEVEL_ANONYMOUS,
                    None,
                    EOAC_NONE,
                    None,
                )
            });
            let (mut item, mut folder) = (std::ptr::null_mut(), std::ptr::null_mut());
            let file_w = wide(&file);
            // Chromium asks for the folder with a trailing separator.
            let mut dir = file.parent().unwrap_or(&file).as_os_str().to_os_string();
            if mode == "slash" || mode == "chromium" {
                dir.push("\\");
            }
            let dir_w = wide(std::path::Path::new(&dir));
            let parsed = if mode == "chromium" {
                // Exactly what Chromium does: parse both through the desktop folder.
                windows::Win32::UI::Shell::SHGetDesktopFolder().and_then(|desktop| {
                    let none = None::<&windows::Win32::System::Com::IBindCtx>;
                    desktop
                        .ParseDisplayName(
                            Default::default(),
                            none,
                            PCWSTR(dir_w.as_ptr()),
                            None,
                            &mut folder,
                            std::ptr::null_mut(),
                        )
                        .and(desktop.ParseDisplayName(
                            Default::default(),
                            none,
                            PCWSTR(file_w.as_ptr()),
                            None,
                            &mut item,
                            std::ptr::null_mut(),
                        ))
                })
            } else {
                SHParseDisplayName(PCWSTR(file_w.as_ptr()), None, &mut item, 0, None).and(SHParseDisplayName(
                    PCWSTR(dir_w.as_ptr()),
                    None,
                    &mut folder,
                    0,
                    None,
                ))
            };
            let started = Instant::now();
            let selected = SHOpenFolderAndSelectItems(folder, Some(&[item.cast_const()]), 0);
            let took = started.elapsed().as_millis();
            ILFree(Some(item));
            ILFree(Some(folder));
            format!("init={init:?} security={security:?} parse={parsed:?} select={selected:?} in {took} ms")
        }
    })
    .join();
    println!("mode={shown} {}", result.unwrap_or_else(|_| "the call panicked".into()));
}
