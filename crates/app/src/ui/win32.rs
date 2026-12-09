use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{channel, Receiver};

use rustsync_net::{FolderState, Node, PairingView, Snapshot};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Gdi::*, GdiPlus as gp},
    System::{Com::*, DataExchange::*, LibraryLoader::*, Memory::*, Ole::*},
    UI::{Controls::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};

use crate::i18n::tr;

#[path = "win32_theme.rs"]
mod theme;
use theme::*;

const CLASS: &str = "RustSync.Desktop.v1";
const TRAY_MESSAGE: u32 = WM_APP + 1;
const SHOW_MESSAGE: u32 = WM_APP + 2;
/// Posted by the list box: open the menu of row `wParam`.
const ROW_MENU: u32 = WM_APP + 3;
const PAGES: [(&str, &str); 5] = [
    ("Folders", "Thư mục"),
    ("Devices", "Thiết bị"),
    ("Activity", "Hoạt động"),
    ("Restore", "Khôi phục"),
    ("Settings", "Cài đặt"),
];

/// Colour of a row's status dot and icon.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Good,
    Info,
    Warn,
    Bad,
    Neutral,
    Accent,
}

#[derive(Clone, PartialEq)]
struct Row {
    name: String,
    /// Text of the status pill; empty for none.
    status: String,
    tone: Tone,
    glyph: char,
    meta: String,
    /// Shown dimmer and shortened in the middle.
    path: String,
    key: String,
    /// Shows a "…" button that opens the row's menu.
    more: bool,
}

impl Row {
    fn new(name: String, key: String, glyph: char) -> Self {
        Row {
            name,
            status: String::new(),
            tone: Tone::Neutral,
            glyph,
            meta: String::new(),
            path: String::new(),
            key,
            more: false,
        }
    }
}

struct State {
    node: Node,
    page: usize,
    list: HWND,
    input: HWND,
    summary: String,
    controls: [&'static str; 5],
    nav: [HWND; 5],
    buttons: [HWND; 5],
    style: Style,
    rows: Vec<Row>,
    snapshot: Snapshot,
    tray: NOTIFYICONDATAW,
    hidden: bool,
    keep_running: bool,
    smoke_maximized: bool,
    smoke_reopening: bool,
    smoke_painted: std::cell::Cell<bool>,
    update: Option<crate::updates::Update>,
    update_result: Option<Receiver<Result<Option<crate::updates::Update>, String>>>,
    last_update_check: Option<std::time::Instant>,
    update_feedback: Option<String>,
    install_result: Option<Receiver<Result<(), String>>>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn title(page: usize) -> &'static str {
    let (en, vi) = PAGES[page];
    tr!(en, vi)
}

unsafe fn label(hwnd: HWND, text: &str) {
    SetWindowTextW(hwnd, wide(text).as_ptr());
}

unsafe fn read(hwnd: HWND) -> String {
    let mut buffer = vec![0; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
    let count = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&buffer[..count])
}

fn window_class() -> Vec<u16> {
    use std::hash::{DefaultHasher, Hash, Hasher};

    if let Some(profile) = std::env::var_os("RUSTSYNC_HOME") {
        let mut hash = DefaultHasher::new();
        let path = PathBuf::from(profile);
        path.canonicalize().unwrap_or(path).hash(&mut hash);
        wide(&format!("{CLASS}.{:016x}", hash.finish()))
    } else {
        wide(CLASS)
    }
}

pub fn activate_existing_instance() -> bool {
    unsafe {
        let hwnd = FindWindowW(window_class().as_ptr(), null());
        if hwnd.is_null() {
            return false;
        }
        // We were just launched by the user, so we may hand our foreground
        // right to the running instance; without it Windows refuses to bring
        // its window to the front.
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 {
            AllowSetForegroundWindow(pid);
        }
        PostMessageW(hwnd, SHOW_MESSAGE, 0, 0) != 0
    }
}

pub fn run(node: Node, hidden: bool, smoke: bool) -> Result<(), String> {
    unsafe {
        let ole = OleInitialize(null());
        let mut token = 0usize;
        let input = gp::GdiplusStartupInput {
            GdiplusVersion: 1,
            ..std::mem::zeroed()
        };
        if gp::GdiplusStartup(&mut token, &input, null_mut()) != 0 {
            token = 0;
        }
        let result = run_window(node, hidden, smoke);
        if token != 0 {
            gp::GdiplusShutdown(token);
        }
        if ole >= 0 {
            OleUninitialize();
        }
        result
    }
}

unsafe fn run_window(node: Node, hidden: bool, smoke: bool) -> Result<(), String> {
    // `--smoke` with RUSTSYNC_CAPTURE=<dir>: render every page off screen to
    // PNG files and exit. The window is never shown.
    let capture = std::env::var_os("RUSTSYNC_CAPTURE")
        .filter(|_| smoke)
        .map(PathBuf::from);
    let instance = GetModuleHandleW(null());
    let class = window_class();
    let icon = LoadIconW(instance, 1usize as *const u16);
    dark_menus();
    // Dark class brush: nothing flashes white before the first paint.
    let background = CreateSolidBrush(cr(BG));
    let info = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hIcon: icon,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: background,
        lpszClassName: class.as_ptr(),
        ..std::mem::zeroed()
    };
    if RegisterClassW(&info) == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let hwnd = CreateWindowExW(
        0,
        class.as_ptr(),
        wide("RustSync").as_ptr(),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        980,
        645,
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }

