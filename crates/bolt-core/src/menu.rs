//! The native shell context menu for files and folders: the same menu
//! Explorer shows, including entries added by other apps.
//!
//! The menu runs on its own STA thread with its own hidden owner window, so
//! the UI thread never waits on shell extensions.

use std::cell::RefCell;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, DIB_RGB_COLORS, GetDC, GetDIBits, GetObjectW,
    HBITMAP, ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CMF_CANRENAME, CMF_EXTENDEDVERBS, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
    GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, ILFindLastID, ILFree, IShellFolder, SHBindToParent,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, EnumThreadWindows,
    GetMenuItemCount, GetMenuItemInfoW, HMENU, IsWindowVisible, MENUITEMINFOW, MFS_DISABLED, MFT_SEPARATOR,
    MIIM_BITMAP, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, MSG, PM_REMOVE, PeekMessageW,
    RegisterClassExW, SW_SHOWNORMAL, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR,
    WNDCLASSEXW,
};
use windows::core::{BOOL, Interface, PCSTR, PCWSTR, PSTR, PWSTR, w};

#[derive(Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    /// Closed without choosing anything.
    Dismissed,
    /// A command ran (the shell did the work).
    Invoked,
    /// "Rename" was chosen: the shell has no view to rename in, so the app does it.
    Rename,
    Failed(String),
}

const FIRST_CMD: u32 = 1;
const LAST_CMD: u32 = 0x7FFF;
const CMIC_MASK_UNICODE: u32 = 0x4000;
const CLASS: PCWSTR = w!("RustyFilesMenuOwner");

thread_local! {
    /// The menu being shown on this thread, for owner-drawn and submenu messages.
    static ACTIVE: RefCell<(Option<IContextMenu3>, Option<IContextMenu2>)> = const { RefCell::new((None, None)) };
}

/// Shows the menu for `paths` (all in one folder) at a point given in the
/// owner window's client pixels. Returns at once; `on_done` runs on the menu
/// thread when the menu has closed and any chosen command has finished.
pub fn show(
    owner: isize,
    paths: Vec<PathBuf>,
    client_x: i32,
    client_y: i32,
    extended: bool,
    dark: bool,
    on_done: impl FnOnce(MenuOutcome) + Send + 'static,
) {
    let spawned = std::thread::Builder::new().name("shell-menu".into()).spawn(move || {
        // SAFETY: COM is initialised and uninitialised on this thread, around
        // every COM object `run` creates.
        let outcome = unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            set_menu_theme(dark);
            let outcome = run(owner, &paths, client_x, client_y, extended)
                .unwrap_or_else(|e| MenuOutcome::Failed(e.message().trim().to_string()));
            if init.is_ok() {
                CoUninitialize();
            }
            outcome
        };
        on_done(outcome);
    });
    drop(spawned);
}

/// Item ID lists from the shell, freed on drop.
struct Pidls(Vec<*mut ITEMIDLIST>);

