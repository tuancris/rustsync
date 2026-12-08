use super::*;
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};

const fn rgb(rgb: u32) -> u32 {
    (rgb & 0xff) << 16 | (rgb & 0xff00) | rgb >> 16
}

const BG: u32 = rgb(0x0f1219);
const SIDEBAR: u32 = rgb(0x131720);
pub(super) const CARD: u32 = rgb(0x181e29);
pub(super) const FIELD: u32 = rgb(0x10151f);
const BORDER: u32 = rgb(0x2b3445);
const ACTIVE: u32 = rgb(0x203451);
const HOVER: u32 = rgb(0x252f42);
pub(super) const TEXT: u32 = rgb(0xecf2ff);
pub(super) const MUTED: u32 = rgb(0x9daec8);
const DIM: u32 = rgb(0x7888a3);
const BLUE: u32 = rgb(0x88b6ff);
const PRIMARY: u32 = rgb(0x3565d7);
const PRIMARY_HOVER: u32 = rgb(0x4377e9);
const TEAL: u32 = rgb(0x43dfcc);
const AMBER: u32 = rgb(0xf6c67c);
const GLYPHS: [char; 5] = ['\u{E838}', '\u{E8CC}', '\u{E81C}', '\u{E777}', '\u{E713}'];

pub(super) struct Style {
    dpi: i32,
    pub font: HFONT,
    strong: HFONT,
    small: HFONT,
    heading: HFONT,
    metric: HFONT,
    symbol: HFONT,
    symbol_large: HFONT,
    pub card: HBRUSH,
    pub field: HBRUSH,
    icon: HICON,
}

impl Style {
    pub unsafe fn new(hwnd: HWND, icon: HICON) -> Self {
        let dc = GetDC(hwnd);
        let dpi = GetDeviceCaps(dc, LOGPIXELSY as i32).max(96);
        ReleaseDC(hwnd, dc);
        let font = |size: i32, weight: i32, face: &str| {
            CreateFontW(
                -size * dpi / 96,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                wide(face).as_ptr(),
            )
        };
        Self {
            dpi,
            icon,
            font: font(15, 400, "Segoe UI"),
            strong: font(15, 600, "Segoe UI"),
            small: font(13, 400, "Segoe UI"),
            heading: font(32, 600, "Segoe UI"),
            metric: font(26, 600, "Segoe UI"),
            symbol: font(16, 400, "Segoe MDL2 Assets"),
            symbol_large: font(27, 400, "Segoe MDL2 Assets"),
            card: CreateSolidBrush(CARD),
            field: CreateSolidBrush(FIELD),
        }
    }

