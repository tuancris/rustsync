use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{channel, Receiver};

use rustsync_net::{FolderState, Node, PairingView, Snapshot};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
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
const PAGES: [(&str, &str); 5] = [
    ("Folders", "Thư mục"),
    ("Devices", "Thiết bị"),
    ("Activity", "Hoạt động"),
    ("Restore", "Khôi phục"),
    ("Settings", "Cài đặt"),
];

#[derive(Clone, PartialEq)]
struct Row {
    name: String,
    detail: String,
    key: String,
}

struct State {
    node: Node,
    page: usize,
    list: HWND,
    input: HWND,
    summary_text: HWND,
    summary: String,
    controls: [&'static str; 4],
    nav: [HWND; 5],
    buttons: [HWND; 4],
    style: Style,
    rows: Vec<Row>,
    snapshot: Snapshot,
    tray: NOTIFYICONDATAW,
    hidden: bool,
    keep_running: bool,
    update: Option<crate::updates::Update>,
    update_result: Option<Receiver<Result<Option<crate::updates::Update>, String>>>,
    last_update_check: Option<std::time::Instant>,
    update_feedback: Option<String>,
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
        !hwnd.is_null() && PostMessageW(hwnd, SHOW_MESSAGE, 0, 0) != 0
    }
}

pub fn run(node: Node, hidden: bool, smoke: bool) -> Result<(), String> {
    unsafe {
        let ole = OleInitialize(null());
        let result = run_window(node, hidden, smoke);
        if ole >= 0 {
            OleUninitialize();
        }
        result
    }
}

unsafe fn run_window(node: Node, hidden: bool, smoke: bool) -> Result<(), String> {
    let instance = GetModuleHandleW(null());
    let class = window_class();
    let icon = LoadIconW(instance, 1usize as *const u16);
    let info = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hIcon: icon,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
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
            WS_CHILD | style,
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
    let summary_text = create("STATIC", "", 0, 72);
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
    if [list, input, summary_text]
        .into_iter()
        .chain(nav)
        .chain(buttons)
        .any(|control| control.is_null())
    {
        DestroyWindow(hwnd);
        return Err("Could not create the RustSync window controls".into());
    }
    for control in [list, input, summary_text]
        .into_iter()
        .chain(nav)
        .chain(buttons)
    {
        SendMessageW(control, WM_SETFONT, style.font as usize, 0);
    }
    for button in nav.into_iter().chain(buttons) {
        SetWindowSubclass(button, Some(hover), 1, 0);
    }
    SendMessageW(list, LB_SETITEMHEIGHT, 0, style.px(56) as isize);
    SendMessageW(input, EM_LIMITTEXT, 128, 0);
    set_pairing_hint(input);
    SendMessageW(
        input,
        EM_SETMARGINS,
        EC_LEFTMARGIN as usize | EC_RIGHTMARGIN as usize,
        (style.px(10) | (style.px(10) << 16)) as isize,
    );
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
    let tray_ready = Shell_NotifyIconW(NIM_ADD, &tray) != 0;
    let mut state = Box::new(State {
        snapshot: node.snapshot(),
        node,
        page: 0,
        list,
        input,
        summary_text,
        summary: String::new(),
        controls: [""; 4],
        nav,
        buttons,
        style,
        rows: Vec::new(),
        tray,
        hidden: hidden && tray_ready,
        keep_running: tray_ready,
        update: None,
        update_result: None,
        last_update_check: None,
        update_feedback: None,
    });
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut State) as isize);
    layout(hwnd, &state);
    refresh(hwnd, &mut state);
    SetTimer(hwnd, 1, 1000, None);
    if smoke {
        SetTimer(hwnd, 2, 150, None);
    }
    if !state.hidden {
        ShowWindow(hwnd, SW_SHOW);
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
    result
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if let Some(state) = ptr.as_ref() {
        match msg {
            WM_PRINT => return DefWindowProcW(hwnd, msg, w, l),
            WM_PRINTCLIENT => {
                paint_client(hwnd, w as HDC, state);
                return 0;
            }
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                paint_client(hwnd, dc, state);
                EndPaint(hwnd, &paint);
                return 0;
            }
            WM_DRAWITEM => {
                draw_control(state, &*(l as *const DRAWITEMSTRUCT));
                return 1;
            }
            WM_ERASEBKGND => return 1,
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC => {
                let (color, brush) = if msg == WM_CTLCOLOREDIT {
                    (FIELD, state.style.field)
                } else {
                    (CARD, state.style.card)
                };
                SetBkColor(w as HDC, color);
                SetTextColor(
                    w as HDC,
                    if msg == WM_CTLCOLORSTATIC {
                        MUTED
                    } else {
                        TEXT
                    },
                );
                return brush as isize;
            }
            _ => {}
        }
    }
    if !matches!(
        msg,
        WM_DESTROY
            | WM_SIZE
            | WM_GETMINMAXINFO
            | SHOW_MESSAGE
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
        let result = handle(hwnd, msg, w, l, state);
        if IsWindow(hwnd) != 0 {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        }
        return result;
    }
    DefWindowProcW(hwnd, msg, w, l)
}

