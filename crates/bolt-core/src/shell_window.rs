//! Lets other programs ask this app to show a file in its folder.
//!
//! "Show in folder" in a browser calls `SHOpenFolderAndSelectItems`, which
//! looks in the system's list of shell windows for one showing the folder (or
//! opens the folder and waits for one) and asks its view to select the file.
//! This module puts the app's window in that list with just enough of the
//! browser and view interfaces for the request to arrive.
//!
//! What Windows 11 (build 26300) was seen to do, 2026-12-24: it only uses an
//! entry of class `SWC_BROWSER` whose folder was given by `RegisterPending`
//! before `Register`; it then calls `HWND`, `Document`, `QueryService` for the
//! folder view as `IShellView`, and `SelectItem`. None of this is documented.
//!
//! Everything runs on its own STA thread; the callback is the only way out.

use std::cell::RefCell;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use windows::Win32::Foundation::{
    E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND, LPARAM, LRESULT, RECT, S_FALSE, SHANDLE_PTR, VARIANT_BOOL,
    VARIANT_FALSE, VARIANT_TRUE, WPARAM,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, DISPATCH_FLAGS,
    DISPPARAMS, EXCEPINFO, IDispatch, IDispatch_Impl, IServiceProvider, IServiceProvider_Impl, IStream, ITypeInfo,
};
use windows::Win32::System::Ole::{IOleWindow_Impl, OLEMENUGROUPWIDTHS};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::{InitVariantFromBuffer, VARIANT};
use windows::Win32::UI::Controls::{LPFNSVADDPROPSHEETPAGE, TBBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    _SVGIO, FOLDERSETTINGS, GPFIDL_DEFAULT, ILCombine, ILFindLastID, ILFree, ILGetSize, IShellBrowser,
    IShellBrowser_Impl, IShellView, IShellView_Impl, IShellWindows, IWebBrowser_Impl, IWebBrowserApp,
    IWebBrowserApp_Impl, SHGetPathFromIDListEx, SHParseDisplayName, SVSI_SELECT, SWC_BROWSER, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetWindowThreadProcessId, HMENU, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    TranslateMessage, WM_APP, WM_USER,
};
use windows::core::{BOOL, BSTR, GUID, HRESULT, IUnknownImpl, Interface, PCWSTR, Ref, Result, implement};

/// Wakes the thread to read its command queue.
const WM_COMMANDS: u32 = WM_APP + 1;
/// Room for a long path.
const PATH_BUFFER: usize = 32_768;

enum Command {
    Folder(PathBuf),
    Stop,
}

/// The app's entry in the system's list of shell windows. Dropping it removes the entry.
pub struct ShellWindow {
    commands: mpsc::Sender<Command>,
    thread: u32,
}

impl ShellWindow {
    /// Registers `hwnd`. `on_select` is called (on the registration thread) with the
    /// full path of each file another program asks to have shown.
    pub fn start(hwnd: isize, on_select: impl Fn(PathBuf) + Send + 'static) -> Option<Self> {
        let (commands, queue) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        std::thread::Builder::new()
            .name("shell-window".into())
            .spawn(move || run(hwnd, Box::new(on_select), queue, ready))
            .ok()?;
        let thread = started.recv().ok()?;
        Some(Self { commands, thread })
    }

    /// Tells the system which folder the window is showing now.
    pub fn set_folder(&self, folder: PathBuf) {
        self.send(Command::Folder(folder));
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_ok() {
            // SAFETY: posts a thread message; a thread that has ended makes the call fail harmlessly.
            let _ = unsafe { PostThreadMessageW(self.thread, WM_COMMANDS, WPARAM(0), LPARAM(0)) };
        }
    }
}

impl Drop for ShellWindow {
    fn drop(&mut self) {
        self.send(Command::Stop);
    }
}

struct Shared {
    hwnd: isize,
    folder: RefCell<Option<PathBuf>>,
    on_select: Box<dyn Fn(PathBuf)>,
}