    let style = Style::new(hwnd, icon);
    style.frame(hwnd);
    let create = |kind: &str, text: &str, style: u32, id: usize| {
        CreateWindowExW(
            0,
            wide(kind).as_ptr(),
            wide(text).as_ptr(),
            WS_CHILD | WS_CLIPSIBLINGS | style,
            0,
            0,
            0,
            0,
            hwnd,
            id as HMENU,
            instance,
            null(),
        )
    };
    let list = create(
        "LISTBOX",
        "",
        WS_TABSTOP
            | WS_VSCROLL
            | LBS_NOTIFY as u32
            | LBS_NOINTEGRALHEIGHT as u32
            | LBS_OWNERDRAWFIXED as u32
            | LBS_HASSTRINGS as u32,
        70,
    );
    let input = create("EDIT", "", WS_TABSTOP | ES_AUTOHSCROLL as u32, 71);
    let nav = std::array::from_fn(|i| {
        create(
            "BUTTON",
            title(i),
            WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
            100 + i,
        )
    });
    let buttons =
        std::array::from_fn(|i| create("BUTTON", "", WS_TABSTOP | BS_OWNERDRAW as u32, 200 + i));
    if [list, input]
        .into_iter()
        .chain(nav)
        .chain(buttons)
        .any(|control| control.is_null())
    {
        DestroyWindow(hwnd);
        return Err("Could not create the RustSync window controls".into());
    }
    for control in [list, input].into_iter().chain(nav).chain(buttons) {
        SendMessageW(control, WM_SETFONT, style.font as usize, 0);
    }
    for button in nav.into_iter().chain(buttons) {
        SetWindowSubclass(button, Some(hover), 1, 0);
    }
    SetWindowSubclass(list, Some(list_proc), 2, style.dpi as usize);
    SendMessageW(list, LB_SETITEMHEIGHT, 0, style.px(64) as isize);
    SendMessageW(input, EM_LIMITTEXT, 128, 0);
    set_pairing_hint(input);
    for control in [list, input] {
        SetWindowTheme(control, wide("DarkMode_Explorer").as_ptr(), null());
    }
    let mut tray: NOTIFYICONDATAW = std::mem::zeroed();
    tray.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    tray.hWnd = hwnd;
    tray.uID = 1;
    tray.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    tray.uCallbackMessage = TRAY_MESSAGE;
    tray.hIcon = icon;
    tray.szTip[..9].copy_from_slice(&wide("RustSync"));
    let tray_ready = capture.is_none() && Shell_NotifyIconW(NIM_ADD, &tray) != 0;
    let mut state = Box::new(State {
        snapshot: node.snapshot(),
        node,
        page: 0,
        list,
        input,
        summary: String::new(),
        controls: [""; 5],
        nav,
        buttons,
        style,
        rows: Vec::new(),
        tray,
        hidden: hidden && tray_ready,
        keep_running: tray_ready,
        smoke_maximized: false,
        smoke_reopening: false,
        smoke_painted: std::cell::Cell::new(false),
        update: None,
        update_result: None,
        last_update_check: None,
        update_feedback: None,
        install_result: None,
    });
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut State) as isize);
    if let Some(dir) = capture {
        let result = capture_pages(hwnd, &mut state, &dir);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
        drop(state);
        DeleteObject(background);
        return result;
    }
    layout(hwnd, &state);
    refresh(hwnd, &mut state);
    SetTimer(hwnd, 1, 1000, None);
    if smoke {
        SetTimer(hwnd, 2, 150, None);
    }
    if !state.hidden {
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
    }

    let mut msg: MSG = std::mem::zeroed();
    let result = loop {
        match GetMessageW(&mut msg, null_mut(), 0, 0) {
            -1 => break Err(std::io::Error::last_os_error().to_string()),
            0 => break Ok(()),
            _ if IsDialogMessageW(hwnd, &msg) == 0 => {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            _ => {}
        }
    };
    Shell_NotifyIconW(NIM_DELETE, &state.tray);
    result?;
    if smoke && !state.smoke_painted.get() {
        return Err("The Windows window did not repaint after reopening".into());
    }
    Ok(())
}

/// Render the window into a PNG through WM_PRINT (the same path the
/// controls use to paint themselves). Works while the window is hidden.
unsafe fn capture(hwnd: HWND, path: &std::path::Path) -> Result<(), String> {
    let mut window = RECT::default();
    let mut client = RECT::default();
    GetWindowRect(hwnd, &mut window);
    GetClientRect(hwnd, &mut client);
    let mut origin = POINT::default();
    ClientToScreen(hwnd, &mut origin);
    let (w, h) = (client.right, client.bottom);
    let screen = GetDC(null_mut());
    let full = CreateCompatibleDC(screen);
    let full_bitmap = CreateCompatibleBitmap(
        screen,
        window.right - window.left,
        window.bottom - window.top,
    );
    let out = CreateCompatibleDC(screen);
    let out_bitmap = CreateCompatibleBitmap(screen, w, h);
    ReleaseDC(null_mut(), screen);
    let old_full = SelectObject(full, full_bitmap);
    let old_out = SelectObject(out, out_bitmap);
    SendMessageW(
        hwnd,
        WM_PRINT,
        full as usize,
        (PRF_CLIENT | PRF_CHILDREN | PRF_NONCLIENT | PRF_ERASEBKGND) as isize,
    );
    BitBlt(
        out,
        0,
        0,
        w,
        h,
        full,
        origin.x - window.left,
        origin.y - window.top,
        SRCCOPY,
    );
    SelectObject(full, old_full);
    SelectObject(out, old_out);
    let mut image = null_mut();
    let saved = gp::GdipCreateBitmapFromHBITMAP(out_bitmap, null_mut(), &mut image) == 0 && {
        let png = windows_sys::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
        let name = wide(&path.to_string_lossy());
        let ok = gp::GdipSaveImageToFile(image.cast(), name.as_ptr(), &png, null()) == 0;
        gp::GdipDisposeImage(image.cast());
        ok
    };
    DeleteObject(full_bitmap);
    DeleteObject(out_bitmap);
    DeleteDC(full);
    DeleteDC(out);
    if saved {
        Ok(())
    } else {
        Err(format!("Could not save {}", path.display()))
    }
}

/// Screenshot file names, the same in every language.
const CAPTURE_PAGES: [&str; 5] = ["folders", "devices", "activity", "restore", "settings"];