unsafe fn handle(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, s: &mut State) -> LRESULT {
    match msg {
        WM_DESTROY => {
            PostQuitMessage(0);
        }
        WM_SIZE => layout(hwnd, s),
        WM_GETMINMAXINFO => {
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: s.style.px(760),
                y: s.style.px(570),
            };
        }
        WM_COMMAND if (w & 0xffff) == 70 && (w >> 16) == LBN_SELCHANGE as usize => {
            update_controls(s);
        }
        SHOW_MESSAGE => {
            s.hidden = false;
            ShowWindow(hwnd, SW_RESTORE);
            layout(hwnd, s);
            SetForegroundWindow(hwnd);
            refresh(hwnd, s);
            redraw(hwnd, s);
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
            let menu = CreatePopupMenu();
            AppendMenuW(
                menu,
                MF_STRING,
                1,
                wide(tr!("Open RustSync", "Mở RustSync")).as_ptr(),
            );
            AppendMenuW(menu, MF_STRING, 2, wide(tr!("Quit", "Thoát")).as_ptr());
            let mut point: POINT = std::mem::zeroed();
            GetCursorPos(&mut point);
            SetForegroundWindow(hwnd);
            let choice = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                hwnd,
                null(),
            );
            DestroyMenu(menu);
            match choice {
                1 => {
                    PostMessageW(hwnd, SHOW_MESSAGE, 0, 0);
                }
                2 => quit(hwnd),
                _ => {}
            }
        }
        WM_TIMER if w == 2 => {
            if s.page == PAGES.len() - 1 {
                quit(hwnd);
            } else {
                set_page(hwnd, s, s.page + 1);
            }
        }
        WM_TIMER if w == 1 => {
            check_update(s, false);
            if !s.hidden {
                refresh(hwnd, s);
            }
        }
        WM_COMMAND if (w >> 16) == BN_CLICKED as usize => {
            let id = w & 0xffff;
            match id {
                100..=104 => set_page(hwnd, s, id - 100),
                200..=203 => {
                    if let Err(message) = action(hwnd, s, id - 200) {
                        message_box(hwnd, &message, MB_ICONWARNING);
                    }
                    refresh(hwnd, s);
                }
                _ => {}
            }
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

unsafe fn quit(hwnd: HWND) {
    DestroyWindow(hwnd);
    // The window procedure detaches its state during nested dispatch.
    PostQuitMessage(0);
}

unsafe fn set_page(hwnd: HWND, s: &mut State, page: usize) {
    s.page = page;
    s.rows.clear();
    SendMessageW(s.list, LB_RESETCONTENT, 0, 0);
    refresh(hwnd, s);
    layout(hwnd, s);
}

fn folder_status(state: &FolderState) -> String {
    match state {
        FolderState::UpToDate => tr!("Up to date", "Đã đồng bộ").into(),
        FolderState::Scanning => tr!("Scanning", "Đang quét").into(),
        FolderState::Syncing => tr!("Syncing", "Đang đồng bộ").into(),
        FolderState::Waiting => tr!("Waiting for device", "Đang chờ thiết bị").into(),
        FolderState::Paused => tr!("Paused", "Đã tạm dừng").into(),
        FolderState::NeedsConfirm(n) => {
            format!("{} {n}", tr!("Review deletions", "Cần duyệt thao tác xóa"))
        }
        FolderState::Error(e) => e.clone(),
    }
}

unsafe fn refresh(hwnd: HWND, s: &mut State) {
    s.snapshot = s.node.snapshot();
    let snapshot = &s.snapshot;
    let mut rows = Vec::new();
    let mut add = |name, detail, key| rows.push(Row { name, detail, key });
    let summary;
    let controls: [&str; 4] = match s.page {
        0 => {
            for offer in &snapshot.offers {
                add(
                    offer.label.clone(),
                    format!(
                        "{} · {}",
                        tr!("Share from", "Được chia sẻ bởi"),
                        offer.device_name
                    ),
                    format!("offer {}/{}", offer.folder_id, offer.device_id),
                );
            }
            for f in &snapshot.folders {
                add(
                    f.label.clone(),
                    format!(
                        "{} · {} {} · {}",
                        folder_status(&f.state),
                        f.files,
                        if f.files == 1 {
                            tr!("file", "tệp")
                        } else {
                            tr!("files", "tệp")
                        },
                        f.path
                    ),
                    f.id.clone(),
                );
            }
            summary = String::new();
            [
                tr!("Add folder", "Thêm thư mục"),
                tr!("Share / Accept", "Chia sẻ / Nhận"),
                tr!("Folder actions", "Tùy chọn thư mục"),
                tr!("Sync now", "Đồng bộ ngay"),
            ]
        }
        1 => {
            for d in &snapshot.devices {
                let link = if d.online {
                    if d.link == "relay" {
                        tr!("Relay", "Qua relay")
                    } else {
                        tr!("Direct", "Trực tiếp")
                    }
                } else {
                    tr!("Offline", "Ngoại tuyến")
                };
                add(
                    d.name.clone(),
                    format!("{link}  ·  {}", d.short),
                    d.id.clone(),
                );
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
            [
                tr!("Generate code", "Tạo mã"),
                tr!("Copy code", "Sao chép mã"),
                tr!("Join with code", "Ghép bằng mã"),
                tr!("Forget device", "Quên thiết bị"),
            ]
        }
        2 => {
            for event in &snapshot.events {
                let kind = match event.kind {
                    rustsync_net::EventKind::Added => tr!("Added", "Đã thêm"),
                    rustsync_net::EventKind::Updated => tr!("Updated", "Đã cập nhật"),
                    rustsync_net::EventKind::Deleted => tr!("Deleted", "Đã xóa"),
                    rustsync_net::EventKind::Conflict => tr!("Conflict copy", "Bản xung đột"),
                    rustsync_net::EventKind::Error => tr!("Error", "Lỗi"),
                    rustsync_net::EventKind::Connected => tr!("Connected", "Đã kết nối"),
                    rustsync_net::EventKind::Disconnected => tr!("Disconnected", "Đã ngắt kết nối"),
                    rustsync_net::EventKind::Paired => tr!("Paired", "Đã ghép đôi"),
                };
                let detail = [&event.folder, &event.path, &event.detail]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(" · ");
                add(kind.into(), detail, String::new());
            }
            summary = String::new();
            ["", "", "", ""]
        }
        3 => {
            for item in s.node.trash() {
                add(
                    item.path.clone(),
                    format!("{}  ·  {}", item.folder, item.day),
                    format!("{}/{}/{}", item.folder_id, item.day, item.path),
                );
            }
            summary = String::new();
            [tr!("Restore selected", "Khôi phục mục chọn"), "", "", ""]
        }
        _ => {
            add(
                snapshot.device_name.clone(),
                format!(
                    "{}  ·  {}",
                    tr!("This device", "Thiết bị này"),
                    snapshot.device_short
                ),
                String::new(),
            );
            add(
                format!("RustSync v{}", snapshot.version),
                tr!("Installed version", "Phiên bản đã cài").into(),
                String::new(),
            );
            summary = s.update_feedback.clone().unwrap_or_else(|| {
                tr!(
                    "Check GitHub for a newer version.",
                    "Kiểm tra phiên bản mới trên GitHub."
                )
                .into()
            });
            [
                "English",
                "Tiếng Việt",
                tr!("Check for updates", "Kiểm tra bản mới"),
                tr!("Open release", "Mở bản phát hành"),
            ]
        }
    };
    let mut changed = s.summary != summary || s.controls != controls;
    if s.summary != summary {
        label(s.summary_text, &summary);
        s.summary = summary;
    }
    s.controls = controls;
    if rows != s.rows {
        let selected = selected(s).map(|row| row.key.clone());
        let scroll = SendMessageW(s.list, LB_GETTOPINDEX, 0, 0);
        SendMessageW(s.list, WM_SETREDRAW, 0, 0);
        SendMessageW(s.list, LB_RESETCONTENT, 0, 0);
        for row in &rows {
            let accessible = format!("{} — {}", row.name, row.detail);
            SendMessageW(s.list, LB_ADDSTRING, 0, wide(&accessible).as_ptr() as isize);
        }
        if let Some(i) = selected.and_then(|key| rows.iter().position(|r| r.key == key)) {
            SendMessageW(s.list, LB_SETCURSEL, i, 0);
        }
        if scroll >= 0 {
            SendMessageW(s.list, LB_SETTOPINDEX, scroll as usize, 0);
        }
        s.rows = rows;
        SendMessageW(s.list, WM_SETREDRAW, 1, 0);
        changed = true;
    }
    update_controls(s);
    if changed {
        redraw(hwnd, s);
    }
}

unsafe fn selected(s: &State) -> Option<&Row> {
    s.rows
        .get(SendMessageW(s.list, LB_GETCURSEL, 0, 0) as usize)
}

unsafe fn menu(hwnd: HWND, anchor: HWND, entries: &[String]) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    let menu = CreatePopupMenu();
    for (i, name) in entries.iter().enumerate() {
        AppendMenuW(
            menu,
            MF_STRING,
            i + 1,
            wide(&name.replace('&', "&&")).as_ptr(),
        );
    }
    let mut rect: RECT = std::mem::zeroed();
    GetWindowRect(anchor, &mut rect);
    let choice = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_BOTTOMALIGN,
        rect.left,
        rect.top,
        0,
        hwnd,
        null(),
    );
    DestroyMenu(menu);
    (choice as usize).checked_sub(1)
}