impl Shared {
    fn window(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }
}

/// An absolute item list for `path`; the caller frees it with `ILFree`.
unsafe fn parse(path: &Path) -> Option<*mut ITEMIDLIST> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut list = std::ptr::null_mut();
    // SAFETY: `wide` is null-terminated and outlives the call; `list` receives an owned item list.
    unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut list, 0, None).ok()? };
    (!list.is_null()).then_some(list)
}

/// The same folder as an item list made the way Chromium browsers make theirs: parsed by
/// the desktop folder, with a trailing separator. It can differ byte for byte from `parse`'s
/// (seen for Downloads on build 26300), and Windows matches a window to a request by that.
unsafe fn parse_from_desktop(path: &Path) -> Option<*mut ITEMIDLIST> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(if path.as_os_str().to_string_lossy().ends_with('\\') {
            None
        } else {
            Some(b'\\' as u16)
        })
        .chain(Some(0))
        .collect();
    let mut list = std::ptr::null_mut();
    // SAFETY: `wide` is null-terminated and outlives the call; `list` receives an owned item list.
    unsafe {
        let desktop = windows::Win32::UI::Shell::SHGetDesktopFolder().ok()?;
        desktop
            .ParseDisplayName(
                HWND::default(),
                None::<&windows::Win32::System::Com::IBindCtx>,
                PCWSTR(wide.as_ptr()),
                None,
                &mut list,
                std::ptr::null_mut(),
            )
            .ok()?;
    }
    (!list.is_null()).then_some(list)
}

/// The full path of `child` inside `folder`.
unsafe fn child_path(folder: &Path, child: *const ITEMIDLIST) -> Option<PathBuf> {
    // SAFETY: `child` comes from the caller of `SelectItem` and is valid for that call;
    // the lists made here are freed before returning.
    unsafe {
        let parent = parse(folder)?;
        // Callers pass either the item alone or its whole path from the desktop (browsers do
        // the latter); the last step names the item either way.
        let full = ILCombine(Some(parent), Some(ILFindLastID(child)));
        ILFree(Some(parent));
        if full.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; PATH_BUFFER];
        let ok = SHGetPathFromIDListEx(full, &mut buffer, GPFIDL_DEFAULT).as_bool();
        ILFree(Some(full));
        let len = buffer.iter().position(|&c| c == 0)?;
        (ok && len > 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])))
    }
}

/// What the system's list holds for the window. The shell reads the window handle through
/// the web-browser interface Explorer windows have, then asks for the browser and its view.
#[implement(IWebBrowserApp, IServiceProvider, IShellBrowser)]
struct Browser {
    shared: Rc<Shared>,
    view: IShellView,
}

#[allow(non_snake_case)]
impl IDispatch_Impl for Browser_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        unused(line!())
    }
    fn GetIDsOfNames(&self, _: *const GUID, names: *const PCWSTR, count: u32, _: u32, _: *mut i32) -> Result<()> {
        // SAFETY: `names` holds `count` valid strings for this call per the COM contract.
        let name = (count > 0 && !names.is_null()).then(|| unsafe { (*names).to_string().unwrap_or_default() });
        crate::diag::log(&format!("trace GetIDsOfNames {name:?}"));
        unused(line!())
    }
    fn Invoke(
        &self,
        _: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        _: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        unused(line!())
    }
}

