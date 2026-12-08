//! Painting and layout for the Windows interface.
//!
//! Shapes go through GDI+ (anti-aliased), text through GDI (ClearType). Every
//! surface is drawn into an off-screen bitmap and copied in one blit: the main
//! window, each owner-drawn button, the list box and each of its rows. No
//! child control ever paints with the default (white) system colours.

use super::*;
use windows_sys::Win32::Graphics::{
    Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE},
    GdiPlus as gp,
};

// ----- design tokens (ARGB) ----------------------------------------------------------

pub(super) const BG: u32 = 0xFF0D1016;
const SIDEBAR: u32 = 0xFF11141C;
pub(super) const CARD: u32 = 0xFF161A23;
const CARD_HI: u32 = 0xFF1C212C;
pub(super) const FIELD: u32 = 0xFF0F131A;
const BORDER: u32 = 0xFF252B38;
pub(super) const TEXT: u32 = 0xFFE9ECF2;
const TEXT2: u32 = 0xFFB4BBCB;
const MUTED: u32 = 0xFF8089A0;
const DIM: u32 = 0xFF5A6276;
const ACCENT: u32 = 0xFF4F8DFF;
const ACCENT2: u32 = 0xFF22D3EE;
const GOOD: u32 = 0xFF34D399;
const WARN: u32 = 0xFFFBBF24;
const BAD: u32 = 0xFFF87171;
const VIOLET: u32 = 0xFFA78BFA;
const WHITE: u32 = 0xFFFFFFFF;

const NAV_GLYPHS: [char; 5] = ['\u{E8B7}', '\u{E8CC}', '\u{E81C}', '\u{E777}', '\u{E713}'];
pub(super) const G_FOLDER: char = '\u{E8B7}';
pub(super) const G_SHARE: char = '\u{E72D}';
pub(super) const G_DEVICE: char = '\u{E7F4}';
pub(super) const G_FILE: char = '\u{E8A5}';
pub(super) const G_ADD: char = '\u{E710}';
pub(super) const G_DELETE: char = '\u{E74D}';
pub(super) const G_SYNC: char = '\u{E895}';
pub(super) const G_LINK: char = '\u{E71B}';
pub(super) const G_ERROR: char = '\u{E783}';
pub(super) const G_HISTORY: char = '\u{E81C}';
const G_MORE: char = '\u{E712}';
const G_INFO: char = '\u{E946}';
const G_COPY: char = '\u{E8C8}';
const G_KEY: char = '\u{E8D7}';
const G_RESTORE: char = '\u{E777}';
const G_OPEN: char = '\u{E8A7}';
const G_LANGUAGE: char = '\u{E775}';
const G_LAPTOP: char = '\u{E7F8}';

pub(super) fn cr(argb: u32) -> COLORREF {
    ((argb & 0xFF) << 16) | (argb & 0xFF00) | ((argb >> 16) & 0xFF)
}

/// Mix two opaque colours; `t` = 0 gives `a`.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let x = ((a >> shift) & 0xFF) as f32;
        let y = ((b >> shift) & 0xFF) as f32;
        ((x + (y - x) * t).round() as u32) << shift
    };
    0xFF00_0000 | ch(16) | ch(8) | ch(0)
}

fn tone_color(tone: Tone) -> u32 {
    match tone {
        Tone::Good => GOOD,
        Tone::Info => ACCENT,
        Tone::Warn => WARN,
        Tone::Bad => BAD,
        Tone::Neutral => MUTED,
        Tone::Accent => VIOLET,
    }
}

// ----- fonts and brushes ------------------------------------------------------------

unsafe extern "system" fn found_font(
    _: *const LOGFONTW,
    _: *const TEXTMETRICW,
    _: u32,
    l: LPARAM,
) -> i32 {
    *(l as *mut bool) = true;
    0
}

unsafe fn font_available(name: &str) -> bool {
    let dc = GetDC(null_mut());
    let mut logfont: LOGFONTW = std::mem::zeroed();
    logfont.lfCharSet = DEFAULT_CHARSET;
    for (slot, ch) in logfont
        .lfFaceName
        .iter_mut()
        .take(31)
        .zip(name.encode_utf16())
    {
        *slot = ch;
    }
    let mut found = false;
    EnumFontFamiliesExW(
        dc,
        &logfont,
        Some(found_font),
        &mut found as *mut bool as LPARAM,
        0,
    );
    ReleaseDC(null_mut(), dc);
    found
}

pub(super) struct Style {
    pub dpi: i32,
    pub font: HFONT,
    strong: HFONT,
    small: HFONT,
    small_strong: HFONT,
    h2: HFONT,
    heading: HFONT,
    metric: HFONT,
    code: HFONT,
    symbol: HFONT,
    symbol_small: HFONT,
    symbol_large: HFONT,
    card: HBRUSH,
    field: HBRUSH,
    bg: HBRUSH,
    icon: HICON,
    logo: HICON,
}

impl Style {
    pub unsafe fn new(hwnd: HWND, icon: HICON) -> Self {
        let dc = GetDC(hwnd);
        let system = GetDeviceCaps(dc, LOGPIXELSY as i32).max(96);
        ReleaseDC(hwnd, dc);
        // RUSTSYNC_UI_DPI renders at another scale (screenshots and tests).
        let dpi = std::env::var("RUSTSYNC_UI_DPI")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|v| (96..=384).contains(v))
            .unwrap_or(system);
        let text = if font_available("Segoe UI Variable Text") {
            "Segoe UI Variable Text"
        } else {
            "Segoe UI"
        };
        let display = if font_available("Segoe UI Variable Display") {
            "Segoe UI Variable Display"
        } else {
            "Segoe UI"
        };
        let icons = if font_available("Segoe Fluent Icons") {
            "Segoe Fluent Icons"
        } else {
            "Segoe MDL2 Assets"
        };
        let font = |size: f32, weight: i32, face: &str| {
            CreateFontW(
                -(size * dpi as f32 / 96.0).round() as i32,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_TT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                wide(face).as_ptr(),
            )
        };
        let size = (32 * dpi + 48) / 96;
        let logo = LoadImageW(
            GetModuleHandleW(null()),
            1usize as *const u16,
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        ) as HICON;
        Self {
            dpi,
            icon,
            logo,
            font: font(14.0, 400, text),
            strong: font(14.0, 600, text),
            small: font(12.5, 400, text),
            small_strong: font(12.5, 600, text),
            h2: font(15.5, 600, display),
            heading: font(26.0, 600, display),
            metric: font(24.0, 600, display),
            code: font(18.0, 700, display),
            symbol: font(16.0, 400, icons),
            symbol_small: font(13.0, 400, icons),
            symbol_large: font(22.0, 400, icons),
            card: CreateSolidBrush(cr(CARD)),
            field: CreateSolidBrush(cr(FIELD)),
            bg: CreateSolidBrush(cr(BG)),
        }
    }

    pub fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }

    /// Brush and colours for `WM_CTLCOLOR*`, so no child control ever paints
    /// with the default white system brush.
    pub unsafe fn control_color(&self, msg: u32, dc: HDC) -> LRESULT {
        let (fill, brush) = match msg {
            WM_CTLCOLOREDIT => (FIELD, self.field),
            WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN | WM_CTLCOLORSCROLLBAR => (CARD, self.card),
            _ => (BG, self.bg),
        };
        SetBkColor(dc, cr(fill));
        SetTextColor(dc, cr(TEXT));
        brush as LRESULT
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
            let w = self.px(1100).min(area.right - area.left);
            let h = self.px(740).min(area.bottom - area.top);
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
                self.small_strong,
                self.h2,
                self.heading,
                self.metric,
                self.code,
                self.symbol,
                self.symbol_small,
                self.symbol_large,
                self.card,
                self.field,
                self.bg,
            ] {
                DeleteObject(item);
            }
            if !self.logo.is_null() {
                DestroyIcon(self.logo);
            }
        }
    }
}