impl Drop for Pidls {
    fn drop(&mut self) {
        for &pidl in &self.0 {
            // SAFETY: each pointer came from SHParseDisplayName and is freed once.
            unsafe { ILFree(Some(pidl)) };
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        let handled = ACTIVE.with(|active| {
            let active = active.borrow();
            // SAFETY: forwards the menu message to the menu's own handler on its thread.
            unsafe {
                if let Some(cm3) = &active.0 {
                    let mut result = LRESULT(0);
                    return cm3
                        .HandleMenuMsg2(msg, wparam, lparam, Some(&mut result))
                        .ok()
                        .map(|()| result);
                }
                if let Some(cm2) = &active.1 {
                    return cm2.HandleMenuMsg(msg, wparam, lparam).ok().map(|()| LRESULT(0));
                }
            }
            None
        });
        if let Some(result) = handled {
            return result;
        }
    }
    // SAFETY: default handling for a window this thread owns.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn count_visible(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the address of the counter owned by `pump`, alive for the whole enumeration.
    unsafe {
        if IsWindowVisible(hwnd).as_bool() {
            *(lparam.0 as *mut u32) += 1;
        }
    }
    BOOL(1)
}

/// Keeps this thread's windows alive: some commands (Properties, Open with)
/// show a dialog on the calling thread and need its messages pumped.
unsafe fn pump() {
    let started = Instant::now();
    loop {
        let mut msg = MSG::default();
        // SAFETY: standard message pump for windows owned by this thread.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let mut visible = 0u32;
            let _ = EnumThreadWindows(
                GetCurrentThreadId(),
                Some(count_visible),
                LPARAM(&raw mut visible as isize),
            );
            if visible == 0 && started.elapsed() > Duration::from_millis(400) {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

unsafe fn run(owner: isize, paths: &[PathBuf], x: i32, y: i32, extended: bool) -> windows::core::Result<MenuOutcome> {
    if paths.is_empty() {
        return Ok(MenuOutcome::Dismissed);
    }
    // SAFETY: every pointer passed below is valid for its call: wide strings
    // are null-terminated locals, PIDLs live in `pidls` until the end, and
    // windows and menus are created and destroyed on this thread.
    unsafe {
        let mut pidls = Pidls(Vec::with_capacity(paths.len()));
        for path in paths {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut pidl = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)?;
            pidls.0.push(pidl);
        }
        let folder: IShellFolder = SHBindToParent(pidls.0[0], None)?;
        let children: Vec<*const ITEMIDLIST> = pidls.0.iter().map(|&p| ILFindLastID(p) as *const _).collect();
        let owner = HWND(owner as *mut _);
        let menu_source: IContextMenu = folder.GetUIObjectOf(owner, &children, None)?;

        let menu = CreatePopupMenu()?;
        let flags = CMF_NORMAL | CMF_CANRENAME | if extended { CMF_EXTENDEDVERBS } else { 0 };
        menu_source.QueryContextMenu(menu, 0, FIRST_CMD, LAST_CMD, flags).ok()?;

        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: module.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class); // Fails harmlessly when already registered.
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;

        ACTIVE.with(|a| *a.borrow_mut() = (menu_source.cast().ok(), menu_source.cast().ok()));
        let mut at = POINT { x, y };
        let _ = ClientToScreen(owner, &mut at);
        // A popup only closes on an outside click if its owner is the foreground window.
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, at.x, at.y, hwnd, None).0 as u32;

        let mut outcome = MenuOutcome::Dismissed;
        if chosen >= FIRST_CMD {
            let id = (chosen - FIRST_CMD) as usize;
            let mut verb = [0u16; 64];
            let has_verb =
                menu_source.GetCommandString(id, GCS_VERBW, None, PSTR(verb.as_mut_ptr().cast()), verb.len() as u32);
            let verb = String::from_utf16_lossy(&verb[..verb.iter().position(|&c| c == 0).unwrap_or(0)]);
            if has_verb.is_ok() && verb.eq_ignore_ascii_case("rename") {
                outcome = MenuOutcome::Rename;
            } else {
                let info = CMINVOKECOMMANDINFOEX {
                    cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: CMIC_MASK_PTINVOKE | CMIC_MASK_UNICODE,
                    hwnd: owner,
                    // Integer command ids are passed in place of the verb strings.
                    lpVerb: PCSTR(id as *const u8),
                    lpVerbW: PCWSTR(id as *const u16),
                    nShow: SW_SHOWNORMAL.0,
                    ptInvoke: at,
                    ..Default::default()
                };
                outcome = match menu_source.InvokeCommand((&raw const info).cast::<CMINVOKECOMMANDINFO>()) {
                    Ok(()) => MenuOutcome::Invoked,
                    // The user backing out of a command's own prompt is not a failure.
                    Err(e) if e.code().0 as u32 == 0x8007_04C7 => MenuOutcome::Dismissed,
                    Err(e) => MenuOutcome::Failed(e.message().trim().to_string()),
                };
                pump();
            }
        }
        ACTIVE.with(|a| *a.borrow_mut() = (None, None));
        let _ = DestroyMenu(menu);
        let _ = DestroyWindow(hwnd);
        Ok(outcome)
    }
}

/// Makes classic popup menus follow the app's theme.
///
/// Windows has no documented switch for this. Like many apps, this uses two
/// long-stable exports of uxtheme.dll that only have ordinals:
/// `SetPreferredAppMode` (135) and `FlushMenuThemes` (136), present since
/// Windows 10 1903. If they are missing the menu simply stays light.
unsafe fn set_menu_theme(dark: bool) {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    const FORCE_DARK: i32 = 2;
    const FORCE_LIGHT: i32 = 3;
    // SAFETY: the library is loaded from System32 only; the two ordinals have
    // had these signatures in every Windows build since 1903.
    unsafe {
        let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else {
            return;
        };
        if let Some(set_mode) = GetProcAddress(uxtheme, PCSTR(135 as *const u8)) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            set_mode(if dark { FORCE_DARK } else { FORCE_LIGHT });
        }
        if let Some(flush) = GetProcAddress(uxtheme, PCSTR(136 as *const u8)) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    }
}

// ---- Entries for an app-drawn menu ------------------------------------------

/// The small picture an app put next to its menu entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellIcon {
    pub width: u32,
    pub height: u32,
    /// Four bytes per pixel (blue, green, red, alpha), top row first, alpha not premultiplied.
    pub bgra: Vec<u8>,
}

/// Largest menu picture read; anything bigger is not an icon.
const MAX_ICON_SIDE: i32 = 64;