#[allow(non_snake_case)]
impl IWebBrowser_Impl for Browser_Impl {
    fn GoBack(&self) -> Result<()> {
        unused(line!())
    }
    fn GoForward(&self) -> Result<()> {
        unused(line!())
    }
    fn GoHome(&self) -> Result<()> {
        unused(line!())
    }
    fn GoSearch(&self) -> Result<()> {
        unused(line!())
    }
    fn Refresh(&self) -> Result<()> {
        unused(line!())
    }
    fn Stop(&self) -> Result<()> {
        unused(line!())
    }
    fn Navigate(
        &self,
        _: &BSTR,
        _: *const VARIANT,
        _: *const VARIANT,
        _: *const VARIANT,
        _: *const VARIANT,
    ) -> Result<()> {
        unused(line!())
    }
    fn Refresh2(&self, _: *const VARIANT) -> Result<()> {
        unused(line!())
    }
    fn Application(&self) -> Result<IDispatch> {
        unused(line!())
    }
    fn Parent(&self) -> Result<IDispatch> {
        unused(line!())
    }
    fn Container(&self) -> Result<IDispatch> {
        unused(line!())
    }
    fn Document(&self) -> Result<IDispatch> {
        crate::diag::log("trace Document");
        let browser: IShellBrowser = self.to_interface();
        browser.cast()
    }
    fn TopLevelContainer(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_TRUE)
    }
    fn Type(&self) -> Result<BSTR> {
        unused(line!())
    }
    fn Left(&self) -> Result<i32> {
        unused(line!())
    }
    fn SetLeft(&self, _: i32) -> Result<()> {
        unused(line!())
    }
    fn Top(&self) -> Result<i32> {
        unused(line!())
    }
    fn SetTop(&self, _: i32) -> Result<()> {
        unused(line!())
    }
    fn Width(&self) -> Result<i32> {
        unused(line!())
    }
    fn SetWidth(&self, _: i32) -> Result<()> {
        unused(line!())
    }
    fn Height(&self) -> Result<i32> {
        unused(line!())
    }
    fn SetHeight(&self, _: i32) -> Result<()> {
        unused(line!())
    }
    fn LocationName(&self) -> Result<BSTR> {
        unused(line!())
    }
    fn LocationURL(&self) -> Result<BSTR> {
        unused(line!())
    }
    fn Busy(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }
}

#[allow(non_snake_case)]
impl IWebBrowserApp_Impl for Browser_Impl {
    fn Quit(&self) -> Result<()> {
        unused(line!())
    }
    fn ClientToWindow(&self, _: *mut i32, _: *mut i32) -> Result<()> {
        unused(line!())
    }
    fn PutProperty(&self, _: &BSTR, _: &VARIANT) -> Result<()> {
        unused(line!())
    }
    fn GetProperty(&self, _: &BSTR) -> Result<VARIANT> {
        unused(line!())
    }
    fn Name(&self) -> Result<BSTR> {
        Ok(BSTR::from("Rusty Files"))
    }
    fn HWND(&self) -> Result<SHANDLE_PTR> {
        crate::diag::log("trace HWND");
        Ok(SHANDLE_PTR(self.shared.hwnd))
    }
    fn FullName(&self) -> Result<BSTR> {
        unused(line!())
    }
    fn Path(&self) -> Result<BSTR> {
        unused(line!())
    }
    fn Visible(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_TRUE)
    }
    fn SetVisible(&self, _: VARIANT_BOOL) -> Result<()> {
        Ok(())
    }
    fn StatusBar(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }
    fn SetStatusBar(&self, _: VARIANT_BOOL) -> Result<()> {
        unused(line!())
    }
    fn MenuBar(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }
    fn SetMenuBar(&self, _: VARIANT_BOOL) -> Result<()> {
        unused(line!())
    }
    fn FullScreen(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }
    fn SetFullScreen(&self, _: VARIANT_BOOL) -> Result<()> {
        unused(line!())
    }
    fn StatusText(&self) -> Result<BSTR> {
        unused(line!())
    }
    fn SetStatusText(&self, _: &BSTR) -> Result<()> {
        unused(line!())
    }
    fn ToolBar(&self) -> Result<i32> {
        Ok(0)
    }
    fn SetToolBar(&self, _: i32) -> Result<()> {
        unused(line!())
    }
}