/// Use dark context menus (Windows 10 1903+). Undocumented but stable:
/// uxtheme ordinal 135 is `SetPreferredAppMode`; 2 = force dark.
pub(super) unsafe fn dark_menus() {
    let uxtheme = LoadLibraryW(wide("uxtheme.dll").as_ptr());
    if uxtheme.is_null() {
        return;
    }
    if let Some(set_mode) = GetProcAddress(uxtheme, 135usize as *const u8) {
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
        set_mode(2);
    }
}

// ----- geometry ------------------------------------------------------------------------

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w.max(0),
        bottom: y + h.max(0),
    }
}

fn inset(r: RECT, dx: i32, dy: i32) -> RECT {
    rect(
        r.left + dx,
        r.top + dy,
        r.right - r.left - 2 * dx,
        r.bottom - r.top - 2 * dy,
    )
}

fn width(r: &RECT) -> i32 {
    r.right - r.left
}

fn height(r: &RECT) -> i32 {
    r.bottom - r.top
}

const HEAD: i32 = 60;
const ROW: i32 = 64;

/// Which drawing role a command button has on the current page.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Primary,
    Secondary,
    Segment,
}

fn role(page: usize, i: usize) -> Role {
    match (page, i) {
        (4, 0 | 1) => Role::Segment,
        (0 | 1, 0) | (_, 4) | (4, 2) => Role::Primary,
        _ => Role::Secondary,
    }
}

/// The colour behind a button, so its anti-aliased corners blend in.
fn surface(page: usize, i: usize) -> u32 {
    match (page, i) {
        (0 | 1, 0) => BG,
        (4, 0 | 1) => FIELD,
        _ => CARD,
    }
}

fn button_glyph(page: usize, i: usize, empty_add: bool) -> Option<char> {
    Some(match (page, i) {
        (0, 0 | 4) => G_ADD,
        (0, 1) => G_SHARE,
        (0, 2) => G_MORE,
        (0, 3) => G_SYNC,
        (1, 0 | 4) => G_KEY,
        (1, 1) => G_COPY,
        (1, 2) => G_LINK,
        (1, 3) => G_DELETE,
        (2, 4) if empty_add => G_ADD,
        (2, 4) => G_SYNC,
        (3, 0) => G_RESTORE,
        (3, 4) => G_HISTORY,
        (4, 2) => G_SYNC,
        (4, 3) => G_OPEN,
        _ => return None,
    })
}

pub(super) struct Layout {
    bounds: RECT,
    sidebar: i32,
    x: i32,
    width: i32,
    tiles: [RECT; 3],
    pairing: RECT,
    field: RECT,
    panel: RECT,
    list: RECT,
    cards: [RECT; 3],
    segment: RECT,
    buttons: [RECT; 5],
    nav: [RECT; 5],
    input: RECT,
}

unsafe fn text_width(dc: HDC, font: HFONT, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let text: Vec<u16> = text.encode_utf16().collect();
    let old = SelectObject(dc, font);
    let mut size: SIZE = std::mem::zeroed();
    GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
    SelectObject(dc, old);
    size.cx
}

impl Layout {
    unsafe fn new(hwnd: HWND, s: &State) -> Self {
        let mut bounds = RECT::default();
        GetClientRect(hwnd, &mut bounds);
        let style = &s.style;
        let p = |n| style.px(n);
        let dc = GetDC(hwnd);
        let empty_add = s.snapshot.folders.is_empty();
        let button_w = |i: usize| {
            let label = s.controls[i];
            text_width(dc, style.strong, label)
                + p(30)
                + if button_glyph(s.page, i, empty_add).is_some() {
                    p(24)
                } else {
                    0
                }
        };
        let sidebar = p(232);
        let x = sidebar + p(32);
        let width = (bounds.right - x - p(32)).min(p(1240)).max(p(200));
        let right = x + width;
        let mut buttons = [RECT::default(); 5];
        if s.page < 2 {
            let w = button_w(0).max(p(132));
            buttons[0] = rect(right - w, p(30), w, p(40));
        }
        let mut tiles = [RECT::default(); 3];
        let mut pairing = RECT::default();
        let mut field = RECT::default();
        let mut top = p(112);
        match s.page {
            0 => {
                let tile_w = (width - p(32)) / 3;
                for (i, tile) in tiles.iter_mut().enumerate() {
                    *tile = rect(x + (tile_w + p(16)) * i as i32, top, tile_w, p(92));
                }
                top += p(92 + 16);
            }
            1 => {
                pairing = rect(x, top, width, p(156));
                let copy = button_w(1);
                buttons[1] = rect(right - p(20) - copy, top + p(22), copy, p(34));
                let join = button_w(2);
                buttons[2] = rect(right - p(20) - join, top + p(92), join, p(42));
                field = rect(
                    x + p(20),
                    top + p(92),
                    buttons[2].left - p(10) - x - p(20),
                    p(42),
                );
                top += p(156 + 16);
            }
            _ => {}
        }
        let bottom = bounds.bottom - p(28);
        let available = (bottom - top).max(p(HEAD + 40));
        let (panel, list) = if s.rows.is_empty() {
            (rect(x, top, width, p(282).min(available)), RECT::default())
        } else {
            let wanted = p(HEAD + 4 + 8) + p(ROW) * s.rows.len() as i32;
            let panel = rect(x, top, width, wanted.min(available));
            let list = rect(
                x + p(8),
                top + p(HEAD + 4),
                width - p(16),
                height(&panel) - p(HEAD + 4 + 8),
            );
            (panel, list)
        };
        // Contextual buttons in the list header, right-aligned.
        let head: &[usize] = match s.page {
            0 => &[1, 2, 3],
            1 => &[3],
            3 => &[0],
            _ => &[],
        };
        let mut edge = panel.right - p(14);
        for &i in head.iter().rev() {
            let w = button_w(i);
            buttons[i] = rect(edge - w, panel.top + p(13), w, p(34));
            edge -= w + p(8);
        }
        if s.page < 4 {
            let w = button_w(4).max(p(140));
            buttons[4] = rect(x + (width - w) / 2, panel.top + p(HEAD + 150), w, p(40));
        }
        let mut cards = [RECT::default(); 3];
        let mut segment = RECT::default();
        if s.page == 4 {
            cards[0] = rect(x, p(112), width, p(132));
            cards[1] = rect(x, cards[0].bottom + p(16), width, p(80));
            cards[2] = rect(x, cards[1].bottom + p(16), width, p(80));
            let seg_w = (button_w(0).max(button_w(1))).max(p(120));
            segment = rect(x + p(20), cards[0].top + p(76), seg_w * 2 + p(8), p(42));
            buttons[0] = rect(segment.left + p(4), segment.top + p(4), seg_w, p(34));
            buttons[1] = rect(buttons[0].right, segment.top + p(4), seg_w, p(34));
            let y = cards[1].top + (height(&cards[1]) - p(38)) / 2;
            let check = button_w(2);
            buttons[2] = rect(right - p(20) - check, y, check, p(38));
            let open = button_w(3);
            buttons[3] = rect(buttons[2].left - p(10) - open, y, open, p(38));
        }
        ReleaseDC(hwnd, dc);
        let nav = std::array::from_fn(|i| rect(p(12), p(96 + i as i32 * 46), sidebar - p(24), p(42)));
        let input = rect(
            field.left + p(14),
            field.top + (height(&field) - p(22)) / 2,
            width_of(field) - p(28),
            p(22),
        );
        Self {
            bounds,
            sidebar,
            x,
            width,
            tiles,
            pairing,
            field,
            panel,
            list,
            cards,
            segment,
            buttons,
            nav,
            input,
        }
    }
}