/// Render every page at a few client sizes (96 DPI units, scaled).
unsafe fn capture_pages(hwnd: HWND, s: &mut State, dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let sizes = [("", 1100, 700), ("-small", 820, 600), ("-large", 1920, 1040)];
    for (suffix, w, h) in sizes {
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: s.style.px(w),
            bottom: s.style.px(h),
        };
        AdjustWindowRectEx(&mut frame, WS_OVERLAPPEDWINDOW, 0, 0);
        SetWindowPos(
            hwnd,
            null_mut(),
            -32000,
            -32000,
            frame.right - frame.left,
            frame.bottom - frame.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        for (page, name) in CAPTURE_PAGES.iter().enumerate() {
            set_page(hwnd, s, page);
            layout(hwnd, s);
            capture(hwnd, &dir.join(format!("{name}{suffix}.png")))?;
            if !s.rows.is_empty() && page < 2 && suffix.is_empty() {
                // A selected, hovered row: the contextual buttons are enabled.
                SendMessageW(s.list, LB_SETCURSEL, s.rows.len().min(2) - 1, 0);
                if update_controls(s) {
                    layout(hwnd, s);
                }
                theme::HOVER.store(0, std::sync::atomic::Ordering::Relaxed);
                capture(hwnd, &dir.join(format!("{name}-selected.png")))?;
                theme::HOVER.store(-1, std::sync::atomic::Ordering::Relaxed);
                SendMessageW(s.list, LB_SETCURSEL, usize::MAX, 0);
                update_controls(s);
            }
        }
    }
    Ok(())
}

thread_local! {
    // Modal dialogs and window-position changes can dispatch paint messages
    // while a handler is holding the mutable window state.
    static MISSED_PAINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if let Some(state) = ptr.as_ref() {
        match msg {
            WM_PRINT => return DefWindowProcW(hwnd, msg, w, l),
            WM_PRINTCLIENT => {
                paint_window(hwnd, w as HDC, state);
                return 0;
            }
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                paint_window(hwnd, dc, state);
                if state.smoke_reopening && !dc.is_null() && IsWindowVisible(hwnd) != 0 {
                    state.smoke_painted.set(true);
                }
                EndPaint(hwnd, &paint);
                return 0;
            }
            WM_DRAWITEM => {
                draw_control(state, &*(l as *const DRAWITEMSTRUCT));
                return 1;
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN
            | WM_CTLCOLORSCROLLBAR | WM_CTLCOLORDLG => {
                return state.style.control_color(msg, w as HDC);
            }
            _ => {}
        }
    }
    match msg {
        // Painting covers the whole client area from a back buffer.
        WM_ERASEBKGND => return 1,
        // State detached by a running handler: remember to repaint after.
        WM_PAINT | WM_DRAWITEM | WM_PRINTCLIENT => {
            MISSED_PAINT.with(|m| m.set(true));
        }
        // Even while the state is detached (nested loops): never white.
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN
        | WM_CTLCOLORSCROLLBAR | WM_CTLCOLORDLG => {
            SetBkColor(w as HDC, cr(CARD));
            SetTextColor(w as HDC, cr(TEXT));
            return GetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND) as LRESULT;
        }
        _ => {}
    }
    if !matches!(
        msg,
        WM_DESTROY
            | WM_SIZE
            | WM_GETMINMAXINFO
            | SHOW_MESSAGE
            | ROW_MENU
            | WM_CLOSE
            | TRAY_MESSAGE
            | WM_TIMER
            | WM_COMMAND
    ) {
        return DefWindowProcW(hwnd, msg, w, l);
    }
    // Message boxes and the folder picker run nested message loops.
    // Temporarily detach the state so a nested dispatch cannot borrow it.
    if let Some(state) = ptr.as_mut() {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        MISSED_PAINT.with(|m| m.set(false));
        let result = handle(hwnd, msg, w, l, state);
        if IsWindow(hwnd) != 0 {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            if msg == SHOW_MESSAGE {
                // Show/restore may synchronously dispatch sizing and painting.
                // The window state must already be attached when that happens.
                ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });
                SetForegroundWindow(hwnd);
                redraw(hwnd);
                UpdateWindow(hwnd);
            } else if MISSED_PAINT.with(|m| m.replace(false)) {
                redraw(hwnd);
            }
        }
        return result;
    }
    DefWindowProcW(hwnd, msg, w, l)
}