#[allow(non_snake_case)]
impl IServiceProvider_Impl for Browser_Impl {
    fn QueryService(&self, service: *const GUID, riid: *const GUID, object: *mut *mut core::ffi::c_void) -> Result<()> {
        if service.is_null() || riid.is_null() || object.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: the three pointers were checked above and are valid for this call per the COM contract.
        unsafe {
            *object = std::ptr::null_mut();
            crate::diag::log(&format!("trace QueryService service={:?} riid={:?}", *service, *riid));
            // The shell asks for the folder view (to select an item) or for the browser that owns it.
            if self.view.query(riid, object).is_ok() {
                return Ok(());
            }
            let browser: IShellBrowser = self.to_interface();
            browser.query(riid, object).ok()
        }
    }
}

#[allow(non_snake_case)]
impl IOleWindow_Impl for Browser_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.shared.window())
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        unused(line!())
    }
}

#[allow(non_snake_case)]
impl IShellBrowser_Impl for Browser_Impl {
    fn InsertMenusSB(&self, _: HMENU, _: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        unused(line!())
    }
    fn SetMenuSB(&self, _: HMENU, _: isize, _: HWND) -> Result<()> {
        unused(line!())
    }
    fn RemoveMenusSB(&self, _: HMENU) -> Result<()> {
        unused(line!())
    }
    fn SetStatusTextSB(&self, _: &PCWSTR) -> Result<()> {
        unused(line!())
    }
    fn EnableModelessSB(&self, _: BOOL) -> Result<()> {
        unused(line!())
    }
    fn TranslateAcceleratorSB(&self, _: *const MSG, _: u16) -> Result<()> {
        unused(line!())
    }
    fn BrowseObject(&self, _: *const ITEMIDLIST, _: u32) -> Result<()> {
        unused(line!())
    }
    fn GetViewStateStream(&self, _: u32) -> Result<IStream> {
        unused(line!())
    }
    fn GetControlWindow(&self, _: u32) -> Result<HWND> {
        unused(line!())
    }
    fn SendControlMsg(&self, _: u32, _: u32, _: WPARAM, _: LPARAM, _: *mut LRESULT) -> Result<()> {
        unused(line!())
    }
    fn QueryActiveShellView(&self) -> Result<IShellView> {
        crate::diag::log("trace QueryActiveShellView");
        Ok(self.view.clone())
    }
    fn OnViewWindowActive(&self, _: Ref<IShellView>) -> Result<()> {
        unused(line!())
    }
    fn SetToolbarItems(&self, _: *const TBBUTTON, _: u32, _: u32) -> Result<()> {
        unused(line!())
    }
}

/// A call this window has no answer for. Logged, so an unexpected caller shows up in `events.log`.
fn unused<T>(line: u32) -> Result<T> {
    crate::diag::log(&format!("trace unanswered call (shell_window.rs:{line})"));
    Err(E_NOTIMPL.into())
}

/// The view: the one thing it does is pass on "select this item".
#[implement(IShellView)]
struct View {
    shared: Rc<Shared>,
}

#[allow(non_snake_case)]
impl IOleWindow_Impl for View_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.shared.window())
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        unused(line!())
    }
}

#[allow(non_snake_case)]
impl IShellView_Impl for View_Impl {
    fn TranslateAccelerator(&self, _: *const MSG) -> HRESULT {
        S_FALSE
    }
    fn EnableModeless(&self, _: BOOL) -> Result<()> {
        unused(line!())
    }
    fn UIActivate(&self, _: u32) -> Result<()> {
        Ok(())
    }
    fn Refresh(&self) -> Result<()> {
        Ok(())
    }
    fn CreateViewWindow(
        &self,
        _: Ref<IShellView>,
        _: *const FOLDERSETTINGS,
        _: Ref<IShellBrowser>,
        _: *const RECT,
    ) -> Result<HWND> {
        unused(line!())
    }
    fn DestroyViewWindow(&self) -> Result<()> {
        unused(line!())
    }
    fn GetCurrentInfo(&self) -> Result<FOLDERSETTINGS> {
        unused(line!())
    }
    fn AddPropertySheetPages(&self, _: u32, _: LPFNSVADDPROPSHEETPAGE, _: LPARAM) -> Result<()> {
        unused(line!())
    }
    fn SaveViewState(&self) -> Result<()> {
        unused(line!())
    }
    fn SelectItem(&self, item: *const ITEMIDLIST, flags: u32) -> Result<()> {
        if item.is_null() || flags & SVSI_SELECT.0 as u32 == 0 {
            return Ok(());
        }
        let folder = self.shared.folder.borrow().clone();
        // SAFETY: `item` is a valid item list for the duration of this call per the COM contract.
        let path = folder.clone().and_then(|folder| unsafe { child_path(&folder, item) });
        crate::diag::log(&format!("select-item flags={flags:#x} folder={folder:?} path={path:?}"));
        if let Some(path) = path {
            (self.shared.on_select)(path);
        }
        Ok(())
    }
    fn GetItemObject(&self, _: &_SVGIO, _: *const GUID, _: *mut *mut core::ffi::c_void) -> Result<()> {
        Err(E_NOINTERFACE.into())
    }
}