/// The control's own visibility (also true while the main window is hidden).
unsafe fn shown(hwnd: HWND) -> bool {
    GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE != 0
}

fn width_of(r: RECT) -> i32 {
    width(&r)
}

/// Move the child controls in one batch (no intermediate repaints), then
/// repaint the window and its children once.
pub(super) unsafe fn layout(hwnd: HWND, s: &State) {
    let l = Layout::new(hwnd, s);
    let mut moves: Vec<(HWND, RECT)> = Vec::with_capacity(12);
    for (control, r) in s.nav.iter().zip(l.nav) {
        moves.push((*control, r));
    }
    for (control, r) in s.buttons.iter().zip(l.buttons) {
        moves.push((*control, r));
    }
    moves.push((s.list, l.list));
    moves.push((s.input, l.input));
    moves.retain(|(control, r)| {
        let mut now = RECT::default();
        GetWindowRect(*control, &mut now);
        let mut origin = POINT {
            x: now.left,
            y: now.top,
        };
        ScreenToClient(hwnd, &mut origin);
        (origin.x, origin.y, width(&now), height(&now)) != (r.left, r.top, width(r), height(r))
    });
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_NOREDRAW;
    let mut batch = BeginDeferWindowPos(moves.len() as i32);
    for (control, r) in &moves {
        if !batch.is_null() {
            batch = DeferWindowPos(
                batch,
                *control,
                null_mut(),
                r.left,
                r.top,
                width(r),
                height(r),
                flags,
            );
        }
        if batch.is_null() {
            SetWindowPos(*control, null_mut(), r.left, r.top, width(r), height(r), flags);
        }
    }
    if !batch.is_null() {
        EndDeferWindowPos(batch);
    }
    redraw(hwnd);
}

pub(super) unsafe fn redraw(hwnd: HWND) {
    RedrawWindow(
        hwnd,
        null(),
        null_mut(),
        RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
    );
}

// ----- drawing surface ---------------------------------------------------------------

/// Draw into an off-screen bitmap the size of `dest`, then copy it in one blit.
/// `draw` receives the buffer and a rectangle at its origin.
pub(super) unsafe fn buffered(dc: HDC, dest: RECT, draw: impl FnOnce(HDC, RECT)) {
    let (w, h) = (width(&dest), height(&dest));
    if dc.is_null() || w <= 0 || h <= 0 {
        return;
    }
    let buffer = CreateCompatibleDC(dc);
    let bitmap = CreateCompatibleBitmap(dc, w, h);
    if buffer.is_null() || bitmap.is_null() {
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        if !buffer.is_null() {
            DeleteDC(buffer);
        }
        return;
    }
    let previous = SelectObject(buffer, bitmap);
    draw(buffer, rect(0, 0, w, h));
    BitBlt(dc, dest.left, dest.top, w, h, buffer, 0, 0, SRCCOPY);
    SelectObject(buffer, previous);
    DeleteObject(bitmap);
    DeleteDC(buffer);
}

struct Canvas<'a> {
    dc: HDC,
    g: *mut gp::GpGraphics,
    style: &'a Style,
}

impl Drop for Canvas<'_> {
    fn drop(&mut self) {
        if !self.g.is_null() {
            unsafe {
                gp::GdipDeleteGraphics(self.g);
            }
        }
    }
}

impl<'a> Canvas<'a> {
    unsafe fn new(dc: HDC, style: &'a Style) -> Self {
        let mut g = null_mut();
        gp::GdipCreateFromHDC(dc, &mut g);
        if !g.is_null() {
            gp::GdipSetSmoothingMode(g, gp::SmoothingModeAntiAlias);
            gp::GdipSetPixelOffsetMode(g, gp::PixelOffsetModeHalf);
        }
        SetBkMode(dc, TRANSPARENT as i32);
        Self { dc, g, style }
    }

    fn p(&self, n: i32) -> i32 {
        self.style.px(n)
    }

    unsafe fn path(r: RECT, radius: f32) -> *mut gp::GpPath {
        let (x, y, w, h) = (
            r.left as f32,
            r.top as f32,
            width(&r) as f32,
            height(&r) as f32,
        );
        let mut path = null_mut();
        gp::GdipCreatePath(gp::FillModeAlternate, &mut path);
        let radius = radius.min(w / 2.0).min(h / 2.0).max(0.5);
        let d = radius * 2.0;
        gp::GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        gp::GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        gp::GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        gp::GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        gp::GdipClosePathFigure(path);
        path
    }