unsafe fn handle(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, s: &mut State) -> LRESULT {
    let (id, code) = (w & 0xffff, (w >> 16) & 0xffff);
    match msg {
        WM_DESTROY => {
            PostQuitMessage(0);
        }
        WM_SIZE if w != SIZE_MINIMIZED as usize => {
            layout(hwnd, s);
        }
        WM_SIZE => {}
        WM_GETMINMAXINFO => {
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: s.style.px(820),
                y: s.style.px(620),
            };
        }
        WM_COMMAND if id == 70 && code == LBN_SELCHANGE as usize => {
            if update_controls(s) {
                layout(hwnd, s);
            } else {
                // The list header hint depends on the selection.
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_COMMAND if id == 70 && code == LBN_DBLCLK as usize => {
            if s.page == 0 {
                let key = selected(s).map(|row| row.key.clone()).unwrap_or_default();
                let result = if key.starts_with("offer ") {
                    action(hwnd, s, 1)
                } else if let Some(f) = s.snapshot.folders.iter().find(|f| f.id == key) {
                    open(&f.path);
                    Ok(())
                } else {
                    Ok(())
                };
                finish(hwnd, s, result);
            }
        }
        WM_COMMAND if id == 71 && (code == EN_SETFOCUS as usize || code == EN_KILLFOCUS as usize) => {
            // The field outline follows the keyboard focus.
            InvalidateRect(hwnd, null(), 0);
        }
        // Enter in the invitation code field.
        WM_COMMAND if id == IDOK as usize && s.page == 1 && GetFocus() == s.input => {
            let result = action(hwnd, s, 2);
            finish(hwnd, s, result);
        }
        ROW_MENU => {
            let row = s.rows.get(w).cloned();
            if let Some(row) = row {
                let at = row_menu_point(s.list, w, l, s.style.dpi);
                let result = row_menu(hwnd, s, &row, at);
                finish(hwnd, s, result);
            }
        }
        SHOW_MESSAGE => {
            s.hidden = false;
            // Paint the last snapshot immediately. The normal timer refreshes
            // the snapshot after the window has been shown.
        }
        WM_CLOSE if s.keep_running => {
            s.hidden = true;
            ShowWindow(hwnd, SW_HIDE);
        }
        WM_CLOSE => quit(hwnd),
        TRAY_MESSAGE if l as u32 == WM_LBUTTONUP || l as u32 == WM_LBUTTONDBLCLK => {
            PostMessageW(hwnd, SHOW_MESSAGE, 0, 0);
        }
        TRAY_MESSAGE if l as u32 == WM_RBUTTONUP => {
            let mut point: POINT = std::mem::zeroed();
            GetCursorPos(&mut point);
            SetForegroundWindow(hwnd);
            let choice = popup(
                hwnd,
                point,
                &[
                    Entry::Item(1, tr!("Open RustSync", "Mở RustSync").into()),
                    Entry::Item(2, tr!("Quit", "Thoát").into()),
                ],
            );
            match choice {
                Some(1) => {
                    PostMessageW(hwnd, SHOW_MESSAGE, 0, 0);
                }
                Some(2) => quit(hwnd),
                _ => {}
            }
        }
        WM_TIMER if w == 2 => {
            if s.page < PAGES.len() - 1 {
                set_page(hwnd, s, s.page + 1);
            } else if !s.smoke_maximized {
                s.smoke_maximized = true;
                PostMessageW(hwnd, WM_SYSCOMMAND, SC_MAXIMIZE as usize, 0);
            } else if !s.smoke_reopening {
                s.smoke_reopening = true;
                s.hidden = true;
                ShowWindow(hwnd, SW_HIDE);
                PostMessageW(hwnd, SHOW_MESSAGE, 0, 0);
            } else {
                quit(hwnd);
            }
        }
        WM_TIMER if w == 1 => {
            check_update(s, false);
            poll_install(hwnd, s);
            if !s.hidden {
                refresh(hwnd, s);
            }
        }
        WM_COMMAND if code == BN_CLICKED as usize => match id {
            100..=104 => set_page(hwnd, s, id - 100),
            200..=204 => {
                let result = action(hwnd, s, id - 200);
                finish(hwnd, s, result);
            }
            _ => {}
        },
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

/// After a user action: report errors, then show the new state.
unsafe fn finish(hwnd: HWND, s: &mut State, result: Result<(), String>) {
    if let Err(message) = result {
        message_box(hwnd, &message, MB_ICONWARNING);
    }
    refresh(hwnd, s);
    redraw(hwnd);
}

unsafe fn quit(hwnd: HWND) {
    DestroyWindow(hwnd);
    // The window procedure detaches its state during nested dispatch.
    PostQuitMessage(0);
}

/// Switch pages with drawing suspended, so hiding and showing the controls
/// paints once instead of flashing.
unsafe fn set_page(hwnd: HWND, s: &mut State, page: usize) {
    let visible = IsWindowVisible(hwnd) != 0;
    if visible {
        SendMessageW(hwnd, WM_SETREDRAW, 0, 0);
    }
    s.page = page;
    s.rows.clear();
    SendMessageW(s.list, LB_RESETCONTENT, 0, 0);
    refresh(hwnd, s);
    if visible {
        SendMessageW(hwnd, WM_SETREDRAW, 1, 0);
        RedrawWindow(
            hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME,
        );
    }
}

fn folder_status(state: &FolderState) -> (String, Tone) {
    match state {
        FolderState::UpToDate => (tr!("Up to date", "Đã đồng bộ").into(), Tone::Good),
        FolderState::Scanning => (tr!("Scanning", "Đang quét").into(), Tone::Info),
        FolderState::Syncing => (tr!("Syncing", "Đang đồng bộ").into(), Tone::Info),
        FolderState::Waiting => (
            tr!("Waiting for device", "Đang chờ thiết bị").into(),
            Tone::Neutral,
        ),
        FolderState::Paused => (tr!("Paused", "Đã tạm dừng").into(), Tone::Warn),
        FolderState::NeedsConfirm(n) => (
            format!("{} ({n})", tr!("Review deletions", "Cần duyệt thao tác xóa")),
            Tone::Warn,
        ),
        FolderState::Error(_) => (tr!("Error", "Lỗi").into(), Tone::Bad),
    }
}

fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

unsafe fn refresh(hwnd: HWND, s: &mut State) {
    s.snapshot = s.node.snapshot();
    let snapshot = &s.snapshot;
    let mut rows = Vec::new();
    let summary;
    match s.page {
        0 => {
            for offer in &snapshot.offers {
                let mut row = Row::new(
                    offer.label.clone(),
                    format!("offer {}/{}", offer.folder_id, offer.device_id),
                    G_SHARE,
                );
                row.status = tr!("Invitation", "Lời mời").into();
                row.tone = Tone::Accent;
                row.meta = format!(
                    "{} {}",
                    tr!("Shared by", "Được chia sẻ bởi"),
                    offer.device_name
                );
                row.more = true;
                rows.push(row);
            }
            for f in &snapshot.folders {
                let mut row = Row::new(f.label.clone(), f.id.clone(), G_FOLDER);
                (row.status, row.tone) = folder_status(&f.state);
                let mut meta = vec![count(f.files, tr!("file", "tệp"), tr!("files", "tệp"))];
                match &f.state {
                    FolderState::Error(e) => meta.push(e.clone()),
                    _ if f.devices.is_empty() => {
                        meta.push(tr!("Not shared", "Chưa chia sẻ").into())
                    }
                    _ => meta.push(count(
                        f.devices.len() as u64,
                        tr!("device", "thiết bị"),
                        tr!("devices", "thiết bị"),
                    )),
                }
                row.meta = meta.join("  ·  ");
                row.path = f.path.clone();
                row.more = true;
                rows.push(row);
            }
            summary = String::new();
        }
        1 => {
            for d in &snapshot.devices {
                let mut row = Row::new(d.name.clone(), d.id.clone(), G_DEVICE);
                let (status, tone) = if !d.online {
                    (tr!("Offline", "Ngoại tuyến"), Tone::Neutral)
                } else if d.link == "relay" {
                    (tr!("Relay", "Qua relay"), Tone::Info)
                } else {
                    (tr!("Direct", "Trực tiếp"), Tone::Good)
                };
                (row.status, row.tone) = (status.into(), tone);
                row.meta = format!(
                    "{}  ·  {}",
                    d.short,
                    count(
                        d.folders as u64,
                        tr!("shared folder", "thư mục chia sẻ"),
                        tr!("shared folders", "thư mục chia sẻ")
                    )
                );
                row.more = true;
                rows.push(row);
            }
            summary = match &snapshot.pairing {
                PairingView::Hosting { code, .. } => {
                    format!("{} {code}", tr!("Invitation code", "Mã ghép đôi"))
                }
                PairingView::Joining => {
                    tr!("Connecting to the other device…", "Đang kết nối thiết bị…").into()
                }
                PairingView::Done { device } => {
                    format!("{} {device}", tr!("Paired with", "Đã ghép đôi với"))
                }
                PairingView::Failed(e) => e.clone(),
                PairingView::Idle => tr!(
                    "Generate a code on one device and enter it on the other.",
                    "Tạo mã trên một thiết bị rồi nhập mã trên thiết bị còn lại."
                )
                .into(),
            };
        }
        2 => {
            use rustsync_net::EventKind;
            for event in &snapshot.events {
                let (kind, tone, glyph) = match event.kind {
                    EventKind::Added => (tr!("Added", "Đã thêm"), Tone::Good, G_ADD),
                    EventKind::Updated => (tr!("Updated", "Đã cập nhật"), Tone::Info, G_SYNC),
                    EventKind::Deleted => (tr!("Deleted", "Đã xóa"), Tone::Warn, G_DELETE),
                    EventKind::Conflict => {
                        (tr!("Conflict copy", "Bản xung đột"), Tone::Warn, G_FILE)
                    }
                    EventKind::Error => (tr!("Error", "Lỗi"), Tone::Bad, G_ERROR),
                    EventKind::Connected => {
                        (tr!("Connected", "Đã kết nối"), Tone::Good, G_LINK)
                    }
                    EventKind::Disconnected => (
                        tr!("Disconnected", "Đã ngắt kết nối"),
                        Tone::Neutral,
                        G_LINK,
                    ),
                    EventKind::Paired => (tr!("Paired", "Đã ghép đôi"), Tone::Accent, G_DEVICE),
                };
                let parts: Vec<&str> = [&event.path, &event.device, &event.folder, &event.detail]
                    .into_iter()
                    .map(String::as_str)
                    .filter(|part| !part.is_empty())
                    .collect();
                let name = parts.first().copied().unwrap_or(kind);
                let mut row = Row::new(name.into(), String::new(), glyph);
                row.status = kind.into();
                row.tone = tone;
                row.meta = parts.iter().skip(1).copied().collect::<Vec<_>>().join("  ·  ");
                rows.push(row);
            }
            summary = String::new();
        }
        3 => {
            for item in s.node.trash() {
                let mut row = Row::new(
                    item.path.clone(),
                    format!("{}/{}/{}", item.folder_id, item.day, item.path),
                    if item.is_dir { G_FOLDER } else { G_FILE },
                );
                row.meta = format!("{}  ·  {}", item.folder, item.day);
                rows.push(row);
            }
            summary = String::new();
        }
        _ => {
            summary = s.update_feedback.clone().unwrap_or_else(|| {
                tr!(
                    "Check GitHub for a newer version.",
                    "Kiểm tra phiên bản mới trên GitHub."
                )
                .into()
            });
        }
    }
    let mut changed = s.summary != summary;
    s.summary = summary;
    if rows != s.rows {
        let selected = selected(s).map(|row| row.key.clone());
        let scroll = SendMessageW(s.list, LB_GETTOPINDEX, 0, 0);
        let visible = IsWindowVisible(s.list) != 0;
        if visible {
            SendMessageW(s.list, WM_SETREDRAW, 0, 0);
        }
        SendMessageW(s.list, LB_RESETCONTENT, 0, 0);
        for row in &rows {
            let accessible = [&row.name, &row.status, &row.meta, &row.path]
                .into_iter()
                .filter(|part| !part.is_empty())
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" — ");
            SendMessageW(s.list, LB_ADDSTRING, 0, wide(&accessible).as_ptr() as isize);
        }
        if let Some(i) = selected
            .filter(|key| !key.is_empty())
            .and_then(|key| rows.iter().position(|r| r.key == key))
        {
            SendMessageW(s.list, LB_SETCURSEL, i, 0);
        }
        if scroll >= 0 {
            SendMessageW(s.list, LB_SETTOPINDEX, scroll as usize, 0);
        }
        s.rows = rows;
        if visible {
            SendMessageW(s.list, WM_SETREDRAW, 1, 0);
            InvalidateRect(s.list, null(), 0);
        }
        changed = true;
    }
    if update_controls(s) {
        changed = true;
    }
    if changed {
        layout(hwnd, s);
    }
}

unsafe fn selected(s: &State) -> Option<&Row> {
    s.rows
        .get(SendMessageW(s.list, LB_GETCURSEL, 0, 0) as usize)
}

/// Labels of the five command buttons on the current page; empty = hidden.
/// 0–3 are page actions, 4 is the empty-state action.
unsafe fn labels(s: &State) -> [&'static str; 5] {
    let selected = selected(s);
    match s.page {
        0 => [
            tr!("Add folder", "Thêm thư mục"),
            if selected.is_some_and(|row| row.key.starts_with("offer ")) {
                tr!("Accept", "Nhận")
            } else {
                tr!("Share", "Chia sẻ")
            },
            tr!("Manage", "Quản lý"),
            tr!("Sync now", "Đồng bộ ngay"),
            tr!("Add folder", "Thêm thư mục"),
        ],
        1 => [
            tr!("Generate code", "Tạo mã"),
            tr!("Copy code", "Sao chép mã"),
            tr!("Join with code", "Ghép bằng mã"),
            tr!("Forget device", "Quên thiết bị"),
            tr!("Generate code", "Tạo mã"),
        ],
        2 => [
            "",
            "",
            "",
            "",
            if s.snapshot.folders.is_empty() {
                tr!("Add folder", "Thêm thư mục")
            } else {
                tr!("Sync now", "Đồng bộ ngay")
            },
        ],
        3 => [
            tr!("Restore", "Khôi phục"),
            "",
            "",
            "",
            tr!("View activity", "Xem hoạt động"),
        ],
        _ => [
            "English",
            "Tiếng Việt",
            tr!("Check for updates", "Kiểm tra bản mới"),
            tr!("Update now", "Cập nhật ngay"),
            "",
        ],
    }
}

unsafe fn show(hwnd: HWND, visible: bool) {
    let shown = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE != 0;
    if shown != visible {
        ShowWindow(hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
    }
}

/// Sync labels, enabled state and visibility of the controls with the page
/// and selection. Returns true when the layout must be recomputed.
unsafe fn update_controls(s: &mut State) -> bool {
    let labels = labels(s);
    let any = selected(s).is_some();
    let empty = s.rows.is_empty();
    let hosting = matches!(s.snapshot.pairing, PairingView::Hosting { .. });
    for (i, button) in s.buttons.iter().enumerate() {
        let enabled = match (s.page, i) {
            (0, 1 | 2) | (1, 3) | (3, 0) => any,
            (0, 3) => !s.snapshot.folders.is_empty(),
            (1, 1) => hosting,
            _ => true,
        };
        let visible = !labels[i].is_empty()
            && match (s.page, i) {
                (4, _) => true,
                (_, 4) => empty,
                (1, 1) => hosting,
                (0, 1..=3) | (1, 3) | (3, 0) => !empty,
                _ => true,
            };
        if read(*button) != labels[i] {
            label(*button, labels[i]);
            InvalidateRect(*button, null(), 0);
        }
        if enabled != (IsWindowEnabled(*button) != 0) {
            EnableWindow(*button, enabled as i32);
            InvalidateRect(*button, null(), 0);
        }
        show(*button, visible);
    }
    show(s.list, !empty && s.page != 4);
    show(s.input, s.page == 1);
    let changed = s.controls != labels;
    s.controls = labels;
    changed
}

unsafe fn set_pairing_hint(input: HWND) {
    SendMessageW(
        input,
        EM_SETCUEBANNER,
        1,
        wide(tr!("Paste an invitation code", "Dán mã ghép đôi")).as_ptr() as isize,
    );
}

enum Entry {
    Item(usize, String),
    Separator,
    Sub(String, Vec<(usize, String)>),
}

/// A popup menu at `at` (screen coordinates); returns the chosen id.
unsafe fn popup(hwnd: HWND, at: POINT, entries: &[Entry]) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    let text = |name: &str| wide(&name.replace('&', "&&"));
    let menu = CreatePopupMenu();
    for entry in entries {
        match entry {
            Entry::Item(id, name) => {
                AppendMenuW(menu, MF_STRING, *id, text(name).as_ptr());
            }
            Entry::Separator => {
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
            }
            Entry::Sub(name, items) => {
                let sub = CreatePopupMenu();
                for (id, item) in items {
                    AppendMenuW(sub, MF_STRING, *id, text(item).as_ptr());
                }
                AppendMenuW(menu, MF_POPUP, sub as usize, text(name).as_ptr());
            }
        }
    }
    let choice = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN,
        at.x,
        at.y,
        0,
        hwnd,
        null(),
    );
    DestroyMenu(menu);
    (choice > 0).then_some(choice as usize)
}

/// Screen point just under a button, for its menu.
unsafe fn below(button: HWND) -> POINT {
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(button, &mut r);
    POINT {
        x: r.left,
        y: r.bottom + 4,
    }
}

unsafe fn choose_folder(hwnd: HWND, prompt: &str) -> Option<PathBuf> {
    let mut info: BROWSEINFOW = std::mem::zeroed();
    info.hwndOwner = hwnd;
    let prompt = wide(prompt);
    info.lpszTitle = prompt.as_ptr();
    info.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
    let id = SHBrowseForFolderW(&info);
    if id.is_null() {
        return None;
    }
    let mut path = [0u16; 260];
    let ok = SHGetPathFromIDListW(id, path.as_mut_ptr()) != 0;
    CoTaskMemFree(id.cast());
    ok.then(|| {
        PathBuf::from(OsString::from_wide(
            &path[..path.iter().position(|&c| c == 0).unwrap_or(path.len())],
        ))
    })
}

unsafe fn message_box(hwnd: HWND, text: &str, flags: u32) -> i32 {
    MessageBoxW(hwnd, wide(text).as_ptr(), wide("RustSync").as_ptr(), flags)
}

unsafe fn open(target: &str) {
    ShellExecuteW(
        null_mut(),
        wide("open").as_ptr(),
        wide(target).as_ptr(),
        null(),
        null(),
        SW_SHOWNORMAL,
    );
}

unsafe fn copy(hwnd: HWND, text: &str) -> Result<(), String> {
    let text = wide(text);
    if OpenClipboard(hwnd) == 0 {
        return Err(tr!("Clipboard is busy.", "Clipboard đang bận.").into());
    }
    let result = (|| {
        let memory = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
        if memory.is_null() {
            return Err("Could not allocate clipboard data".into());
        }
        let ptr = GlobalLock(memory) as *mut u16;
        if ptr.is_null() {
            GlobalFree(memory);
            return Err("Could not lock clipboard data".into());
        }
        std::ptr::copy_nonoverlapping(text.as_ptr(), ptr, text.len());
        GlobalUnlock(memory);
        EmptyClipboard();
        if SetClipboardData(13, memory).is_null() {
            GlobalFree(memory);
            return Err("Could not copy pairing code".into());
        }
        Ok(())
    })();
    CloseClipboard();
    result
}

fn err(e: rustsync_net::anyhow::Error) -> String {
    format!("{e:#}")
}

fn offer_key(key: &str) -> Option<(&str, &str)> {
    key.strip_prefix("offer ").and_then(|v| v.split_once('/'))
}

unsafe fn accept_offer(hwnd: HWND, s: &State, folder: &str, device: &str) -> Result<(), String> {
    if let Some(path) = choose_folder(
        hwnd,
        tr!("Choose where to save the shared folder", "Chọn nơi lưu thư mục được chia sẻ"),
    ) {
        s.node.accept_offer(folder, device, &path).map_err(err)?;
    }
    Ok(())
}

/// Device entries for sharing a folder: toggles sharing on pick.
fn share_entries(s: &State, folder: &rustsync_net::FolderView) -> Vec<(usize, String)> {
    s.snapshot
        .devices
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let action = if folder.devices.contains(&d.id) {
                tr!("Stop sharing with", "Ngừng chia sẻ với")
            } else {
                tr!("Share with", "Chia sẻ với")
            };
            (100 + i, format!("{action} {}", d.name))
        })
        .collect()
}

