use std::path::{Path, PathBuf};

use gpui::Window;

/// ウィンドウを常に最前面にするかを切り替える
#[cfg(target_os = "macos")]
pub fn set_always_on_top(window: &Window, on: bool) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
        unsafe {
            let ns_view = appkit.ns_view.as_ptr() as *mut AnyObject;
            let ns_window: *mut AnyObject = msg_send![ns_view, window];
            if !ns_window.is_null() {
                // NSFloatingWindowLevelは3でNSNormalWindowLevelは0
                let level: isize = if on { 3 } else { 0 };
                let () = msg_send![ns_window, setLevel: level];
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub fn set_always_on_top(window: &Window, on: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    }
    const HWND_TOPMOST: isize = -1;
    const HWND_NOTOPMOST: isize = -2;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;

    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    if let RawWindowHandle::Win32(win32) = handle.as_raw() {
        let hwnd = win32.hwnd.get();
        unsafe {
            SetWindowPos(
                hwnd,
                if on { HWND_TOPMOST } else { HWND_NOTOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
            );
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn set_always_on_top(_window: &Window, _on: bool) {}

/// ウィンドウのNSWindowポインタを取得する
#[cfg(target_os = "macos")]
pub fn ns_window_ptr(window: &Window) -> usize {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return 0;
    };
    if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
        unsafe {
            let view = appkit.ns_view.as_ptr() as *mut AnyObject;
            let win: *mut AnyObject = msg_send![view, window];
            return win as usize;
        }
    }
    0
}

#[cfg(not(target_os = "macos"))]
pub fn ns_window_ptr(_window: &Window) -> usize {
    0
}

/// モーダルウィンドウを親ウィンドウの子として前面に紐付ける
#[cfg(target_os = "macos")]
pub fn attach_child_window(parent_ns_window: usize, child: &Window) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    if parent_ns_window == 0 {
        return;
    }
    let Ok(c_handle) = HasWindowHandle::window_handle(child) else {
        return;
    };
    if let RawWindowHandle::AppKit(c_appkit) = c_handle.as_raw() {
        unsafe {
            let p_win = parent_ns_window as *mut AnyObject;
            let c_view = c_appkit.ns_view.as_ptr() as *mut AnyObject;
            let c_win: *mut AnyObject = msg_send![c_view, window];
            if !c_win.is_null() && p_win != c_win {
                // NSWindowAbove = 1
                let ordered: isize = 1;
                let () = msg_send![p_win, addChildWindow: c_win, ordered: ordered];
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn attach_child_window(_parent_ns_window: usize, _child: &Window) {}

/// バンドル外から起動してもDockにアプリのアイコンを出す
#[cfg(target_os = "macos")]
pub fn set_dock_icon() {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    const ICNS: &[u8] = include_bytes!("../assets/icon.icns");
    unsafe {
        let data: *mut AnyObject = msg_send![class!(NSData), dataWithBytes: ICNS.as_ptr() as *const std::ffi::c_void, length: ICNS.len()];
        if data.is_null() {
            return;
        }
        let image: *mut AnyObject = msg_send![class!(NSImage), alloc];
        let image: *mut AnyObject = msg_send![image, initWithData: data];
        if image.is_null() {
            return;
        }
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let () = msg_send![app, setApplicationIconImage: image];
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_dock_icon() {}

/// すべてのウィンドウがタスクバーの1つのボタンを共有するようにする
#[cfg(target_os = "windows")]
pub fn set_app_user_model_id() {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "shell32")]
    extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
    }
    let id: Vec<u16> = std::ffi::OsStr::new("com.mdview.app")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_app_user_model_id() {}

/// ウィンドウを確実に手前へ出す
#[cfg(target_os = "windows")]
pub fn force_foreground(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
        fn AttachThreadInput(attach: u32, attach_to: u32, f_attach: i32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn BringWindowToTop(hwnd: isize) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    if let RawWindowHandle::Win32(win32) = handle.as_raw() {
        let hwnd = win32.hwnd.get();
        unsafe {
            let foreground = GetForegroundWindow();
            let current_thread = GetCurrentThreadId();
            let foreground_thread = GetWindowThreadProcessId(foreground, std::ptr::null_mut());
            if current_thread != foreground_thread && foreground_thread != 0 {
                AttachThreadInput(current_thread, foreground_thread, 1);
                SetForegroundWindow(hwnd);
                BringWindowToTop(hwnd);
                AttachThreadInput(current_thread, foreground_thread, 0);
            } else {
                SetForegroundWindow(hwnd);
                BringWindowToTop(hwnd);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn force_foreground(_window: &Window) {}

/// オートスクロール時のパンカーソル向き
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AutoScrollCursor {
    Neutral,
    Up,
    Down,
}

#[cfg(target_os = "windows")]
mod win_auto_scroll {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use super::AutoScrollCursor;

    type WndProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

    #[link(name = "user32")]
    extern "system" {
        fn LoadImageW(hinst: isize, name: *const u16, img_type: u32, cx: i32, cy: i32, fu_load: u32) -> isize;
        fn GetCursor() -> isize;
        fn SetCursor(hcursor: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, new_long: isize) -> isize;
        fn CallWindowProcW(prev: WndProc, hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn SendMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn IsWindow(hwnd: isize) -> i32;
    }

    const GWLP_WNDPROC: i32 = -4;
    const IMAGE_CURSOR: u32 = 2;
    const LR_DEFAULTSIZE: u32 = 0x0040;
    const LR_SHARED: u32 = 0x8000;
    const IDC_HAND_ID: usize = 32649;
    const IDC_PAN_NS_ID: usize = 32652;
    const IDC_PAN_NORTH_ID: usize = 32655;
    const IDC_PAN_SOUTH_ID: usize = 32656;
    const WM_SETCURSOR: u32 = 0x0020;
    const WM_NCDESTROY: u32 = 0x0082;
    const HTCLIENT: u32 = 1;

    struct HookState {
        orig_proc: WndProc,
        override_cursor: Option<isize>,
    }

    static HOOKS: OnceLock<Mutex<HashMap<isize, HookState>>> = OnceLock::new();

    fn hooks() -> &'static Mutex<HashMap<isize, HookState>> {
        HOOKS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn load_shared_cursor(id: usize) -> isize {
        unsafe { LoadImageW(0, id as *const u16, IMAGE_CURSOR, 0, 0, LR_DEFAULTSIZE | LR_SHARED) }
    }

    pub fn is_pointing_hand() -> bool {
        static HAND: OnceLock<isize> = OnceLock::new();
        let hand = *HAND.get_or_init(|| load_shared_cursor(IDC_HAND_ID));
        hand != 0 && unsafe { GetCursor() } == hand
    }

    fn pan_hcursor(kind: AutoScrollCursor) -> isize {
        static NEUTRAL: OnceLock<isize> = OnceLock::new();
        static UP: OnceLock<isize> = OnceLock::new();
        static DOWN: OnceLock<isize> = OnceLock::new();
        match kind {
            AutoScrollCursor::Neutral => *NEUTRAL.get_or_init(|| load_shared_cursor(IDC_PAN_NS_ID)),
            AutoScrollCursor::Up => *UP.get_or_init(|| load_shared_cursor(IDC_PAN_NORTH_ID)),
            AutoScrollCursor::Down => *DOWN.get_or_init(|| load_shared_cursor(IDC_PAN_SOUTH_ID)),
        }
    }

    unsafe extern "system" fn subclass_proc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize {
        if msg == WM_NCDESTROY {
            let orig = hooks().lock().unwrap().remove(&hwnd).map(|s| s.orig_proc);
            if let Some(orig) = orig {
                SetWindowLongPtrW(hwnd, GWLP_WNDPROC, orig as usize as isize);
                return CallWindowProcW(orig, hwnd, msg, wparam, lparam);
            }
            return 0;
        }

        let snapshot = hooks().lock().unwrap().get(&hwnd).map(|s| (s.orig_proc, s.override_cursor));
        let Some((orig, override_cursor)) = snapshot else {
            return 0;
        };

        if msg == WM_SETCURSOR && (lparam as u32 & 0xffff) == HTCLIENT {
            if let Some(cur) = override_cursor {
                SetCursor(cur);
                return 1;
            }
        }

        let ret = CallWindowProcW(orig, hwnd, msg, wparam, lparam);
        if msg != WM_SETCURSOR {
            if let Some(cur) = override_cursor {
                SetCursor(cur);
            }
        }
        ret
    }

    pub fn set_cursor(hwnd: isize, cursor: Option<AutoScrollCursor>) {
        if hwnd == 0 {
            return;
        }
        if unsafe { IsWindow(hwnd) } == 0 {
            hooks().lock().unwrap().remove(&hwnd);
            return;
        }
        let target = cursor.map(pan_hcursor).filter(|&c| c != 0);
        let need_install = {
            let mut map = hooks().lock().unwrap();
            if let Some(entry) = map.get_mut(&hwnd) {
                entry.override_cursor = target;
                false
            } else if target.is_some() {
                true
            } else {
                return;
            }
        };

        if need_install {
            let sub_ptr = subclass_proc as WndProc as usize as isize;
            let prev = unsafe { GetWindowLongPtrW(hwnd, GWLP_WNDPROC) };
            if prev != 0 && prev != sub_ptr {
                let orig: WndProc = unsafe { std::mem::transmute(prev) };
                hooks().lock().unwrap().insert(
                    hwnd,
                    HookState {
                        orig_proc: orig,
                        override_cursor: target,
                    },
                );
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_WNDPROC, sub_ptr);
                }
            }
        }

        if let Some(cur) = target {
            unsafe {
                SetCursor(cur);
            }
        } else {
            unsafe {
                SendMessageW(hwnd, WM_SETCURSOR, hwnd as usize, HTCLIENT as isize);
            }
        }
    }
}

/// ウィンドウのWin32 HWNDを取得する
#[cfg(target_os = "windows")]
pub fn window_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return None;
    };
    if let RawWindowHandle::Win32(win32) = handle.as_raw() {
        Some(win32.hwnd.get())
    } else {
        None
    }
}

#[cfg(not(target_os = "windows"))]
pub fn window_hwnd(_window: &Window) -> Option<isize> {
    None
}

/// 現在のOSカーソルがリンク・ボタン用の指カーソルかを判定する
#[cfg(target_os = "windows")]
pub fn is_pointing_hand_cursor() -> bool {
    win_auto_scroll::is_pointing_hand()
}

#[cfg(not(target_os = "windows"))]
pub fn is_pointing_hand_cursor() -> bool {
    false
}

/// Windows標準のオートスクロール用パンカーソルを設定・解除する
#[cfg(target_os = "windows")]
pub fn set_auto_scroll_cursor(window: &Window, cursor: Option<AutoScrollCursor>) {
    if let Some(hwnd) = window_hwnd(window) {
        win_auto_scroll::set_cursor(hwnd, cursor);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_auto_scroll_cursor(_window: &Window, _cursor: Option<AutoScrollCursor>) {}

/// HWND指定でオートスクロール用パンカーソルの上書きを解除する
#[cfg(target_os = "windows")]
pub fn clear_auto_scroll_cursor_by_hwnd(hwnd: isize) {
    win_auto_scroll::set_cursor(hwnd, None);
}

#[cfg(not(target_os = "windows"))]
pub fn clear_auto_scroll_cursor_by_hwnd(_hwnd: isize) {}

/// 拡張子で絞り込んだファイル選択ダイアログを開く
///
/// OSのモーダルを同期的に動かすため、アプリの状態を借用していない場所から呼ぶこと
#[cfg(target_os = "macos")]
pub fn pick_open_file(extensions: &[&str]) -> Option<PathBuf> {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    unsafe {
        let panel: *mut AnyObject = msg_send![class!(NSOpenPanel), openPanel];
        let () = msg_send![panel, setCanChooseFiles: true];
        let () = msg_send![panel, setCanChooseDirectories: false];
        let () = msg_send![panel, setAllowsMultipleSelection: false];
        let types = ns_string_array(extensions);
        let () = msg_send![panel, setAllowedFileTypes: types];
        let result: isize = msg_send![panel, runModal];
        if result != 1 {
            return None;
        }
        let url: *mut AnyObject = msg_send![panel, URL];
        url_to_path(url)
    }
}

/// 拡張子で絞り込んだ保存先選択ダイアログを開く
#[cfg(target_os = "macos")]
pub fn pick_save_file(directory: Option<&Path>, default_name: &str, extensions: &[&str]) -> Option<PathBuf> {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::{NSString, NSURL};

    unsafe {
        let panel: *mut AnyObject = msg_send![class!(NSSavePanel), savePanel];
        let name = NSString::from_str(default_name);
        let () = msg_send![panel, setNameFieldStringValue: &*name];
        if let Some(dir) = directory {
            let dir = NSString::from_str(&dir.to_string_lossy());
            let url = NSURL::fileURLWithPath(&dir);
            let () = msg_send![panel, setDirectoryURL: &*url];
        }
        let types = ns_string_array(extensions);
        let () = msg_send![panel, setAllowedFileTypes: types];
        let result: isize = msg_send![panel, runModal];
        if result != 1 {
            return None;
        }
        let url: *mut AnyObject = msg_send![panel, URL];
        url_to_path(url)
    }
}

#[cfg(target_os = "macos")]
unsafe fn ns_string_array(items: &[&str]) -> *mut objc2::runtime::AnyObject {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    let array: *mut AnyObject = msg_send![class!(NSMutableArray), array];
    for item in items {
        let s = NSString::from_str(item);
        let () = msg_send![array, addObject: &*s];
    }
    array
}

#[cfg(target_os = "macos")]
unsafe fn url_to_path(url: *mut objc2::runtime::AnyObject) -> Option<PathBuf> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    if url.is_null() {
        return None;
    }
    let path: *mut AnyObject = msg_send![url, path];
    if path.is_null() {
        return None;
    }
    let utf8: *const std::ffi::c_char = msg_send![path, UTF8String];
    if utf8.is_null() {
        return None;
    }
    Some(PathBuf::from(std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned()))
}

#[cfg(target_os = "windows")]
mod win_dialog {
    use std::path::{Path, PathBuf};

    #[repr(C)]
    #[allow(non_snake_case)]
    struct OPENFILENAMEW {
        lStructSize: u32,
        hwndOwner: isize,
        hInstance: isize,
        lpstrFilter: *const u16,
        lpstrCustomFilter: *mut u16,
        nMaxCustFilter: u32,
        nFilterIndex: u32,
        lpstrFile: *mut u16,
        nMaxFile: u32,
        lpstrFileTitle: *mut u16,
        nMaxFileTitle: u32,
        lpstrInitialDir: *const u16,
        lpstrTitle: *const u16,
        Flags: u32,
        nFileOffset: u16,
        nFileExtension: u16,
        lpstrDefExt: *const u16,
        lCustData: isize,
        lpfnHook: isize,
        lpTemplateName: *const u16,
        pvReserved: *mut std::ffi::c_void,
        dwReserved: u32,
        FlagsEx: u32,
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(ofn: *mut OPENFILENAMEW) -> i32;
        fn GetSaveFileNameW(ofn: *mut OPENFILENAMEW) -> i32;
    }

    const OFN_OVERWRITEPROMPT: u32 = 0x0002;
    const OFN_PATHMUSTEXIST: u32 = 0x0800;
    const OFN_FILEMUSTEXIST: u32 = 0x1000;
    const OFN_EXPLORER: u32 = 0x00080000;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 「説明\0*.a;*.b\0\0」形式のフィルタ文字列を作る
    fn filter(extensions: &[&str]) -> Vec<u16> {
        let pattern = extensions.iter().map(|e| format!("*.{}", e)).collect::<Vec<_>>().join(";");
        let mut out: Vec<u16> = pattern.encode_utf16().collect();
        out.push(0);
        out.extend(pattern.encode_utf16());
        out.push(0);
        out.push(0);
        out
    }

    pub fn run(save: bool, directory: Option<&Path>, default_name: &str, extensions: &[&str]) -> Option<PathBuf> {
        let filter = filter(extensions);
        let mut file = vec![0u16; 4096];
        for (i, c) in default_name.encode_utf16().take(4000).enumerate() {
            file[i] = c;
        }
        let dir = directory.map(|d| wide(&d.to_string_lossy()));
        let def_ext = extensions.first().map(|e| wide(e));
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: 0,
            hInstance: 0,
            lpstrFilter: filter.as_ptr(),
            lpstrCustomFilter: std::ptr::null_mut(),
            nMaxCustFilter: 0,
            nFilterIndex: 1,
            lpstrFile: file.as_mut_ptr(),
            nMaxFile: file.len() as u32,
            lpstrFileTitle: std::ptr::null_mut(),
            nMaxFileTitle: 0,
            lpstrInitialDir: dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            lpstrTitle: std::ptr::null(),
            Flags: OFN_EXPLORER
                | if save { OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST } else { OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST },
            nFileOffset: 0,
            nFileExtension: 0,
            lpstrDefExt: def_ext.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            lCustData: 0,
            lpfnHook: 0,
            lpTemplateName: std::ptr::null(),
            pvReserved: std::ptr::null_mut(),
            dwReserved: 0,
            FlagsEx: 0,
        };
        let ok = unsafe {
            if save {
                GetSaveFileNameW(&mut ofn)
            } else {
                GetOpenFileNameW(&mut ofn)
            }
        };
        if ok == 0 {
            return None;
        }
        let len = file.iter().position(|c| *c == 0).unwrap_or(file.len());
        Some(PathBuf::from(String::from_utf16_lossy(&file[..len])))
    }
}

#[cfg(target_os = "windows")]
pub fn pick_open_file(extensions: &[&str]) -> Option<PathBuf> {
    win_dialog::run(false, None, "", extensions)
}

#[cfg(target_os = "windows")]
pub fn pick_save_file(directory: Option<&Path>, default_name: &str, extensions: &[&str]) -> Option<PathBuf> {
    win_dialog::run(true, directory, default_name, extensions)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn pick_open_file(_extensions: &[&str]) -> Option<PathBuf> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn pick_save_file(_directory: Option<&Path>, _default_name: &str, _extensions: &[&str]) -> Option<PathBuf> {
    None
}