    /// Plain rectangle: GDI, pixel exact.
    unsafe fn rect(&self, r: RECT, color: u32) {
        let brush = CreateSolidBrush(cr(color));
        FillRect(self.dc, &r, brush);
        DeleteObject(brush);
    }

    unsafe fn fill(&self, r: RECT, radius: i32, color: u32) {
        if width(&r) <= 0 || height(&r) <= 0 {
            return;
        }
        if self.g.is_null() || radius <= 0 {
            return self.rect(r, color);
        }
        let mut brush = null_mut();
        gp::GdipCreateSolidFill(color, &mut brush);
        let path = Self::path(r, radius as f32);
        gp::GdipFillPath(self.g, brush.cast(), path);
        gp::GdipDeletePath(path);
        gp::GdipDeleteBrush(brush.cast());
    }

    unsafe fn stroke(&self, r: RECT, radius: i32, color: u32) {
        if self.g.is_null() || width(&r) <= 1 || height(&r) <= 1 {
            return;
        }
        let path = {
            let (x, y, w, h) = (
                r.left as f32 + 0.5,
                r.top as f32 + 0.5,
                width(&r) as f32 - 1.0,
                height(&r) as f32 - 1.0,
            );
            let mut path = null_mut();
            gp::GdipCreatePath(gp::FillModeAlternate, &mut path);
            let radius = (radius as f32 - 0.5).min(w / 2.0).min(h / 2.0).max(0.5);
            let d = radius * 2.0;
            gp::GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            gp::GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            gp::GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            gp::GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            gp::GdipClosePathFigure(path);
            path
        };
        let mut pen = null_mut();
        gp::GdipCreatePen1(color, 1.0, gp::UnitPixel, &mut pen);
        gp::GdipDrawPath(self.g, pen, path);
        gp::GdipDeletePen(pen);
        gp::GdipDeletePath(path);
    }

    unsafe fn card(&self, r: RECT) {
        let radius = self.p(14);
        self.fill(r, radius, CARD);
        self.stroke(r, radius, BORDER);
    }

    /// Left-to-right gradient, like NetPilot's primary buttons.
    unsafe fn gradient(&self, r: RECT, radius: i32, from: u32, to: u32) {
        if self.g.is_null() {
            return self.fill(r, radius, from);
        }
        let a = gp::PointF {
            X: r.left as f32 - 1.0,
            Y: r.top as f32 - 1.0,
        };
        let b = gp::PointF {
            X: r.right as f32 + 1.0,
            Y: r.bottom as f32 + 1.0,
        };
        let mut brush = null_mut();
        gp::GdipCreateLineBrush(&a, &b, from, to, gp::WrapModeTileFlipXY, &mut brush);
        let path = Self::path(r, radius as f32);
        gp::GdipFillPath(self.g, brush.cast(), path);
        gp::GdipDeletePath(path);
        gp::GdipDeleteBrush(brush.cast());
    }

    unsafe fn circle(&self, cx: f32, cy: f32, radius: f32, color: u32) {
        if self.g.is_null() {
            return;
        }
        let mut brush = null_mut();
        gp::GdipCreateSolidFill(color, &mut brush);
        gp::GdipFillEllipse(
            self.g,
            brush.cast(),
            cx - radius,
            cy - radius,
            radius * 2.0,
            radius * 2.0,
        );
        gp::GdipDeleteBrush(brush.cast());
    }

    unsafe fn text(&self, text: &str, mut r: RECT, font: HFONT, color: u32, flags: u32) {
        if text.is_empty() || width(&r) <= 0 {
            return;
        }
        let text: Vec<u16> = text.encode_utf16().collect();
        let old = SelectObject(self.dc, font);
        SetTextColor(self.dc, cr(color));
        DrawTextW(
            self.dc,
            text.as_ptr(),
            text.len() as i32,
            &mut r,
            flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
        SelectObject(self.dc, old);
    }

    unsafe fn label(&self, text: &str, r: RECT, font: HFONT, color: u32) {
        self.text(text, r, font, color, DT_LEFT | DT_END_ELLIPSIS);
    }

    unsafe fn centered(&self, text: &str, r: RECT, font: HFONT, color: u32) {
        self.text(text, r, font, color, DT_CENTER | DT_END_ELLIPSIS);
    }

    unsafe fn glyph(&self, glyph: char, r: RECT, font: HFONT, color: u32) {
        self.text(glyph.encode_utf8(&mut [0; 4]), r, font, color, DT_CENTER);
    }

    unsafe fn width(&self, text: &str, font: HFONT) -> i32 {
        text_width(self.dc, font, text)
    }

    /// A rounded square with a tinted fill and a glyph.
    unsafe fn badge(&self, r: RECT, glyph: char, color: u32, behind: u32) {
        self.fill(r, self.p(10), mix(behind, color, 0.16));
        self.glyph(glyph, r, self.style.symbol, color);
    }

    /// Status pill: dot + label. Returns its width; `right` is its right edge.
    unsafe fn pill(&self, right: i32, cy: i32, text: &str, color: u32, behind: u32) -> i32 {
        let font = self.style.small_strong;
        let w = self.width(text, font) + self.p(30);
        let h = self.p(24);
        let r = rect(right - w, cy - h / 2, w, h);
        self.fill(r, h / 2, mix(behind, color, 0.14));
        self.circle(
            (r.left + self.p(13)) as f32,
            cy as f32,
            self.style.px(7) as f32 / 2.0,
            color,
        );
        self.label(
            text,
            rect(r.left + self.p(21), r.top, w - self.p(21), h),
            font,
            mix(color, WHITE, 0.2),
        );
        w
    }
}

// ----- window painting -----------------------------------------------------------------

pub(super) unsafe fn paint_window(hwnd: HWND, dc: HDC, s: &State) {
    let mut client = RECT::default();
    GetClientRect(hwnd, &mut client);
    buffered(dc, client, |buffer, _| paint_client(hwnd, buffer, s));
}

fn subtitle(page: usize) -> &'static str {
    match page {
        0 => tr!(
            "Folders kept in sync between your devices.",
            "Các thư mục được đồng bộ giữa các thiết bị của bạn."
        ),
        1 => tr!(
            "Pair a new device or check existing connections.",
            "Ghép đôi thiết bị mới hoặc kiểm tra kết nối."
        ),
        2 => tr!(
            "Recent transfers and connection events.",
            "Các lượt truyền tệp và sự kiện kết nối gần đây."
        ),
        3 => tr!(
            "Recover files replaced or removed by sync.",
            "Khôi phục tệp bị thay thế hoặc xóa khi đồng bộ."
        ),
        _ => tr!(
            "Language, updates and this device.",
            "Ngôn ngữ, cập nhật và thiết bị này."
        ),
    }
}