    pub fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }

    pub unsafe fn frame(&self, hwnd: HWND) {
        let enabled = 1i32;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&enabled as *const i32).cast(),
            std::mem::size_of_val(&enabled) as u32,
        );
        let mut monitor: MONITORINFO = std::mem::zeroed();
        monitor.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let screen = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(screen, &mut monitor) != 0 {
            let area = monitor.rcWork;
            let w = self.px(1072).min(area.right - area.left);
            let h = self.px(720).min(area.bottom - area.top);
            SetWindowPos(
                hwnd,
                null_mut(),
                area.left + (area.right - area.left - w) / 2,
                area.top + (area.bottom - area.top - h) / 2,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

impl Drop for Style {
    fn drop(&mut self) {
        unsafe {
            for item in [
                self.font,
                self.strong,
                self.small,
                self.heading,
                self.metric,
                self.symbol,
                self.symbol_large,
                self.card,
                self.field,
            ] {
                DeleteObject(item);
            }
        }
    }
}

struct Layout {
    bounds: RECT,
    sidebar: i32,
    header: RECT,
    body: RECT,
    panel: RECT,
    list: RECT,
    code: RECT,
    language: RECT,
    updates: RECT,
    device: RECT,
    footer: i32,
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w.max(0),
        bottom: y + h.max(0),
    }
}

fn inset(r: RECT, n: i32) -> RECT {
    rect(
        r.left + n,
        r.top + n,
        r.right - r.left - 2 * n,
        r.bottom - r.top - 2 * n,
    )
}

impl Layout {
    unsafe fn new(hwnd: HWND, s: &State) -> Self {
        let mut bounds = RECT::default();
        GetClientRect(hwnd, &mut bounds);
        let p = |n| s.style.px(n);
        let sidebar = p(206);
        let x = sidebar + p(28);
        let width = (bounds.right - x - p(28)).min(p(1060));
        let extra = match s.page {
            0 => p(100),
            1 => p(156),
            _ => 0,
        };
        let top = p(112) + extra;
        let rows = s.rows.len().clamp(1, 12) as i32;
        let desired = if s.rows.is_empty() {
            p(220)
        } else {
            p(63 + 56 * rows)
        };
        let available = (bounds.bottom - top - p(if s.page == 2 { 22 } else { 68 })).max(0);
        let panel_height = desired.min(available);
        Self {
            bounds,
            sidebar,
            footer: top + panel_height + p(14),
            header: rect(x, p(24), width, p(74)),
            body: rect(x, p(104), width, extra - p(8)),
            panel: rect(x, top, width, panel_height),
            list: rect(x + p(12), top + p(51), width - p(24), panel_height - p(63)),
            code: rect(x + p(18), p(192), width - p(192), p(36)),
            language: rect(x, p(104), width, p(108)),
            updates: rect(x, p(228), width, p(106)),
            device: rect(x, p(350), width, p(92)),
        }
    }
}

unsafe fn place(hwnd: HWND, r: RECT) {
    SetWindowPos(
        hwnd,
        null_mut(),
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_NOREDRAW,
    );
}

pub(super) unsafe fn layout(hwnd: HWND, s: &State) {
    let l = Layout::new(hwnd, s);
    let p = |n| s.style.px(n);
    for (i, control) in s.nav.iter().enumerate() {
        place(
            *control,
            rect(p(12), p(95 + i as i32 * 45), l.sidebar - p(24), p(40)),
        );
    }
    if s.page != 4 {
        place(s.list, l.list);
    }
    place(s.input, inset(l.code, p(7)));
    let width = ((l.header.right - l.header.left - p(16)) / 3).min(p(166));
    for (i, control) in s.buttons.iter().enumerate() {
        let (x, y, w) = if s.page == 4 {
            match i {
                0 | 1 => (
                    l.language.left + p(21 + 120 * i as i32),
                    l.language.top + p(52),
                    p(116),
                ),
                2 => (l.updates.right - p(176), l.updates.top + p(16), p(154)),
                _ => (l.updates.right - p(320), l.updates.top + p(16), p(136)),
            }
        } else if primary(s.page) == Some(i) {
            (l.header.right - p(146), l.header.top + p(5), p(146))
        } else if s.page == 1 && i == 2 {
            (l.code.right + p(10), l.code.top - p(1), p(146))
        } else {
            let slot = if s.page == 1 && i == 3 {
                1
            } else {
                i - usize::from(primary(s.page).is_some_and(|primary| primary < i))
            };
            (
                l.header.left + (width + p(8)) * slot as i32,
                l.footer,
                width,
            )
        };
        place(*control, rect(x, y, w, p(38)));
    }
    redraw(hwnd);
}

fn primary(page: usize) -> Option<usize> {
    match page {
        0 | 1 | 3 => Some(0),
        _ => None,
    }
}

unsafe fn show(hwnd: HWND, visible: bool) {
    let shown = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE != 0;
    if shown != visible {
        ShowWindow(hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
    }
}

pub(super) unsafe fn update_controls(s: &State) {
    let selected = selected(s);
    let pairing = &s.snapshot.pairing;
    let mut controls = s.controls;
    if s.page == 0 {
        if let Some(row) = selected {
            controls[1] = if row.key.starts_with("offer ") {
                tr!("Accept share", "Nhận chia sẻ")
            } else {
                tr!("Share folder", "Chia sẻ thư mục")
            };
        }
    }
    for (i, button) in s.buttons.iter().enumerate() {
        let enabled = match (s.page, i) {
            (0, 1 | 2) | (1, 3) | (3, 0) => selected.is_some(),
            (0, 3) => !s.snapshot.folders.is_empty(),
            (1, 1) => matches!(pairing, PairingView::Hosting { .. }),
            _ => true,
        };
        if read(*button) != controls[i] {
            label(*button, controls[i]);
            InvalidateRect(*button, null(), 0);
        }
        if enabled != (IsWindowEnabled(*button) != 0) {
            EnableWindow(*button, enabled as i32);
            InvalidateRect(*button, null(), 0);
        }
        show(*button, !controls[i].is_empty());
    }
    show(s.list, !s.rows.is_empty());
    show(s.input, s.page == 1);
}

pub(super) unsafe fn set_pairing_hint(input: HWND) {
    SendMessageW(
        input,
        EM_SETCUEBANNER,
        0,
        wide(tr!("Paste an invitation code", "Dán mã ghép đôi")).as_ptr() as isize,
    );
}

pub(super) unsafe fn redraw(hwnd: HWND) {
    RedrawWindow(
        hwnd,
        null(),
        null_mut(),
        RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
    );
}

pub(super) unsafe fn paint_window(hwnd: HWND, dc: HDC, dirty: &RECT, s: &State) {
    let (w, h) = (dirty.right - dirty.left, dirty.bottom - dirty.top);
    if dc.is_null() || w <= 0 || h <= 0 {
        return;
    }
    let buffer = CreateCompatibleDC(dc);
    let bitmap = CreateCompatibleBitmap(dc, w, h);
    let previous = if buffer.is_null() || bitmap.is_null() {
        null_mut()
    } else {
        SelectObject(buffer, bitmap)
    };
    if previous.is_null() {
        paint_client(hwnd, dc, s);
    } else {
        SetViewportOrgEx(buffer, -dirty.left, -dirty.top, null_mut());
        paint_client(hwnd, buffer, s);
        SetViewportOrgEx(buffer, 0, 0, null_mut());
        BitBlt(dc, dirty.left, dirty.top, w, h, buffer, 0, 0, SRCCOPY);
        SelectObject(buffer, previous);
    }
    if !bitmap.is_null() {
        DeleteObject(bitmap);
    }
    if !buffer.is_null() {
        DeleteDC(buffer);
    }
}

struct Canvas<'a> {
    dc: HDC,
    style: &'a Style,
}

impl Canvas<'_> {
    unsafe fn fill(&self, r: RECT, color: u32) {
        let brush = CreateSolidBrush(color);
        FillRect(self.dc, &r, brush);
        DeleteObject(brush);
    }

    unsafe fn rounded(&self, r: RECT, radius: i32, fill: u32, edge: u32) {
        let pen = CreatePen(PS_SOLID, 1, edge);
        let brush = CreateSolidBrush(fill);
        let old_pen = SelectObject(self.dc, pen);
        let old_brush = SelectObject(self.dc, brush);
        let radius = self.style.px(radius * 2);
        RoundRect(self.dc, r.left, r.top, r.right, r.bottom, radius, radius);
        SelectObject(self.dc, old_pen);
        SelectObject(self.dc, old_brush);
        DeleteObject(brush);
        DeleteObject(pen);
    }

    unsafe fn text(&self, text: &str, mut r: RECT, font: HFONT, color: u32, flags: u32) {
        if text.is_empty() {
            return;
        }
        let text = wide(text);
        let old = SelectObject(self.dc, font);
        SetBkMode(self.dc, TRANSPARENT as i32);
        SetTextColor(self.dc, color);
        DrawTextW(
            self.dc,
            text.as_ptr(),
            (text.len() - 1) as i32,
            &mut r,
            flags | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(self.dc, old);
    }

    unsafe fn glyph(&self, glyph: char, r: RECT, color: u32, large: bool) {
        self.text(
            glyph.encode_utf8(&mut [0; 4]),
            r,
            if large {
                self.style.symbol_large
            } else {
                self.style.symbol
            },
            color,
            DT_CENTER,
        );
    }

    unsafe fn label(&self, text: &str, r: RECT, color: u32) {
        self.text(text, r, self.style.small, color, DT_LEFT);
    }
}

pub(super) unsafe fn paint_client(hwnd: HWND, dc: HDC, s: &State) {
    let l = Layout::new(hwnd, s);
    let style = &s.style;
    let p = |n| style.px(n);
    let cv = Canvas { dc, style };
    cv.fill(l.bounds, BG);
    cv.fill(rect(0, 0, l.sidebar, l.bounds.bottom), SIDEBAR);
    cv.fill(rect(l.sidebar - 1, 0, 1, l.bounds.bottom), BORDER);
    DrawIconEx(
        dc,
        p(22),
        p(26),
        style.icon,
        p(34),
        p(34),
        0,
        null_mut(),
        DI_NORMAL,
    );
    cv.text(
        "RustSync",
        rect(p(68), p(23), p(120), p(21)),
        style.strong,
        TEXT,
        DT_LEFT,
    );
    cv.label(
        &format!("v{}", s.snapshot.version),
        rect(p(68), p(45), p(120), p(19)),
        MUTED,
    );

    let bottom = l.bounds.bottom - p(74);
    let device = rect(p(12), bottom, l.sidebar - p(24), p(59));
    cv.rounded(device, 10, CARD, BORDER);
    cv.glyph(
        '\u{E770}',
        rect(p(23), bottom + p(12), p(24), p(22)),
        TEAL,
        false,
    );
    cv.text(
        &s.snapshot.device_name,
        rect(p(53), bottom + p(9), p(125), p(21)),
        style.strong,
        TEXT,
        DT_LEFT,
    );
    cv.label(
        tr!("This device", "Thiết bị này"),
        rect(p(53), bottom + p(30), p(125), p(18)),
        MUTED,
    );

    let x = l.header.left;
    let width = l.header.right - x;
    let subtitles = [
        tr!(
            "Manage folders shared between your devices.",
            "Quản lý thư mục chia sẻ giữa các thiết bị."
        ),
        tr!(
            "Pair a new device or check existing connections.",
            "Ghép đôi thiết bị mới hoặc kiểm tra kết nối."
        ),
        tr!(
            "See recent transfers and connection events.",
            "Xem các lượt truyền tệp và sự kiện kết nối gần đây."
        ),
        tr!(
            "Recover files replaced or removed by sync.",
            "Khôi phục tệp bị thay thế hoặc xóa khi đồng bộ."
        ),
        tr!(
            "Manage your language and app updates.",
            "Quản lý ngôn ngữ và cập nhật ứng dụng."
        ),
    ];
    cv.text(
        title(s.page),
        rect(x, l.header.top, width - p(166), p(43)),
        style.heading,
        TEXT,
        DT_LEFT,
    );
    cv.text(
        subtitles[s.page],
        rect(x, l.header.top + p(47), width, p(24)),
        style.font,
        MUTED,
        DT_LEFT,
    );

    if s.page == 4 {
        let language = l.language;
        let updates = l.updates;
        let device = l.device;
        for (card, glyph, title) in [
            (language, '\u{E775}', tr!("Language", "Ngôn ngữ")),
            (updates, '\u{E895}', tr!("Updates", "Cập nhật")),
            (device, '\u{E770}', tr!("This device", "Thiết bị này")),
        ] {
            cv.rounded(card, 13, CARD, BORDER);
            let icon = rect(x + p(21), card.top + p(19), p(27), p(27));
            cv.rounded(icon, 7, ACTIVE, ACTIVE);
            cv.glyph(glyph, icon, BLUE, false);
            cv.text(
                title,
                rect(x + p(59), card.top + p(18), width - p(78), p(28)),
                style.strong,
                TEXT,
                DT_LEFT,
            );
        }
        cv.text(
            &s.summary,
            rect(x + p(21), updates.top + p(63), width - p(42), p(25)),
            style.font,
            MUTED,
            DT_LEFT,
        );
        cv.text(
            &format!("{}  ·  {}", s.snapshot.device_name, s.snapshot.device_short),
            rect(x + p(21), device.top + p(52), width - p(170), p(23)),
            style.font,
            MUTED,
            DT_LEFT,
        );
        let version = rect(device.right - p(130), device.top + p(49), p(108), p(27));
        cv.rounded(version, 7, FIELD, BORDER);
        cv.text(
            &format!("v{}", s.snapshot.version),
            version,
            style.small,
            BLUE,
            DT_CENTER,
        );
        return;
    }

    match s.page {
        0 => {
            let tiles = [
                (
                    tr!("Sync folders", "Thư mục đồng bộ"),
                    s.snapshot.folders.len(),
                    GLYPHS[0],
                    BLUE,
                ),
                (
                    tr!("Devices online", "Thiết bị trực tuyến"),
                    s.snapshot.devices.iter().filter(|d| d.online).count(),
                    GLYPHS[1],
                    TEAL,
                ),
                (
                    tr!("Incoming shares", "Lời mời chia sẻ"),
                    s.snapshot.offers.len(),
                    '\u{E715}',
                    AMBER,
                ),
            ];
            let tile_width = (width - p(24)) / 3;
            for (i, (label, count, glyph, color)) in tiles.into_iter().enumerate() {
                let tile = rect(
                    x + (tile_width + p(12)) * i as i32,
                    l.body.top,
                    tile_width,
                    p(82),
                );
                cv.rounded(tile, 12, CARD, BORDER);
                let icon = rect(tile.left + p(12), tile.top + p(16), p(32), p(32));
                cv.rounded(icon, 8, ACTIVE, ACTIVE);
                cv.glyph(glyph, icon, color, false);
                cv.text(
                    &count.to_string(),
                    rect(
                        tile.left + p(53),
                        tile.top + p(9),
                        tile_width - p(65),
                        p(34),
                    ),
                    style.metric,
                    TEXT,
                    DT_LEFT,
                );
                cv.label(
                    label,
                    rect(
                        tile.left + p(53),
                        tile.top + p(45),
                        tile_width - p(59),
                        p(20),
                    ),
                    MUTED,
                );
            }
        }
        1 => {
            cv.rounded(l.body, 12, CARD, BORDER);
            cv.glyph(
                '\u{E71B}',
                rect(x + p(14), l.body.top + p(12), p(30), p(24)),
                BLUE,
                false,
            );
            cv.text(
                tr!("Pair a device", "Ghép đôi thiết bị"),
                rect(x + p(50), l.body.top + p(12), width - p(65), p(24)),
                style.strong,
                TEXT,
                DT_LEFT,
            );
            cv.text(
                &s.summary,
                rect(x + p(18), l.body.top + p(46), width - p(36), p(23)),
                style.font,
                MUTED,
                DT_LEFT,
            );
            cv.rounded(l.code, 8, FIELD, BORDER);
        }
        _ => {}
    }

    let headings = [
        tr!("Shared folders", "Thư mục chia sẻ"),
        tr!("Paired devices", "Thiết bị đã ghép đôi"),
        tr!("Recent activity", "Hoạt động gần đây"),
        tr!("Restore bin", "Thùng khôi phục"),
    ];
    cv.rounded(l.panel, 12, CARD, BORDER);
    cv.text(
        headings[s.page],
        rect(x + p(18), l.panel.top + p(10), width - p(110), p(29)),
        style.strong,
        TEXT,
        DT_LEFT,
    );
    let count = s.rows.len().to_string();
    let badge = rect(l.panel.right - p(54), l.panel.top + p(13), p(36), p(22));
    cv.rounded(badge, 8, ACTIVE, ACTIVE);
    cv.text(&count, badge, style.small, BLUE, DT_CENTER);
    cv.fill(
        rect(x + p(14), l.panel.top + p(45), width - p(28), 1),
        BORDER,
    );
    if s.rows.is_empty() {
        let empty_title = [
            tr!("No folders yet", "Chưa có thư mục"),
            tr!("No paired devices", "Chưa có thiết bị ghép đôi"),
            tr!("No activity yet", "Chưa có hoạt động"),
            tr!("Nothing to restore", "Chưa có tệp để khôi phục"),
        ];
        let empty_help = [
            tr!(
                "Add a folder to start sharing files.",
                "Thêm một thư mục để bắt đầu chia sẻ tệp."
            ),
            tr!(
                "Paired devices appear here with their connection status.",
                "Thiết bị đã ghép đôi và trạng thái kết nối sẽ hiện ở đây."
            ),
            tr!(
                "New sync activity will appear here.",
                "Hoạt động đồng bộ mới sẽ xuất hiện ở đây."
            ),
            tr!(
                "Sync keeps recoverable files here for 30 days.",
                "Tệp có thể khôi phục được giữ tại đây trong 30 ngày."
            ),
        ];
        let center = x + width / 2;
        let y = ((l.list.top + l.list.bottom - p(102)) / 2).max(l.list.top);
        let tile = rect(center - p(24), y, p(48), p(48));
        cv.rounded(tile, 12, ACTIVE, BORDER);
        cv.glyph(GLYPHS[s.page], tile, BLUE, true);
        cv.text(
            empty_title[s.page],
            rect(x + p(14), y + p(55), width - p(28), p(22)),
            style.strong,
            TEXT,
            DT_CENTER,
        );
        cv.text(
            empty_help[s.page],
            rect(x + p(14), y + p(78), width - p(28), p(23)),
            style.small,
            MUTED,
            DT_CENTER,
        );
    }
}

pub(super) unsafe fn draw_control(s: &State, item: &DRAWITEMSTRUCT) {
    let r = item.rcItem;
    let style = &s.style;
    let p = |n| style.px(n);
    let cv = Canvas {
        dc: item.hDC,
        style,
    };
    let state = item.itemState;
    let focused = state & ODS_FOCUS != 0 && state & ODS_NOFOCUSRECT == 0;
    if item.CtlID == 70 {
        if let Some(row) = s.rows.get(item.itemID as usize) {
            cv.fill(r, CARD);
            let selected = state & ODS_SELECTED != 0;
            if selected {
                cv.rounded(inset(r, 1), 7, ACTIVE, if focused { BLUE } else { BORDER });
            }
            let icon = rect(r.left + p(10), r.top + p(12), p(30), p(30));
            cv.rounded(icon, 7, HOVER, HOVER);
            cv.glyph(
                GLYPHS[s.page],
                icon,
                if selected { BLUE } else { MUTED },
                false,
            );
            let x = r.left + p(51);
            cv.text(
                &row.name,
                rect(x, r.top + p(7), r.right - x - p(8), p(22)),
                style.strong,
                TEXT,
                DT_LEFT,
            );
            cv.label(
                &row.detail,
                rect(x, r.top + p(29), r.right - x - p(8), p(18)),
                MUTED,
            );
            cv.fill(
                rect(r.left + p(5), r.bottom - 1, r.right - r.left - p(10), 1),
                BORDER,
            );
        }
        return;
    }
    let active = (100..105).contains(&item.CtlID) && s.page == (item.CtlID - 100) as usize;
    let is_nav = (100..105).contains(&item.CtlID);
    let disabled = state & ODS_DISABLED != 0;
    let mut cursor = POINT::default();
    GetCursorPos(&mut cursor);
    ScreenToClient(item.hwndItem, &mut cursor);
    let hot = !disabled && PtInRect(&r, cursor) != 0;
    let pressed = state & ODS_SELECTED != 0;
    let main = (s.page == 4 && item.CtlID == 202)
        || item
            .CtlID
            .checked_sub(200)
            .is_some_and(|i| primary(s.page) == Some(i as usize));
    let (fill, edge, color) = if disabled {
        (CARD, BORDER, DIM)
    } else if main {
        (
            if hot || pressed {
                PRIMARY_HOVER
            } else {
                PRIMARY
            },
            PRIMARY,
            TEXT,
        )
    } else if active
        || (s.page == 4 && item.CtlID == if crate::i18n::vietnamese() { 201 } else { 200 })
    {
        (ACTIVE, if active { ACTIVE } else { BLUE }, TEXT)
    } else if hot || pressed {
        (HOVER, HOVER, TEXT)
    } else if is_nav {
        (SIDEBAR, SIDEBAR, MUTED)
    } else {
        (CARD, BORDER, TEXT)
    };
    let background = if is_nav {
        SIDEBAR
    } else if s.page == 4 || (s.page == 1 && item.CtlID == 202) {
        CARD
    } else {
        BG
    };
    cv.fill(r, background);
    cv.rounded(r, 9, fill, if focused { BLUE } else { edge });
    if is_nav {
        let i = (item.CtlID - 100) as usize;
        if active {
            let stripe = rect(r.left + 1, r.top + p(10), p(3), p(20));
            cv.rounded(stripe, 2, BLUE, BLUE);
        }
        cv.glyph(
            GLYPHS[i],
            rect(r.left + p(12), r.top, p(24), r.bottom - r.top),
            if active { TEAL } else { color },
            false,
        );
        cv.text(
            title(i),
            rect(
                r.left + p(45),
                r.top,
                r.right - r.left - p(52),
                r.bottom - r.top,
            ),
            if active { style.strong } else { style.font },
            color,
            DT_LEFT,
        );
    } else {
        cv.text(
            &read(item.hwndItem),
            inset(r, p(6)),
            style.strong,
            color,
            DT_CENTER,
        );
    }
}

pub(super) unsafe extern "system" fn hover(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match message {
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_QUERY,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            if TrackMouseEvent(&mut track) == 0 || track.dwFlags & TME_LEAVE == 0 {
                track.dwFlags = TME_LEAVE;
                track.hwndTrack = hwnd;
                TrackMouseEvent(&mut track);
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_MOUSELEAVE => {
            InvalidateRect(hwnd, null(), 0);
        }
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(hover), 1);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, message, w, l)
}