fn run(hwnd: isize, on_select: Box<dyn Fn(PathBuf)>, queue: mpsc::Receiver<Command>, ready: mpsc::Sender<u32>) {
    // SAFETY: COM is initialised and uninitialised on this thread, around every COM
    // object made here; the message loop is this thread's own.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // Make sure the thread has a message queue before anyone posts to it.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
        let _ = ready.send(GetCurrentThreadId());
        serve(hwnd, on_select, &queue);
        if init.is_ok() {
            CoUninitialize();
        }
    }
}

unsafe fn serve(hwnd: isize, on_select: Box<dyn Fn(PathBuf)>, queue: &mpsc::Receiver<Command>) {
    let shared = Rc::new(Shared {
        hwnd,
        folder: RefCell::new(None),
        on_select,
    });
    let view: IShellView = View { shared: shared.clone() }.into();
    let browser: IWebBrowserApp = Browser {
        shared: shared.clone(),
        view,
    }
    .into();
    // SAFETY: plain COM calls on this STA thread with objects that live until the end of the function.
    unsafe {
        let Ok(windows) = CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_LOCAL_SERVER) else {
            return;
        };
        // The pending entry is matched to the window by the thread that owns it.
        let owner = GetWindowThreadProcessId(HWND(hwnd as *mut _), None) as i32;
        let mut cookies: Vec<i32> = Vec::new();
        let mut msg = MSG::default();
        'serve: while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd.is_invalid() && msg.message == WM_COMMANDS {
                while let Ok(command) = queue.try_recv() {
                    match command {
                        Command::Stop => break 'serve,
                        Command::Folder(folder) => {
                            // A program waiting for a window on this folder is only told when a
                            // window registers with its folder already announced, so each folder
                            // change is a fresh pending-then-register pair.
                            for old in cookies.drain(..) {
                                let _ = windows.Revoke(old);
                            }
                            // One entry per form of the folder's item list that callers are known to use.
                            let first = parse(&folder);
                            let second = parse_from_desktop(&folder).filter(|second| {
                                first
                                    .is_none_or(|first| !windows::Win32::UI::Shell::ILIsEqual(first, *second).as_bool())
                            });
                            for list in [first, second].into_iter().flatten() {
                                if let Ok(location) = InitVariantFromBuffer(list.cast(), ILGetSize(Some(list))) {
                                    let _ = windows.RegisterPending(owner, &location, &VARIANT::default(), SWC_BROWSER);
                                    if let Ok(cookie) = windows.Register(&browser, hwnd as i32, SWC_BROWSER) {
                                        let _ = windows.OnActivated(cookie, VARIANT_TRUE);
                                        cookies.push(cookie);
                                    }
                                }
                                ILFree(Some(list));
                            }
                            crate::diag::log(&format!("register folder={folder:?} entries={}", cookies.len()));
                            *shared.folder.borrow_mut() = Some(folder);
                        }
                    }
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for cookie in cookies {
            let _ = windows.Revoke(cookie);
        }
    }
}