unsafe fn paint_client(hwnd: HWND, dc: HDC, s: &State) {
    let l = Layout::new(hwnd, s);
    let style = &s.style;
    let cv = Canvas::new(dc, style);
    let p = |n| style.px(n);
    cv.rect(l.bounds, BG);
    sidebar(&cv, &l, s);

    let (x, width) = (l.x, l.width);
    let title_w = if s.page < 2 {
        l.buttons[0].left - x - p(16)
    } else {
        width
    };
    cv.label(
        title(s.page),
        rect(x, p(26), title_w, p(38)),
        style.heading,
        TEXT,
    );
    cv.label(
        subtitle(s.page),
        rect(x, p(64), title_w, p(22)),
        style.font,
        MUTED,
    );

    match s.page {
        0 => {
            let online = s.snapshot.devices.iter().filter(|d| d.online).count();
            let tiles = [
                (
                    tr!("Synced folders", "Thư mục đồng bộ"),
                    s.snapshot.folders.len(),
                    G_FOLDER,
                    ACCENT,
                ),
                (
                    tr!("Devices online", "Thiết bị trực tuyến"),
                    online,
                    G_DEVICE,
                    GOOD,
                ),
                (
                    tr!("Incoming shares", "Lời mời chia sẻ"),
                    s.snapshot.offers.len(),
                    G_SHARE,
                    VIOLET,
                ),
            ];
            for (tile, (name, count, glyph, color)) in l.tiles.iter().zip(tiles) {
                cv.card(*tile);
                cv.badge(
                    rect(tile.left + p(18), tile.top + p(18), p(36), p(36)),
                    glyph,
                    color,
                    CARD,
                );
                let tx = tile.left + p(66);
                cv.label(
                    name,
                    rect(tx, tile.top + p(16), tile.right - tx - p(14), p(20)),
                    style.small,
                    MUTED,
                );
                cv.label(
                    &count.to_string(),
                    rect(tx, tile.top + p(36), tile.right - tx - p(14), p(36)),
                    style.metric,
                    TEXT,
                );
            }
        }
        1 => {
            let card = l.pairing;
            cv.card(card);
            cv.badge(
                rect(card.left + p(20), card.top + p(20), p(36), p(36)),
                G_LINK,
                ACCENT,
                CARD,
            );
            let tx = card.left + p(68);
            let text_right = if shown(s.buttons[1]) {
                l.buttons[1].left - p(12)
            } else {
                card.right - p(20)
            };
            cv.label(
                tr!("Pair a device", "Ghép đôi thiết bị"),
                rect(tx, card.top + p(17), text_right - tx, p(22)),
                style.h2,
                TEXT,
            );
            if let PairingView::Hosting { code, .. } = &s.snapshot.pairing {
                let lead = tr!("Invitation code", "Mã ghép đôi");
                let lead_w = cv.width(lead, style.font) + p(10);
                cv.label(
                    lead,
                    rect(tx, card.top + p(40), lead_w, p(22)),
                    style.font,
                    MUTED,
                );
                cv.label(
                    code,
                    rect(tx + lead_w, card.top + p(38), text_right - tx - lead_w, p(26)),
                    style.code,
                    ACCENT2,
                );
            } else {
                let color = if matches!(s.snapshot.pairing, PairingView::Failed(_)) {
                    BAD
                } else {
                    MUTED
                };
                cv.label(
                    &s.summary,
                    rect(tx, card.top + p(40), text_right - tx, p(22)),
                    style.font,
                    color,
                );
            }
            let focused = GetFocus() == s.input;
            cv.fill(l.field, p(10), FIELD);
            cv.stroke(l.field, p(10), if focused { ACCENT } else { BORDER });
        }
        4 => {
            settings(&cv, &l, s);
            return;
        }
        _ => {}
    }
    panel(&cv, &l, s);
}

unsafe fn sidebar(cv: &Canvas, l: &Layout, s: &State) {
    let style = cv.style;
    let p = |n| style.px(n);
    let h = l.bounds.bottom;
    cv.rect(rect(0, 0, l.sidebar, h), SIDEBAR);
    cv.rect(rect(l.sidebar - 1, 0, 1, h), BORDER);
    let size = p(32);
    let logo = if style.logo.is_null() {
        style.icon
    } else {
        style.logo
    };
    DrawIconEx(
        cv.dc,
        p(22),
        p(26),
        logo,
        size,
        size,
        0,
        null_mut(),
        DI_NORMAL,
    );
    let tx = p(22) + size + p(12);
    cv.label(
        "RustSync",
        rect(tx, p(24), l.sidebar - tx, p(20)),
        style.h2,
        TEXT,
    );
    cv.label(
        &format!("v{}", s.snapshot.version),
        rect(tx, p(43), l.sidebar - tx, p(16)),
        style.small,
        MUTED,
    );

    let card = rect(p(12), h - p(84), l.sidebar - p(24), p(66));
    cv.fill(card, p(12), CARD);
    cv.stroke(card, p(12), BORDER);
    let (state, color) = if s.snapshot.online {
        (tr!("Online", "Trực tuyến"), GOOD)
    } else {
        (tr!("Local network", "Mạng nội bộ"), WARN)
    };
    cv.circle(
        (card.left + p(20)) as f32,
        (card.top + p(23)) as f32,
        p(8) as f32 / 2.0,
        color,
    );
    cv.label(
        &s.snapshot.device_name,
        rect(card.left + p(34), card.top + p(12), width(&card) - p(44), p(22)),
        style.strong,
        TEXT,
    );
    cv.label(
        &format!("{}  ·  {state}", tr!("This device", "Thiết bị này")),
        rect(card.left + p(34), card.top + p(35), width(&card) - p(44), p(18)),
        style.small,
        MUTED,
    );
}