/// Copies a menu item's bitmap out of GDI. `None` for no bitmap, the system's
/// stock glyphs and bitmaps drawn by a callback.
unsafe fn read_bitmap(bitmap: HBITMAP) -> Option<ShellIcon> {
    if (-1..=11).contains(&(bitmap.0 as isize)) {
        return None;
    }
    // SAFETY: `bitmap` belongs to a live menu on this thread; every buffer is a
    // local sized for the call, and the screen DC is released before returning.
    unsafe {
        let mut shape = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut shape).cast())) == 0 {
            return None;
        }
        let (width, height) = (shape.bmWidth, shape.bmHeight.abs());
        if !(1..=MAX_ICON_SIDE).contains(&width) || !(1..=MAX_ICON_SIDE).contains(&height) {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // Top row first.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let dc = GetDC(None);
        let rows = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        if rows != height {
            return None;
        }
        straighten_alpha(&mut bgra);
        Some(ShellIcon {
            width: width as u32,
            height: height as u32,
            bgra,
        })
    }
}

/// Menu bitmaps carry premultiplied alpha, or none at all (every alpha byte zero).
fn straighten_alpha(bgra: &mut [u8]) {
    let opaque = bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for pixel in bgra.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        if opaque {
            pixel[3] = 255;
        } else if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

/// One entry of the shell's menu, for the app to draw in its own style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellItem {
    /// Command to pass back through the chooser; 0 for separators and submenus.
    pub id: u32,
    pub label: String,
    /// Canonical verb ("open", "copy", ...) when the entry has one.
    pub verb: String,
    pub separator: bool,
    pub disabled: bool,
    pub icon: Option<std::sync::Arc<ShellIcon>>,
    pub children: Vec<ShellItem>,
}

/// Menu text as shown: accelerator marks removed, shortcut column dropped.
fn clean_label(raw: &str) -> String {
    let raw = raw.split('\t').next().unwrap_or("");
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

unsafe fn read_items(menu: HMENU, source: &IContextMenu, depth: u32) -> Vec<ShellItem> {
    let mut items = Vec::new();
    // SAFETY: `menu` is a live menu owned by this thread; every buffer handed
    // to the API is a local that outlives the call.
    unsafe {
        for position in 0..GetMenuItemCount(Some(menu)).max(0) as u32 {
            let mut text = [0u16; 260];
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP | MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_STRING | MIIM_SUBMENU,
                dwTypeData: PWSTR(text.as_mut_ptr()),
                cch: text.len() as u32,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, position, true, &mut info).is_err() {
                continue;
            }
            if info.fType.0 & MFT_SEPARATOR.0 != 0 {
                items.push(ShellItem {
                    separator: true,
                    ..Default::default()
                });
                continue;
            }
            let label = clean_label(&String::from_utf16_lossy(&text[..(info.cch as usize).min(text.len())]));
            if label.is_empty() {
                continue; // Drawn by its extension with no text: nothing to show.
            }
            let mut item = ShellItem {
                label,
                disabled: info.fState.0 & MFS_DISABLED.0 != 0,
                icon: read_bitmap(info.hbmpItem).map(std::sync::Arc::new),
                ..Default::default()
            };
            if !info.hSubMenu.is_invalid() {
                if depth < 3 {
                    // Submenus such as "Send to" are filled in when first opened.
                    ACTIVE.with(|active| {
                        let active = active.borrow();
                        let (w, l) = (WPARAM(info.hSubMenu.0 as usize), LPARAM(position as isize));
                        if let Some(cm3) = &active.0 {
                            let _ = cm3.HandleMenuMsg2(WM_INITMENUPOPUP, w, l, None);
                        } else if let Some(cm2) = &active.1 {
                            let _ = cm2.HandleMenuMsg(WM_INITMENUPOPUP, w, l);
                        }
                    });
                    item.children = read_items(info.hSubMenu, source, depth + 1);
                }
                if item.children.iter().all(|c| c.separator) {
                    continue;
                }
            } else if (FIRST_CMD..=LAST_CMD).contains(&info.wID) {
                item.id = info.wID;
                let mut verb = [0u16; 64];
                let id = (info.wID - FIRST_CMD) as usize;
                if source
                    .GetCommandString(id, GCS_VERBW, None, PSTR(verb.as_mut_ptr().cast()), verb.len() as u32)
                    .is_ok()
                {
                    item.verb = String::from_utf16_lossy(&verb[..verb.iter().position(|&c| c == 0).unwrap_or(0)]);
                }
            } else {
                continue;
            }
            items.push(item);
        }
    }
    // No leading, trailing or doubled separators.
    items.dedup_by(|a, b| a.separator && b.separator);
    while items.first().is_some_and(|i| i.separator) {
        items.remove(0);
    }
    while items.last().is_some_and(|i| i.separator) {
        items.pop();
    }
    items
}