unsafe fn toggle_share(s: &State, folder: &rustsync_net::FolderView, i: usize) -> Result<(), String> {
    let device = &s.snapshot.devices[i].id;
    s.node
        .share_folder(&folder.id, device, !folder.devices.contains(device))
        .map_err(err)
}

/// The menu of a list row (the "…" button, right click, or "Manage").
unsafe fn row_menu(hwnd: HWND, s: &mut State, row: &Row, at: POINT) -> Result<(), String> {
    let key = row.key.as_str();
    match s.page {
        0 => {
            if let Some((folder, device)) = offer_key(key) {
                let entries = [
                    Entry::Item(1, tr!("Accept share…", "Nhận chia sẻ…").into()),
                    Entry::Item(2, tr!("Dismiss offer", "Bỏ qua lời mời").into()),
                ];
                match popup(hwnd, at, &entries) {
                    Some(1) => accept_offer(hwnd, s, folder, device)?,
                    Some(2) => s.node.ignore_offer(folder, device).map_err(err)?,
                    _ => {}
                }
                return Ok(());
            }
            let Some(f) = s.snapshot.folders.iter().find(|f| f.id == key).cloned() else {
                return Ok(());
            };
            let paused = f.state == FolderState::Paused;
            let mut entries = vec![
                Entry::Item(1, tr!("Open folder", "Mở thư mục").into()),
                Entry::Item(2, tr!("Sync now", "Đồng bộ ngay").into()),
                Entry::Item(
                    3,
                    if paused {
                        tr!("Resume sync", "Tiếp tục đồng bộ")
                    } else {
                        tr!("Pause sync", "Tạm dừng đồng bộ")
                    }
                    .into(),
                ),
            ];
            if !s.snapshot.devices.is_empty() {
                entries.push(Entry::Sub(
                    tr!("Share with device", "Chia sẻ với thiết bị").into(),
                    share_entries(s, &f),
                ));
            }
            entries.push(Entry::Item(
                4,
                tr!("View sync errors", "Xem lỗi đồng bộ").into(),
            ));
            if matches!(f.state, FolderState::NeedsConfirm(_)) {
                entries.push(Entry::Item(
                    5,
                    tr!("Approve synced deletions", "Duyệt thao tác xóa").into(),
                ));
            }
            entries.push(Entry::Separator);
            entries.push(Entry::Item(
                6,
                tr!("Stop syncing folder", "Bỏ đồng bộ thư mục").into(),
            ));
            let node = &s.node;
            match popup(hwnd, at, &entries) {
                Some(1) => open(&f.path),
                Some(2) => node.rescan(Some(key)),
                Some(3) => node.pause_folder(key, !paused).map_err(err)?,
                Some(4) => {
                    let details = f
                        .errors
                        .iter()
                        .take(12)
                        .map(|p| format!("{} — {}", p.path, p.error))
                        .collect::<Vec<_>>()
                        .join("\n");
                    message_box(
                        hwnd,
                        if details.is_empty() {
                            tr!("No file errors.", "Không có lỗi tệp.")
                        } else {
                            &details
                        },
                        MB_OK,
                    );
                }
                Some(5)
                    if message_box(
                        hwnd,
                        tr!(
                            "Move these files to the restore bin?",
                            "Chuyển các tệp vào thùng khôi phục?"
                        ),
                        MB_YESNO | MB_DEFBUTTON2,
                    ) == IDYES =>
                {
                    node.allow_deletions(key)
                }
                Some(6)
                    if message_box(
                        hwnd,
                        tr!(
                            "Stop syncing this folder? Files stay on this device.",
                            "Ngừng đồng bộ thư mục này? Tệp vẫn được giữ trên máy."
                        ),
                        MB_YESNO | MB_DEFBUTTON2,
                    ) == IDYES =>
                {
                    node.remove_folder(key).map_err(err)?
                }
                Some(i) if i >= 100 => toggle_share(s, &f, i - 100)?,
                _ => {}
            }
        }
        1 => {
            let entries = [Entry::Item(1, tr!("Forget device", "Quên thiết bị").into())];
            if popup(hwnd, at, &entries) == Some(1) {
                forget_device(hwnd, s, key)?;
            }
        }
        3 => {
            let entries = [Entry::Item(1, tr!("Restore file", "Khôi phục tệp").into())];
            if popup(hwnd, at, &entries) == Some(1) {
                restore(s, key)?;
            }
        }
        _ => {}
    }
    Ok(())
}