/// The list card: header with count, hint and contextual buttons; the rows
/// are the list box child; an empty state when there are none.
unsafe fn panel(cv: &Canvas, l: &Layout, s: &State) {
    let style = cv.style;
    let p = |n| style.px(n);
    let panel = l.panel;
    cv.card(panel);
    let headings = [
        tr!("Shared folders", "Thư mục chia sẻ"),
        tr!("Paired devices", "Thiết bị đã ghép đôi"),
        tr!("Recent activity", "Hoạt động gần đây"),
        tr!("Restore bin", "Thùng khôi phục"),
    ];
    let heading = headings[s.page.min(3)];
    let tx = panel.left + p(20);
    let head = rect(tx, panel.top, 0, p(HEAD));
    let title_w = cv.width(heading, style.h2);
    let first_button = l
        .buttons
        .iter()
        .enumerate()
        .filter(|(i, b)| {
            *i < 4 && b.top == panel.top + p(13) && shown(s.buttons[*i])
        })
        .map(|(_, b)| b.left)
        .min()
        .unwrap_or(panel.right - p(14));
    cv.label(
        heading,
        rect(tx, head.top, (first_button - tx - p(8)).min(title_w + p(2)), p(HEAD)),
        style.h2,
        TEXT,
    );
    let count = s.rows.len().to_string();
    let count_w = cv.width(&count, style.small_strong) + p(16);
    let badge = rect(tx + title_w + p(10), head.top + p(19), count_w.max(p(24)), p(22));
    if badge.right < first_button - p(8) {
        cv.fill(badge, p(11), mix(CARD, ACCENT, 0.18));
        cv.centered(&count, badge, style.small_strong, mix(ACCENT, WHITE, 0.3));
    }
    if !s.rows.is_empty() && selected(s).is_none() {
        let hint = match s.page {
            0 => tr!(
                "Select a folder to share or manage it",
                "Chọn một thư mục để chia sẻ hoặc quản lý"
            ),
            1 => tr!("Select a device to manage it", "Chọn một thiết bị để quản lý"),
            3 => tr!("Select a file to restore it", "Chọn một tệp để khôi phục"),
            _ => "",
        };
        let left = badge.right + p(16);
        let available = first_button - p(12) - left;
        if !hint.is_empty() && available > p(80) {
            let w = (cv.width(hint, style.small) + p(22)).min(available);
            let r = rect(first_button - p(12) - w, head.top, w, p(HEAD));
            cv.glyph(
                G_INFO,
                rect(r.left, r.top, p(16), p(HEAD)),
                style.symbol_small,
                MUTED,
            );
            cv.label(
                hint,
                rect(r.left + p(22), r.top, w - p(22), p(HEAD)),
                style.small,
                MUTED,
            );
        }
    }
    cv.rect(
        rect(panel.left + 1, panel.top + p(HEAD), width(&panel) - 2, 1),
        BORDER,
    );
    if !s.rows.is_empty() {
        return;
    }
    let titles = [
        tr!("No folders yet", "Chưa có thư mục"),
        tr!("No paired devices", "Chưa có thiết bị ghép đôi"),
        tr!("No activity yet", "Chưa có hoạt động"),
        tr!("Nothing to restore", "Chưa có tệp để khôi phục"),
    ];
    let hints = [
        tr!(
            "Add a folder to start syncing it with your devices.",
            "Thêm một thư mục để bắt đầu đồng bộ với các thiết bị."
        ),
        tr!(
            "Generate a code here, then enter it on your other device.",
            "Tạo mã tại đây rồi nhập mã đó trên thiết bị còn lại."
        ),
        tr!(
            "Changes appear here as your folders sync.",
            "Các thay đổi sẽ hiện ở đây khi thư mục được đồng bộ."
        ),
        tr!(
            "Replaced or deleted files are kept here for 30 days.",
            "Tệp bị thay thế hoặc xóa được giữ tại đây trong 30 ngày."
        ),
    ];
    let glyphs = [G_FOLDER, G_DEVICE, G_HISTORY, G_RESTORE];
    let page = s.page.min(3);
    let cx = panel.left + width(&panel) / 2;
    let top = panel.top + p(HEAD);
    cv.circle(
        cx as f32,
        (top + p(52)) as f32,
        p(28) as f32,
        mix(CARD, ACCENT, 0.16),
    );
    cv.glyph(
        glyphs[page],
        rect(cx - p(28), top + p(24), p(56), p(56)),
        style.symbol_large,
        ACCENT,
    );
    cv.centered(
        titles[page],
        rect(panel.left + p(20), top + p(90), width(&panel) - p(40), p(24)),
        style.h2,
        TEXT,
    );
    cv.centered(
        hints[page],
        rect(panel.left + p(20), top + p(116), width(&panel) - p(40), p(22)),
        style.font,
        MUTED,
    );
}

unsafe fn settings(cv: &Canvas, l: &Layout, s: &State) {
    let style = cv.style;
    let p = |n| style.px(n);
    let lines = [
        (
            G_LANGUAGE,
            tr!("Language", "Ngôn ngữ"),
            tr!(
                "Choose the language of the interface.",
                "Chọn ngôn ngữ cho giao diện."
            )
            .to_string(),
        ),
        (G_SYNC, tr!("Updates", "Cập nhật"), s.summary.clone()),
        (
            G_LAPTOP,
            tr!("This device", "Thiết bị này"),
            format!("{}  ·  {}", s.snapshot.device_name, s.snapshot.device_short),
        ),
    ];
    for (i, (card, (glyph, name, detail))) in l.cards.iter().zip(lines).enumerate() {
        cv.card(*card);
        cv.badge(
            rect(card.left + p(20), card.top + p(20), p(36), p(36)),
            glyph,
            ACCENT,
            CARD,
        );
        let tx = card.left + p(68);
        let right = match i {
            1 => l.buttons[3].left - p(12),
            2 => card.right - p(140),
            _ => card.right - p(20),
        };
        cv.label(
            name,
            rect(tx, card.top + p(17), right - tx, p(22)),
            style.h2,
            TEXT,
        );
        cv.label(
            &detail,
            rect(tx, card.top + p(40), right - tx, p(20)),
            style.small,
            MUTED,
        );
    }
    cv.fill(l.segment, p(12), FIELD);
    cv.stroke(l.segment, p(12), BORDER);
    let device = l.cards[2];
    let font = style.small_strong;
    let version = format!("v{}", s.snapshot.version);
    let w = cv.width(&version, font) + p(24);
    let pill = rect(device.right - p(20) - w, device.top + p(27), w, p(26));
    cv.fill(pill, p(13), mix(CARD, ACCENT, 0.16));
    cv.centered(&version, pill, font, mix(ACCENT, WHITE, 0.3));
}

// ----- owner-drawn controls --------------------------------------------------------------

pub(super) unsafe fn draw_control(s: &State, item: &DRAWITEMSTRUCT) {
    if item.CtlID == 70 {
        let Some(row) = s.rows.get(item.itemID as usize) else {
            return;
        };
        let index = item.itemID as isize;
        buffered(item.hDC, item.rcItem, |dc, r| {
            draw_row(s, dc, r, row, index, item.itemState)
        });
        return;
    }
    buffered(item.hDC, item.rcItem, |dc, r| {
        let cv = Canvas::new(dc, &s.style);
        if (100..105).contains(&item.CtlID) {
            draw_nav(&cv, s, r, (item.CtlID - 100) as usize, item);
        } else if (200..205).contains(&item.CtlID) {
            draw_button(&cv, s, r, (item.CtlID - 200) as usize, item);
        }
    });
}