/// Reads the shell's menu entries for `paths` so the app can draw them itself.
///
/// `on_ready` receives the entries and a chooser: send an entry's `id` to run
/// it, or drop the chooser to cancel. `on_done` reports how it ended. Both run
/// on the menu thread, which stays alive until the choice is made.
pub fn query(
    owner: isize,
    paths: Vec<PathBuf>,
    extended: bool,
    on_ready: impl FnOnce(Vec<ShellItem>, std::sync::mpsc::Sender<u32>) + Send + 'static,
    on_done: impl FnOnce(MenuOutcome) + Send + 'static,
) {
    let spawned = std::thread::Builder::new().name("shell-menu".into()).spawn(move || {
        // SAFETY: COM is initialised and uninitialised on this thread, around
        // every COM object `query_on_thread` creates.
        let outcome = unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let outcome = query_on_thread(owner, &paths, extended, on_ready)
                .unwrap_or_else(|e| MenuOutcome::Failed(e.message().trim().to_string()));
            if init.is_ok() {
                CoUninitialize();
            }
            outcome
        };
        on_done(outcome);
    });
    drop(spawned);
}

unsafe fn query_on_thread(
    owner: isize,
    paths: &[PathBuf],
    extended: bool,
    on_ready: impl FnOnce(Vec<ShellItem>, std::sync::mpsc::Sender<u32>),
) -> windows::core::Result<MenuOutcome> {
    if paths.is_empty() {
        return Ok(MenuOutcome::Dismissed);
    }
    // SAFETY: as in `run`: all pointers are valid for their calls, and the
    // menu and COM objects are created, used and destroyed on this thread.
    unsafe {
        let mut pidls = Pidls(Vec::with_capacity(paths.len()));
        for path in paths {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut pidl = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)?;
            pidls.0.push(pidl);
        }
        let folder: IShellFolder = SHBindToParent(pidls.0[0], None)?;
        let children: Vec<*const ITEMIDLIST> = pidls.0.iter().map(|&p| ILFindLastID(p) as *const _).collect();
        let owner = HWND(owner as *mut _);
        let source: IContextMenu = folder.GetUIObjectOf(owner, &children, None)?;
        let menu = CreatePopupMenu()?;
        let flags = CMF_NORMAL | CMF_CANRENAME | if extended { CMF_EXTENDEDVERBS } else { 0 };
        source.QueryContextMenu(menu, 0, FIRST_CMD, LAST_CMD, flags).ok()?;
        ACTIVE.with(|a| *a.borrow_mut() = (source.cast().ok(), source.cast().ok()));
        let items = read_items(menu, &source, 0);

        let (chooser, chosen) = std::sync::mpsc::channel::<u32>();
        on_ready(items, chooser);
        // Wait for the choice while keeping this thread's messages moving.
        let chosen = loop {
            match chosen.try_recv() {
                Ok(id) => break Some(id),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            std::thread::sleep(Duration::from_millis(15));
        };

        let mut outcome = MenuOutcome::Dismissed;
        if let Some(chosen) = chosen.filter(|id| (FIRST_CMD..=LAST_CMD).contains(id)) {
            let id = (chosen - FIRST_CMD) as usize;
            let mut at = POINT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at);
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: CMIC_MASK_PTINVOKE | CMIC_MASK_UNICODE,
                hwnd: owner,
                lpVerb: PCSTR(id as *const u8),
                lpVerbW: PCWSTR(id as *const u16),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: at,
                ..Default::default()
            };
            outcome = match source.InvokeCommand((&raw const info).cast::<CMINVOKECOMMANDINFO>()) {
                Ok(()) => MenuOutcome::Invoked,
                Err(e) if e.code().0 as u32 == 0x8007_04C7 => MenuOutcome::Dismissed,
                Err(e) => MenuOutcome::Failed(e.message().trim().to_string()),
            };
            pump();
        }
        ACTIVE.with(|a| *a.borrow_mut() = (None, None));
        let _ = DestroyMenu(menu);
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::{clean_label, straighten_alpha};

    #[test]
    fn alpha_is_straightened() {
        // Half-transparent premultiplied grey becomes full-strength colour at the same alpha.
        let mut pixels = vec![64, 64, 64, 128, 0, 0, 0, 0];
        straighten_alpha(&mut pixels);
        assert_eq!(pixels, [128, 128, 128, 128, 0, 0, 0, 0]);
        // A bitmap with no alpha channel at all is opaque.
        let mut plain = vec![10, 20, 30, 0, 40, 50, 60, 0];
        straighten_alpha(&mut plain);
        assert_eq!(plain, [10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn labels_lose_accelerators_and_shortcuts() {
        assert_eq!(clean_label("&Open"), "Open");
        assert_eq!(clean_label("Cu&t\tCtrl+X"), "Cut");
        assert_eq!(clean_label("Drag && drop"), "Drag & drop");
    }
}