unsafe fn forget_device(hwnd: HWND, s: &State, key: &str) -> Result<(), String> {
    if message_box(
        hwnd,
        tr!(
            "Forget this device and end its folder shares?",
            "Quên thiết bị này và ngừng chia sẻ thư mục với nó?"
        ),
        MB_YESNO | MB_DEFBUTTON2,
    ) == IDYES
    {
        s.node.remove_device(key).map_err(err)?;
    }
    Ok(())
}

fn restore(s: &State, key: &str) -> Result<(), String> {
    if let [folder, day, path] = key.splitn(3, '/').collect::<Vec<_>>().as_slice() {
        s.node.restore(folder, day, path).map_err(err)?;
    }
    Ok(())
}

unsafe fn add_folder(hwnd: HWND, s: &State) -> Result<(), String> {
    if let Some(path) = choose_folder(hwnd, tr!("Choose a folder to sync", "Chọn thư mục để đồng bộ")) {
        s.node.add_folder(&path, None).map_err(err)?;
    }
    Ok(())
}

unsafe fn action(hwnd: HWND, s: &mut State, button: usize) -> Result<(), String> {
    let row = selected(s)
        .filter(|row| !row.key.is_empty())
        .cloned()
        .ok_or_else(|| tr!("Select a row first.", "Hãy chọn một dòng trước.").to_owned());
    match (s.page, button) {
        (0, 0 | 4) => add_folder(hwnd, s)?,
        (0, 1) => {
            let row = row?;
            if let Some((folder, device)) = offer_key(&row.key) {
                accept_offer(hwnd, s, folder, device)?;
            } else if let Some(folder) = s.snapshot.folders.iter().find(|f| f.id == row.key) {
                if s.snapshot.devices.is_empty() {
                    return Err(tr!("Pair a device first.", "Hãy ghép đôi thiết bị trước.").into());
                }
                let entries: Vec<_> = share_entries(s, folder)
                    .into_iter()
                    .map(|(id, name)| Entry::Item(id, name))
                    .collect();
                if let Some(i) = popup(hwnd, below(s.buttons[1]), &entries) {
                    toggle_share(s, folder, i - 100)?;
                }
            }
        }
        (0, 2) => {
            let row = row?;
            row_menu(hwnd, s, &row, below(s.buttons[2]))?;
        }
        (0, 3) => s.node.rescan(
            selected(s)
                .map(|r| r.key.as_str())
                .filter(|id| !id.starts_with("offer ")),
        ),
        (1, 0 | 4) => {
            s.node.start_pairing().map_err(err)?;
        }
        (1, 1) => match &s.snapshot.pairing {
            PairingView::Hosting { code, .. } => copy(hwnd, code)?,
            _ => return Err(tr!("Generate a code first.", "Hãy tạo mã trước.").into()),
        },
        (1, 2) => {
            let code = read(s.input);
            if code.trim().is_empty() {
                SetFocus(s.input);
                return Err(tr!(
                    "Paste the invitation code from your other device first.",
                    "Hãy dán mã ghép đôi từ thiết bị còn lại trước."
                )
                .into());
            }
            s.node.join_pairing(code.trim()).map_err(err)?;
            label(s.input, "");
        }
        (1, 3) => forget_device(hwnd, s, &row?.key)?,
        (2, 4) if s.snapshot.folders.is_empty() => add_folder(hwnd, s)?,
        (2, 4) => s.node.rescan(None),
        (3, 0) => restore(s, &row?.key)?,
        (3, 4) => set_page(hwnd, s, 2),
        (4, 0 | 1) => {
            let lang = if button == 0 { "en" } else { "vi" };
            s.node.set_setting("lang", lang).map_err(err)?;
            crate::i18n::apply(lang);
            set_pairing_hint(s.input);
            for (i, control) in s.nav.iter().enumerate() {
                label(*control, title(i));
            }
            s.update_feedback = None;
            InvalidateRect(hwnd, null(), 0);
        }
        (4, 2) => check_update(s, true),
        (4, 3) => install_update(hwnd, s),
        _ => {}
    }
    Ok(())
}