/// Set by the `hover` subclass while the pointer is over the control.
unsafe fn is_hot(item: &DRAWITEMSTRUCT) -> bool {
    !GetPropW(item.hwndItem, wide("hot").as_ptr()).is_null()
}

unsafe fn draw_nav(cv: &Canvas, s: &State, r: RECT, i: usize, item: &DRAWITEMSTRUCT) {
    let style = cv.style;
    let p = |n| style.px(n);
    cv.rect(r, SIDEBAR);
    let active = s.page == i;
    let hot = is_hot(item);
    if active {
        cv.fill(r, p(10), mix(SIDEBAR, ACCENT, 0.16));
        cv.fill(
            rect(r.left, r.top + p(11), p(3), height(&r) - p(22)),
            p(2),
            ACCENT,
        );
    } else if hot {
        cv.fill(r, p(10), mix(SIDEBAR, WHITE, 0.05));
    }
    if item.itemState & ODS_FOCUS != 0 && item.itemState & ODS_NOFOCUSRECT == 0 {
        cv.stroke(r, p(10), ACCENT);
    }
    let color = if active {
        TEXT
    } else if hot {
        TEXT2
    } else {
        MUTED
    };
    cv.glyph(
        NAV_GLYPHS[i],
        rect(r.left + p(12), r.top, p(22), height(&r)),
        style.symbol,
        if active { ACCENT2 } else { color },
    );
    cv.label(
        title(i),
        rect(r.left + p(46), r.top, width(&r) - p(52), height(&r)),
        if active { style.strong } else { style.font },
        color,
    );
}

unsafe fn draw_button(cv: &Canvas, s: &State, r: RECT, i: usize, item: &DRAWITEMSTRUCT) {
    let style = cv.style;
    let p = |n| style.px(n);
    let behind = surface(s.page, i);
    cv.rect(r, behind);
    let disabled = item.itemState & ODS_DISABLED != 0;
    let pressed = item.itemState & ODS_SELECTED != 0;
    let focused = item.itemState & ODS_FOCUS != 0 && item.itemState & ODS_NOFOCUSRECT == 0;
    let hot = !disabled && is_hot(item);
    let radius = p(10);
    let role = role(s.page, i);
    let selected_language = s.page == 4
        && i == if crate::i18n::vietnamese() { 1 } else { 0 };
    let fg = match role {
        _ if disabled => DIM,
        Role::Primary => WHITE,
        Role::Segment if selected_language => TEXT,
        Role::Segment if hot => TEXT2,
        Role::Segment => MUTED,
        Role::Secondary => TEXT,
    };
    match role {
        _ if disabled => {
            // Clearly inactive: no fill, faint outline.
            cv.stroke(r, radius, mix(behind, BORDER, 0.8));
        }
        Role::Primary => {
            let (a, b) = if pressed {
                (mix(ACCENT, 0xFF000000, 0.15), mix(ACCENT2, 0xFF000000, 0.25))
            } else if hot {
                (mix(ACCENT, WHITE, 0.12), mix(ACCENT, ACCENT2, 0.7))
            } else {
                (ACCENT, mix(ACCENT, ACCENT2, 0.55))
            };
            cv.gradient(r, radius, a, b);
        }
        Role::Segment => {
            if selected_language {
                cv.fill(r, p(9), mix(FIELD, ACCENT, 0.24));
            } else if hot {
                cv.fill(r, p(9), mix(FIELD, WHITE, 0.05));
            }
        }
        Role::Secondary => {
            let base = mix(behind, WHITE, 0.045);
            let fill = if pressed {
                behind
            } else if hot {
                mix(behind, WHITE, 0.08)
            } else {
                base
            };
            cv.fill(r, radius, fill);
            cv.stroke(
                r,
                radius,
                if hot {
                    mix(BORDER, WHITE, 0.15)
                } else {
                    mix(BORDER, WHITE, 0.04)
                },
            );
        }
    }
    if focused {
        cv.stroke(r, radius, ACCENT2);
    }
    let label = read(item.hwndItem);
    let glyph = button_glyph(s.page, i, s.snapshot.folders.is_empty());
    let text_w = cv.width(&label, style.strong);
    let glyph_w = if glyph.is_some() { p(24) } else { 0 };
    let x = r.left + ((width(&r) - text_w - glyph_w) / 2).max(p(8));
    if let Some(glyph) = glyph {
        let color = match role {
            Role::Secondary if !disabled => mix(ACCENT, WHITE, 0.25),
            _ => fg,
        };
        cv.glyph(glyph, rect(x, r.top, p(18), height(&r)), style.symbol_small, color);
    }
    cv.label(
        &label,
        rect(x + glyph_w, r.top, r.right - x - glyph_w - p(6), height(&r)),
        style.strong,
        fg,
    );
}

/// Hovered row of the list (`-1` = none); bit 0 set when the pointer is on
/// the row's "…" button.
pub(super) static HOVER: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(-1);

unsafe fn draw_row(s: &State, dc: HDC, r: RECT, row: &Row, index: isize, state: u32) {
    let cv = Canvas::new(dc, &s.style);
    let style = &s.style;
    let p = |n| style.px(n);
    let hover = HOVER.load(std::sync::atomic::Ordering::Relaxed);
    let hot = hover >= 0 && hover >> 1 == index;
    let more_hot = hot && hover & 1 == 1;
    let selected = state & ODS_SELECTED != 0;
    let focused = state & ODS_FOCUS != 0 && state & ODS_NOFOCUSRECT == 0;
    cv.rect(r, CARD);
    let body = inset(r, 0, p(2));
    let back = if selected {
        mix(CARD, ACCENT, 0.13)
    } else if hot {
        CARD_HI
    } else {
        CARD
    };
    if selected || hot {
        cv.fill(body, p(10), back);
    } else if index > 0 {
        cv.rect(rect(r.left + p(12), r.top, width(&r) - p(24), 1), BORDER);
    }
    if selected {
        cv.fill(
            rect(r.left, body.top + p(14), p(3), height(&body) - p(28)),
            p(2),
            ACCENT,
        );
    }
    if focused && selected {
        cv.stroke(body, p(10), mix(back, ACCENT, 0.45));
    }
    let tone = tone_color(row.tone);
    let cy = r.top + height(&r) / 2;
    cv.badge(
        rect(r.left + p(14), cy - p(18), p(36), p(36)),
        row.glyph,
        tone,
        back,
    );
    let mut right = r.right - p(12);
    if row.more {
        let button = rect(right - p(32), cy - p(16), p(32), p(32));
        if more_hot {
            cv.fill(button, p(8), mix(back, WHITE, 0.08));
        }
        cv.glyph(
            G_MORE,
            button,
            style.symbol,
            if more_hot || selected { TEXT } else { MUTED },
        );
        right = button.left - p(8);
    }
    if !row.status.is_empty() {
        let w = cv.pill(right, cy, &row.status, tone, back);
        right -= w + p(12);
    }
    let x = r.left + p(62);
    let text_w = right - x;
    cv.label(
        &row.name,
        rect(x, r.top + p(12), text_w, p(21)),
        style.strong,
        TEXT,
    );
    let line = rect(x, r.top + p(33), text_w, p(19));
    let mut meta = row.meta.clone();
    if !meta.is_empty() && !row.path.is_empty() {
        meta.push_str("  ·  ");
    }
    let meta_w = cv.width(&meta, style.small).min(width(&line));
    cv.label(&meta, rect(line.left, line.top, meta_w, height(&line)), style.small, MUTED);
    if !row.path.is_empty() {
        // Paths lose their middle, keeping the drive and the folder name.
        cv.text(
            &row.path,
            rect(line.left + meta_w, line.top, width(&line) - meta_w, height(&line)),
            style.small,
            DIM,
            DT_LEFT | DT_PATH_ELLIPSIS,
        );
    }
}