unsafe fn choose_folder(hwnd: HWND) -> Option<PathBuf> {
    let mut info: BROWSEINFOW = std::mem::zeroed();
    info.hwndOwner = hwnd;
    let prompt = wide(tr!("Choose a folder to sync", "Chọn thư mục để đồng bộ"));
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

unsafe fn action(hwnd: HWND, s: &mut State, button: usize) -> Result<(), String> {
    let err = |e: rustsync_net::anyhow::Error| format!("{e:#}");
    let key = || {
        selected(s)
            .filter(|row| !row.key.is_empty())
            .map(|row| row.key.clone())
            .ok_or_else(|| tr!("Select a row first.", "Hãy chọn một dòng trước.").to_owned())
    };
    let node = &s.node;
    match (s.page, button) {
        (0, 0) => {
            if let Some(path) = choose_folder(hwnd) {
                node.add_folder(&path, None).map_err(err)?;
            }
        }
        (0, 1) => {
            let key = key()?;
            if let Some((folder, device)) =
                key.strip_prefix("offer ").and_then(|v| v.split_once('/'))
            {
                if let Some(path) = choose_folder(hwnd) {
                    node.accept_offer(folder, device, &path).map_err(err)?;
                }
            } else if let Some(folder) = s.snapshot.folders.iter().find(|f| f.id == key) {
                if s.snapshot.devices.is_empty() {
                    return Err(tr!("Pair a device first.", "Hãy ghép đôi thiết bị trước.").into());
                }
                let entries: Vec<_> = s
                    .snapshot
                    .devices
                    .iter()
                    .map(|d| {
                        let action = if folder.devices.contains(&d.id) {
                            tr!("Stop sharing with", "Ngừng chia sẻ với")
                        } else {
                            tr!("Share with", "Chia sẻ với")
                        };
                        format!("{action} {}", d.name)
                    })
                    .collect();
                if let Some(i) = menu(hwnd, s.buttons[1], &entries) {
                    let device = &s.snapshot.devices[i].id;
                    node.share_folder(&key, device, !folder.devices.contains(device))
                        .map_err(err)?;
                }
            }
        }
        (0, 2) => {
            let key = key()?;
            if let Some((folder, device)) =
                key.strip_prefix("offer ").and_then(|v| v.split_once('/'))
            {
                if menu(
                    hwnd,
                    s.buttons[2],
                    &[tr!("Dismiss offer", "Bỏ qua lời mời").into()],
                )
                .is_some()
                {
                    node.ignore_offer(folder, device).map_err(err)?;
                }
            } else if let Some(f) = s.snapshot.folders.iter().find(|f| f.id == key) {
                let paused = f.state == FolderState::Paused;
                let mut actions = vec![
                    tr!("Open folder", "Mở thư mục"),
                    if paused {
                        tr!("Resume sync", "Tiếp tục đồng bộ")
                    } else {
                        tr!("Pause sync", "Tạm dừng đồng bộ")
                    },
                    tr!("Stop syncing folder", "Bỏ đồng bộ thư mục"),
                    tr!("View sync errors", "Xem lỗi đồng bộ"),
                ];
                if matches!(f.state, FolderState::NeedsConfirm(_)) {
                    actions.push(tr!("Approve synced deletions", "Duyệt thao tác xóa"));
                }
                let names: Vec<_> = actions.into_iter().map(str::to_owned).collect();
                match menu(hwnd, s.buttons[2], &names) {
                    Some(0) => open(&f.path),
                    Some(1) => node.pause_folder(&key, !paused).map_err(err)?,
                    Some(2)
                        if message_box(
                            hwnd,
                            tr!(
                                "Stop syncing this folder? Files stay on this device.",
                                "Ngừng đồng bộ thư mục này? Tệp vẫn được giữ trên máy."
                            ),
                            MB_YESNO | MB_DEFBUTTON2,
                        ) == IDYES =>
                    {
                        node.remove_folder(&key).map_err(err)?
                    }
                    Some(3) => {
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
                    Some(4)
                        if message_box(
                            hwnd,
                            tr!(
                                "Move these files to the restore bin?",
                                "Chuyển các tệp vào thùng khôi phục?"
                            ),
                            MB_YESNO | MB_DEFBUTTON2,
                        ) == IDYES =>
                    {
                        node.allow_deletions(&key)
                    }
                    _ => {}
                }
            }
        }
        (0, 3) => node.rescan(
            selected(s)
                .map(|r| r.key.as_str())
                .filter(|id| !id.starts_with("offer ")),
        ),
        (1, 0) => {
            node.start_pairing().map_err(err)?;
        }
        (1, 1) => match &s.snapshot.pairing {
            PairingView::Hosting { code, .. } => copy(hwnd, code)?,
            _ => return Err(tr!("Generate a code first.", "Hãy tạo mã trước.").into()),
        },
        (1, 2) => {
            node.join_pairing(read(s.input).trim()).map_err(err)?;
            label(s.input, "");
        }
        (1, 3) => {
            let key = key()?;
            if message_box(
                hwnd,
                tr!(
                    "Forget this device and end its folder shares?",
                    "Quên thiết bị này và ngừng chia sẻ thư mục với nó?"
                ),
                MB_YESNO | MB_DEFBUTTON2,
            ) == IDYES
            {
                node.remove_device(&key).map_err(err)?;
            }
        }
        (3, 0) => {
            let key = key()?;
            if let [folder, day, path] = key.splitn(3, '/').collect::<Vec<_>>().as_slice() {
                node.restore(folder, day, path).map_err(err)?;
            }
        }
        (4, 0 | 1) => {
            let lang = if button == 0 { "en" } else { "vi" };
            node.set_setting("lang", lang).map_err(err)?;
            crate::i18n::apply(lang);
            set_pairing_hint(s.input);
            for (i, control) in s.nav.iter().enumerate() {
                label(*control, title(i));
            }
            s.update_feedback = None;
            InvalidateRect(hwnd, null(), 0);
        }
        (4, 2) => check_update(s, true),
        (4, 3) => {
            let url = s
                .update
                .as_ref()
                .map(|up| up.page.as_str())
                .filter(|u| u.starts_with("https://github.com/tuancris/rustsync/releases/"))
                .unwrap_or("https://github.com/tuancris/rustsync/releases");
            open(url);
        }
        _ => {}
    }
    Ok(())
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