unsafe fn install_update(hwnd: HWND, s: &mut State) {
    if s.install_result.is_some() {
        return;
    }
    let Some(update) = s.update.clone() else {
        // No release known yet: check first, the button installs next time.
        check_update(s, true);
        return;
    };
    if update.download.is_none() || update.sha256.is_none() {
        let url = Some(update.page.as_str())
            .filter(|u| u.starts_with("https://github.com/tuancris/rustsync/releases/"))
            .unwrap_or("https://github.com/tuancris/rustsync/releases");
        open(url);
        return;
    }
    s.update_feedback = Some(format!(
        "{} v{}…",
        tr!("Downloading and installing", "Đang tải và cài đặt"),
        update.version
    ));
    let (send, recv) = channel();
    s.install_result = Some(recv);
    std::thread::spawn(move || {
        let _ = send.send(crate::sys::install_update(&update));
    });
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn poll_install(hwnd: HWND, s: &mut State) {
    let Some(receiver) = &s.install_result else {
        return;
    };
    let Ok(result) = receiver.try_recv() else {
        return;
    };
    s.install_result = None;
    match result {
        // The installer (or the swapped portable exe) starts the new version.
        Ok(()) => quit(hwnd),
        Err(e) => {
            s.update_feedback = Some(format!(
                "{} {e}",
                tr!("Update failed.", "Cập nhật thất bại.")
            ));
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

fn check_update(s: &mut State, manual: bool) {
    if let Some(receiver) = &s.update_result {
        let Ok(result) = receiver.try_recv() else {
            return;
        };
        s.update_result = None;
        match result {
            Ok(Some(update)) => {
                let note = format!(
                    "{} v{}",
                    tr!("Update available", "Có bản cập nhật"),
                    update.version
                );
                if s.update.as_ref().map(|last| &last.version) != Some(&update.version)
                    && s.keep_running
                {
                    let mut data = s.tray;
                    data.uFlags = NIF_INFO;
                    let msg = wide(&note);
                    data.szInfo[..msg.len()].copy_from_slice(&msg);
                    data.szInfoTitle[..9].copy_from_slice(&wide("RustSync"));
                    notify_tray(&data);
                }
                s.update_feedback = Some(note);
                s.update = Some(update);
            }
            Ok(None) => {
                s.update_feedback = Some(
                    tr!(
                        "You have the latest version.",
                        "Bạn đang dùng bản mới nhất."
                    )
                    .into(),
                )
            }
            Err(e) => {
                s.update_feedback = Some(format!(
                    "{} {e}",
                    tr!("Update check failed.", "Không kiểm tra được bản cập nhật.")
                ))
            }
        }
        return;
    }
    if manual
        || s.last_update_check
            .is_none_or(|time| time.elapsed().as_secs() >= crate::updates::CHECK_EVERY_SECS)
    {
        let (send, recv) = channel();
        s.update_result = Some(recv);
        s.last_update_check = Some(std::time::Instant::now());
        if manual {
            s.update_feedback =
                Some(tr!("Checking for updates…", "Đang kiểm tra bản cập nhật…").into());
        }
        std::thread::spawn(move || {
            let _ = send.send(crate::updates::check());
        });
    }
}

fn notify_tray(data: &NOTIFYICONDATAW) {
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, data);
    }
}