/// Area of a list row's "…" button, relative to the list box.
pub(super) fn more_zone(item: RECT, dpi: i32) -> RECT {
    let px = |n: i32| (n * dpi + 48) / 96;
    let cy = item.top + height(&item) / 2;
    rect(item.right - px(48), cy - px(18), px(40), px(36))
}

// ----- control subclasses ----------------------------------------------------------------

unsafe fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    TrackMouseEvent(&mut track);
}

/// Buttons: repaint on hover, never erase (the owner draw covers everything).
pub(super) unsafe extern "system" fn hover(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE => {
            if GetPropW(hwnd, wide("hot").as_ptr()).is_null() {
                SetPropW(hwnd, wide("hot").as_ptr(), 1usize as HANDLE);
                track_leave(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_MOUSELEAVE => {
            RemovePropW(hwnd, wide("hot").as_ptr());
            InvalidateRect(hwnd, null(), 0);
        }
        WM_NCDESTROY => {
            RemovePropW(hwnd, wide("hot").as_ptr());
            RemoveWindowSubclass(hwnd, Some(hover), 1);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, message, w, l)
}

unsafe fn item_rect(list: HWND, index: isize) -> RECT {
    let mut r = RECT::default();
    if index >= 0 {
        SendMessageW(list, LB_GETITEMRECT, index as usize, &mut r as *mut RECT as isize);
    }
    r
}

unsafe fn item_at(list: HWND, l: LPARAM) -> isize {
    let hit = SendMessageW(list, LB_ITEMFROMPOINT, 0, l);
    if (hit >> 16) & 0xFFFF != 0 {
        -1
    } else {
        hit & 0xFFFF
    }
}

unsafe fn set_hover(list: HWND, value: isize) {
    let old = HOVER.swap(value, std::sync::atomic::Ordering::Relaxed);
    if old != value {
        for v in [old, value] {
            if v >= 0 {
                let r = item_rect(list, v >> 1);
                InvalidateRect(list, &r, 0);
            }
        }
    }
}

fn point(l: LPARAM) -> POINT {
    POINT {
        x: (l & 0xFFFF) as i16 as i32,
        y: ((l >> 16) & 0xFFFF) as i16 as i32,
    }
}

/// List box: double-buffered painting, row hover, the "…" button and the
/// context menu. `dpi` is the subclass data.
pub(super) unsafe extern "system" fn list_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    dpi: usize,
) -> LRESULT {
    let parent = GetParent(hwnd);
    match message {
        WM_ERASEBKGND => return 1,
        WM_PAINT | WM_PRINTCLIENT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = if message == WM_PAINT {
                BeginPaint(hwnd, &mut paint)
            } else {
                w as HDC
            };
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client);
            buffered(dc, client, |buffer, r| {
                let brush = CreateSolidBrush(cr(CARD));
                FillRect(buffer, &r, brush);
                DeleteObject(brush);
                DefSubclassProc(hwnd, WM_PRINTCLIENT, buffer as usize, PRF_CLIENT as isize);
            });
            if message == WM_PAINT {
                EndPaint(hwnd, &paint);
            }
            return 0;
        }
        WM_MOUSEMOVE => {
            let index = item_at(hwnd, l);
            let value = if index < 0 {
                -1
            } else {
                let on_more = PtInRect(&more_zone(item_rect(hwnd, index), dpi as i32), point(l));
                index << 1 | isize::from(on_more != 0)
            };
            track_leave(hwnd);
            set_hover(hwnd, value);
        }
        WM_MOUSELEAVE => set_hover(hwnd, -1),
        WM_LBUTTONUP => {
            let result = DefSubclassProc(hwnd, message, w, l);
            let index = item_at(hwnd, l);
            if index >= 0
                && index == SendMessageW(hwnd, LB_GETCURSEL, 0, 0)
                && PtInRect(&more_zone(item_rect(hwnd, index), dpi as i32), point(l)) != 0
            {
                PostMessageW(parent, ROW_MENU, index as usize, 0);
            }
            return result;
        }
        WM_RBUTTONDOWN => {
            let index = item_at(hwnd, l);
            if index >= 0 && index != SendMessageW(hwnd, LB_GETCURSEL, 0, 0) {
                SendMessageW(hwnd, LB_SETCURSEL, index as usize, 0);
                SendMessageW(
                    parent,
                    WM_COMMAND,
                    70 | (LBN_SELCHANGE as usize) << 16,
                    hwnd as isize,
                );
            }
            SetFocus(hwnd);
            return 0;
        }
        WM_CONTEXTMENU => {
            let index = SendMessageW(hwnd, LB_GETCURSEL, 0, 0);
            if index >= 0 {
                PostMessageW(parent, ROW_MENU, index as usize, l);
            }
            return 0;
        }
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(list_proc), 2);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, message, w, l)
}

/// Where to open a row's menu: at the pointer, or under its "…" button.
pub(super) unsafe fn row_menu_point(list: HWND, index: usize, l: LPARAM, dpi: i32) -> POINT {
    if l != 0 && l != -1 {
        return point(l);
    }
    let zone = more_zone(item_rect(list, index as isize), dpi);
    let mut at = POINT {
        x: zone.left,
        y: zone.bottom,
    };
    ClientToScreen(list, &mut at);
    at
}
