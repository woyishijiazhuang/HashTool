#![windows_subsystem = "windows"]

mod fmt;
mod hashing;

use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use fmt::{format_local_time, format_size, group_decimal, group_u64};
use hashing::{
    spawn_worker, Entry, EntryKind, MsgProgress, Shared, WM_APP_ENTRY, WM_APP_IDLE,
    WM_APP_PROGRESS, WM_APP_STARTED,
};

type Color = u32;

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

const C_BG: Color = rgb(244, 246, 250);
const C_CARD: Color = rgb(255, 255, 255);
const C_BORDER: Color = rgb(226, 232, 240);
const C_BORDER_DARK: Color = rgb(203, 213, 225);
const C_DIVIDER: Color = rgb(238, 242, 247);
const C_TEXT: Color = rgb(15, 23, 42);
const C_SUBTEXT: Color = rgb(100, 116, 139);
const C_MUTED: Color = rgb(148, 163, 184);
const C_ACCENT: Color = rgb(37, 99, 235);
const C_ACCENT_HOVER: Color = rgb(29, 78, 216);
const C_ACCENT_PRESSED: Color = rgb(30, 64, 175);
const C_SUCCESS: Color = rgb(21, 128, 61);
const C_ERROR: Color = rgb(220, 38, 38);
const C_WARN: Color = rgb(180, 83, 9);
const C_HOVER: Color = rgb(241, 245, 249);
const C_PRESSED: Color = rgb(226, 232, 240);
const C_BTN_DISABLED_BG: Color = rgb(226, 232, 240);
const C_BTN_DISABLED_TEXT: Color = rgb(148, 163, 184);
const C_TRACK: Color = rgb(226, 232, 240);
const C_THUMB: Color = rgb(203, 213, 225);
const C_THUMB_HOVER: Color = rgb(148, 163, 184);
const C_DROP_BG: Color = rgb(250, 251, 253);

const BTN_SELECT: u8 = 1;
const BTN_CLOSE: u8 = 2;
const BTN_COPY: u8 = 3;

const WM_APP_OPEN_DIALOG: u32 = WM_APP + 10;
static OPEN_DIALOG_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Default, Debug)]
struct Rect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

impl Rect {
    fn new(l: i32, t: i32, r: i32, b: i32) -> Self {
        Rect { l, t, r, b }
    }
    fn w(&self) -> i32 {
        (self.r - self.l).max(0)
    }
    fn h(&self) -> i32 {
        (self.b - self.t).max(0)
    }
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
    fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.l + dx, self.t + dy, self.r + dx, self.b + dy)
    }
    fn to_win(&self) -> RECT {
        RECT {
            left: self.l,
            top: self.t,
            right: self.r,
            bottom: self.b,
        }
    }
}

#[derive(Default)]
struct CardLayout {
    entry_index: Option<usize>, // None 表示当前正在计算的卡片
    rect: Rect,
    title: Rect,
    path: Rect,
    info: Rect,
    divider: Rect,
    rows: [Rect; 4],
    footer: Rect,
    bar: Rect,
}

struct ButtonLayout {
    id: u8,
    rect: Rect,
    primary: bool,
    enabled: bool,
}

struct Fonts {
    title: HFONT,
    subtitle: HFONT,
    card_title: HFONT,
    card_title_sm: HFONT,
    body: HFONT,
    body_bold: HFONT,
    mono: HFONT,
    mono_bold: HFONT,
    mono_sm: HFONT,
    mono_xs: HFONT,
    hero: HFONT,
}

struct App {
    hwnd: HWND,
    dpi: i32,
    fonts: Fonts,
    client_w: i32,
    client_h: i32,
    header_h: i32,
    footer_h: i32,
    results: Vec<Entry>,
    current: Option<Entry>,
    progress_pct: i32,
    progress_mbps: f64,
    scroll_y: i32,
    content_h: i32,
    cards: Vec<CardLayout>,
    buttons: Vec<ButtonLayout>,
    hover_btn: Option<u8>,
    pressed_btn: Option<u8>,
    hover_hash: Option<(usize, usize)>,
    hover_scrollbar: bool,
    sb_drag_offset: Option<i32>,
    tracking_mouse: bool,
    sb_visible: bool,
    status: String,
    status_color: Color,
    batch_start: usize,
    pending_count: usize,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    worker_running: bool,
    closing: bool,
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            for f in [
                self.fonts.title,
                self.fonts.subtitle,
                self.fonts.card_title,
                self.fonts.card_title_sm,
                self.fonts.body,
                self.fonts.body_bold,
                self.fonts.mono,
                self.fonts.mono_bold,
                self.fonts.mono_sm,
                self.fonts.mono_xs,
                self.fonts.hero,
            ] {
                if !f.is_null() {
                    DeleteObject(f as HGDIOBJ);
                }
            }
        }
    }
}

fn mul_div(v: i32, num: i32, den: i32) -> i32 {
    ((v as i64 * num as i64 + (den as i64) / 2) / den as i64) as i32
}

impl App {
    fn s(&self, v: i32) -> i32 {
        mul_div(v, self.dpi, 96)
    }

    fn view_height(&self) -> i32 {
        (self.client_h - self.header_h - self.footer_h).max(0)
    }

    fn max_scroll(&self) -> i32 {
        (self.content_h - self.view_height()).max(0)
    }

    fn invalidate(&self) {
        unsafe {
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    fn set_status(&mut self, text: impl Into<String>, color: Color) {
        self.status = text.into();
        self.status_color = color;
    }

    // -----------------------------------------------------------------------
    // 布局
    // -----------------------------------------------------------------------

    fn recompute_layout(&mut self) {
        let view_h = self.view_height();
        let (cards, total_h) = self.build_cards(self.s(16));
        self.sb_visible = total_h > view_h;
        if self.sb_visible {
            let (cards2, total_h2) = self.build_cards(self.s(30));
            self.cards = cards2;
            self.content_h = total_h2;
        } else {
            self.cards = cards;
            self.content_h = total_h;
        }
        let max_scroll = (self.content_h - view_h).max(0);
        self.scroll_y = self.scroll_y.clamp(0, max_scroll);
        self.build_buttons();
    }

    fn displayed_total(&self) -> usize {
        (self.results.len() + self.pending_count).max(1)
    }

    fn build_cards(&self, margin_right: i32) -> (Vec<CardLayout>, i32) {
        let margin_l = self.s(16);
        let top_pad = self.s(12);
        let gap = self.s(12);
        let card_w = (self.client_w - margin_l - margin_right).max(self.s(160));
        let mut y = top_pad;
        let mut cards: Vec<CardLayout> = Vec::new();

        for (i, e) in self.results.iter().enumerate() {
            let card_top = y;
            let card_left = margin_l;
            let card_right = margin_l + card_w;
            let pad = self.s(16);
            let inner_l = card_left + pad;
            let inner_r = card_right - pad;
            let mut layout = CardLayout {
                entry_index: Some(i),
                ..CardLayout::default()
            };
            match e.kind {
                EntryKind::Ok => {
                    let title_h = self.s(24);
                    let line_h = self.s(20);
                    let row_h = self.s(26);
                    let gap1 = self.s(10);
                    let gap2 = self.s(8);
                    let gap3 = self.s(8);
                    let footer_h = self.s(20);
                    let mut cy = card_top + pad;
                    layout.title = Rect::new(inner_l, cy, inner_r, cy + title_h);
                    cy += title_h;
                    layout.path = Rect::new(inner_l, cy, inner_r, cy + line_h);
                    cy += line_h;
                    layout.info = Rect::new(inner_l, cy, inner_r, cy + line_h);
                    cy += line_h + gap1;
                    layout.divider = Rect::new(inner_l, cy, inner_r, cy + 1);
                    cy += 1 + gap2;
                    for row in layout.rows.iter_mut() {
                        *row = Rect::new(inner_l - self.s(6), cy, inner_r + self.s(6), cy + row_h);
                        cy += row_h;
                    }
                    cy += gap3;
                    layout.footer = Rect::new(inner_l, cy, inner_r, cy + footer_h);
                    cy += footer_h + pad;
                    layout.rect = Rect::new(card_left, card_top, card_right, cy);
                }
                EntryKind::Failed => {
                    let title_h = self.s(24);
                    let line_h = self.s(20);
                    let mut cy = card_top + pad;
                    layout.title = Rect::new(inner_l, cy, inner_r, cy + title_h);
                    cy += title_h;
                    layout.path = Rect::new(inner_l, cy, inner_r, cy + line_h);
                    cy += line_h;
                    layout.info = Rect::new(inner_l, cy, inner_r, cy + line_h);
                    cy += line_h;
                    layout.footer = Rect::new(inner_l, cy, inner_r, cy + line_h);
                    cy += line_h + pad;
                    layout.rect = Rect::new(card_left, card_top, card_right, cy);
                }
                EntryKind::Folder | EntryKind::NotFound => {
                    let pad_small = self.s(13);
                    let line_h = self.s(22);
                    let cy = card_top + pad_small;
                    layout.title = Rect::new(inner_l, cy, inner_r, cy + line_h);
                    layout.rect =
                        Rect::new(card_left, card_top, card_right, cy + line_h + pad_small);
                }
            }
            y = layout.rect.b + gap;
            cards.push(layout);
        }

        if let Some(cur) = &self.current {
            let card_top = y;
            let card_left = margin_l;
            let card_right = margin_l + card_w;
            let pad = self.s(16);
            let inner_l = card_left + pad;
            let inner_r = card_right - pad;
            let title_h = self.s(24);
            let line_h = self.s(20);
            let footer_h = self.s(20);
            let bar_h = self.s(8);
            let mut layout = CardLayout {
                entry_index: None,
                ..CardLayout::default()
            };
            let mut cy = card_top + pad;
            layout.title = Rect::new(inner_l, cy, inner_r, cy + title_h);
            cy += title_h;
            layout.path = Rect::new(inner_l, cy, inner_r, cy + line_h);
            cy += line_h;
            layout.info = Rect::new(inner_l, cy, inner_r, cy + line_h);
            cy += line_h + self.s(12);
            layout.footer = Rect::new(inner_l, cy, inner_r, cy + footer_h);
            cy += footer_h + self.s(6);
            layout.bar = Rect::new(inner_l, cy, inner_r, cy + bar_h);
            cy += bar_h + pad;
            layout.rect = Rect::new(card_left, card_top, card_right, cy);
            let _ = cur;
            y = layout.rect.b + gap;
            cards.push(layout);
        }

        let total = if cards.is_empty() {
            y
        } else {
            (y - gap).max(0)
        };
        (cards, total)
    }

    fn batch_has_ok(&self) -> bool {
        let start = self.batch_start.min(self.results.len());
        self.results[start..].iter().any(|e| e.kind == EntryKind::Ok)
    }

    fn build_buttons(&mut self) {
        let bh = self.s(32);
        let gap = self.s(8);
        let right = self.client_w - self.s(16);
        let y = self.client_h - self.footer_h + (self.footer_h - bh) / 2;
        let close_w = self.s(76);
        let select_w = self.s(108);
        let copy_w = self.s(118);
        let copy_rect = Rect::new(right - copy_w, y, right, y + bh);
        let select_rect = Rect::new(copy_rect.l - gap - select_w, y, copy_rect.l - gap, y + bh);
        let close_rect = Rect::new(select_rect.l - gap - close_w, y, select_rect.l - gap, y + bh);
        let has_ok = self.batch_has_ok();
        self.buttons = vec![
            ButtonLayout {
                id: BTN_SELECT,
                rect: select_rect,
                primary: false,
                enabled: true,
            },
            ButtonLayout {
                id: BTN_CLOSE,
                rect: close_rect,
                primary: false,
                enabled: true,
            },
            ButtonLayout {
                id: BTN_COPY,
                rect: copy_rect,
                primary: true,
                enabled: has_ok,
            },
        ];
    }

    fn scrollbar_geometry(&self) -> Option<(Rect, Rect)> {
        if !self.sb_visible {
            return None;
        }
        let view_h = self.view_height();
        if self.content_h <= view_h || view_h <= self.s(40) {
            return None;
        }
        let track_top = self.header_h + self.s(8);
        let track_bottom = self.client_h - self.footer_h - self.s(8);
        let track_h = track_bottom - track_top;
        if track_h <= self.s(24) {
            return None;
        }
        let track = Rect::new(self.client_w - self.s(13), track_top, self.client_w - self.s(5), track_bottom);
        let thumb_h = ((view_h as i64 * track_h as i64) / self.content_h as i64) as i32;
        let thumb_h = thumb_h.max(self.s(36)).min(track_h);
        let max_scroll = (self.content_h - view_h).max(1);
        let usable = (track_h - thumb_h).max(0);
        let thumb_top = track_top
            + ((usable as f64 * self.scroll_y as f64 / max_scroll as f64).round() as i32)
                .clamp(0, usable);
        let thumb = Rect::new(track.l, thumb_top, track.r, thumb_top + thumb_h);
        Some((track, thumb))
    }

    fn scroll_to_bottom(&mut self) {
        self.scroll_y = self.max_scroll();
    }

    fn set_scroll(&mut self, y: i32) {
        let max_scroll = self.max_scroll();
        let clamped = y.clamp(0, max_scroll);
        if clamped != self.scroll_y {
            self.scroll_y = clamped;
            self.hover_hash = None;
            self.invalidate();
        }
    }

    // -----------------------------------------------------------------------
    // 数据与任务
    // -----------------------------------------------------------------------

    fn enqueue_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let was_running = self.worker_running;
        if !was_running {
            self.batch_start = self.results.len();
        }
        self.pending_count += paths.len();
        self.shared.enqueue(paths);
        if !was_running {
            self.start_worker();
            self.set_status("正在计算…", C_SUBTEXT);
        }
        self.recompute_layout();
        self.scroll_to_bottom();
        self.invalidate();
    }

    fn start_worker(&mut self) {
        self.shared.reset_cancel();
        self.shared.set_hwnd(self.hwnd);
        self.worker_running = true;
        self.worker = Some(spawn_worker(self.shared.clone()));
    }

    fn on_started(&mut self, entry: Entry) {
        self.current = Some(entry);
        self.progress_pct = 0;
        self.progress_mbps = 0.0;
        self.recompute_layout();
        if self.sb_visible {
            self.scroll_to_bottom();
        }
        self.invalidate();
    }

    fn on_progress(&mut self, p: MsgProgress) {
        self.progress_pct = p.percent;
        self.progress_mbps = p.mbps;
        self.invalidate();
    }

    fn on_entry(&mut self, entry: Entry) {
        self.results.push(entry);
        self.current = None;
        self.pending_count = self.pending_count.saturating_sub(1);
        self.progress_pct = 0;
        self.progress_mbps = 0.0;
        self.recompute_layout();
        if self.sb_visible {
            self.scroll_to_bottom();
        }
        self.invalidate();
    }

    fn on_idle(&mut self) {
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        self.worker_running = false;
        self.current = None;
        if !self.shared.queue_is_empty() {
            self.start_worker();
            return;
        }
        self.finalize_batch();
        self.recompute_layout();
        self.invalidate();
    }

    fn batch_copy_info(&self) -> (usize, usize, String) {
        let start = self.batch_start.min(self.results.len());
        let slice = &self.results[start..];
        let total = slice.len();
        let ok: Vec<&Entry> = slice.iter().filter(|e| e.kind == EntryKind::Ok).collect();
        let multi = total > 1;
        let text = ok
            .iter()
            .map(|e| {
                if multi {
                    format!("{}  {}", e.sha256, e.name)
                } else {
                    e.sha256.clone()
                }
            })
            .collect::<Vec<_>>()
            .join("\r\n");
        (total, ok.len(), text)
    }

    fn finalize_batch(&mut self) {
        let (total, ok_count, text) = self.batch_copy_info();
        if total == 0 {
            return;
        }
        if ok_count == 0 {
            self.set_status("没有成功计算任何文件。", C_ERROR);
            return;
        }
        if self.copy_text(&text) {
            if total > 1 {
                self.set_status(
                    format!("已把 {} 个 SHA256 复制到剪贴板（每行：哈希  文件名）", ok_count),
                    C_SUCCESS,
                );
            } else {
                self.set_status("SHA256 已复制到剪贴板，可直接粘贴使用", C_SUCCESS);
            }
        } else {
            self.set_status("剪贴板写入失败，请手动选中复制", C_WARN);
        }
    }

    fn copy_text(&self, text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            for attempt in 0..8 {
                if OpenClipboard(self.hwnd) != 0 {
                    let _ = EmptyClipboard();
                    let bytes = wide.len() * size_of::<u16>();
                    let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
                    if handle.is_null() {
                        CloseClipboard();
                        return false;
                    }
                    let ptr = GlobalLock(handle) as *mut u16;
                    if ptr.is_null() {
                        GlobalUnlock(handle);
                        GlobalFree(handle);
                        CloseClipboard();
                        return false;
                    }
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                    GlobalUnlock(handle);
                    if SetClipboardData(CF_UNICODETEXT as u32, handle).is_null() {
                        GlobalFree(handle);
                        CloseClipboard();
                        return false;
                    }
                    CloseClipboard();
                    return true;
                }
                if attempt < 7 {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        false
    }

    // -----------------------------------------------------------------------
    // 输入事件
    // -----------------------------------------------------------------------

    fn hit_button(&self, x: i32, y: i32) -> Option<u8> {
        self.buttons
            .iter()
            .find(|b| b.enabled && b.rect.contains(x, y))
            .map(|b| b.id)
    }

    fn hit_hash(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        if y < self.header_h || y >= self.client_h - self.footer_h {
            return None;
        }
        let cy = y - self.header_h + self.scroll_y;
        for card in &self.cards {
            let Some(idx) = card.entry_index else {
                continue;
            };
            if card.rect.contains(x, cy) {
                for (k, row) in card.rows.iter().enumerate() {
                    if row.contains(x, cy) {
                        return Some((idx, k));
                    }
                }
                return None;
            }
        }
        None
    }

    fn hit_scrollbar(&self, x: i32, y: i32) -> Option<(bool, bool)> {
        self.scrollbar_geometry().map(|(track, thumb)| {
            (thumb.contains(x, y), track.contains(x, y))
        })
    }

    fn apply_cursor(&self) {
        let hand = self.hover_btn.is_some() || self.hover_hash.is_some();
        unsafe {
            let cursor = LoadCursorW(null_mut(), if hand { IDC_HAND } else { IDC_ARROW });
            SetCursor(cursor);
        }
    }

    fn track_mouse_leave(&mut self) {
        if !self.tracking_mouse {
            let mut tme: TRACKMOUSEEVENT = unsafe { std::mem::zeroed() };
            tme.cbSize = size_of::<TRACKMOUSEEVENT>() as u32;
            tme.dwFlags = TME_LEAVE;
            tme.hwndTrack = self.hwnd;
            tme.dwHoverTime = 0;
            unsafe {
                TrackMouseEvent(&mut tme);
            }
            self.tracking_mouse = true;
        }
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        self.track_mouse_leave();
        if let Some(offset) = self.sb_drag_offset {
            if let Some((track, thumb)) = self.scrollbar_geometry() {
                let usable = (track.h() - thumb.h()).max(1);
                let pos = ((y - offset) - track.t).clamp(0, usable);
                let max_scroll = self.max_scroll();
                let target =
                    (pos as f64 * max_scroll as f64 / usable as f64).round() as i32;
                self.set_scroll(target);
            }
            return;
        }
        let hover_btn = self.hit_button(x, y);
        let hover_hash = self.hit_hash(x, y);
        let hover_sb = self
            .hit_scrollbar(x, y)
            .map(|(thumb, track)| thumb || track)
            .unwrap_or(false);
        let changed = hover_btn != self.hover_btn
            || hover_hash != self.hover_hash
            || hover_sb != self.hover_scrollbar;
        if changed {
            self.hover_btn = hover_btn;
            self.hover_hash = hover_hash;
            self.hover_scrollbar = hover_sb;
            self.invalidate();
        }
        self.apply_cursor();
    }

    fn on_mouse_leave(&mut self) {
        self.tracking_mouse = false;
        if self.hover_btn.is_some() || self.hover_hash.is_some() || self.hover_scrollbar {
            self.hover_btn = None;
            self.hover_hash = None;
            self.hover_scrollbar = false;
            self.invalidate();
        }
    }

    fn on_lbutton_down(&mut self, x: i32, y: i32) {
        if self.sb_drag_offset.is_none() {
            if let Some((thumb_hit, track_hit)) = self.hit_scrollbar(x, y) {
                if let Some((_track, thumb)) = self.scrollbar_geometry() {
                    if thumb_hit {
                        self.sb_drag_offset = Some(y - thumb.t);
                        unsafe {
                            SetCapture(self.hwnd);
                        }
                        self.hover_scrollbar = true;
                        self.invalidate();
                        return;
                    } else if track_hit {
                        let page = (self.view_height() * 3 / 4).max(self.s(40));
                        if y < thumb.t {
                            self.set_scroll(self.scroll_y - page);
                        } else {
                            self.set_scroll(self.scroll_y + page);
                        }
                        return;
                    }
                }
            }
        }
        if let Some(id) = self.hit_button(x, y) {
            self.pressed_btn = Some(id);
            unsafe {
                SetCapture(self.hwnd);
            }
            self.invalidate();
            return;
        }
        if let Some((idx, k)) = self.hit_hash(x, y) {
            let mut result: Option<(&'static str, bool)> = None;
            if let Some(entry) = self.results.get(idx) {
                let (label, value) = match k {
                    0 => ("MD5", entry.md5.as_str()),
                    1 => ("SHA1", entry.sha1.as_str()),
                    2 => ("SHA256", entry.sha256.as_str()),
                    _ => ("SHA512", entry.sha512.as_str()),
                };
                result = Some((label, self.copy_text(value)));
            }
            if let Some((label, ok)) = result {
                if ok {
                    self.set_status(format!("已复制 {}", label), C_SUCCESS);
                } else {
                    self.set_status("剪贴板写入失败，请手动复制", C_WARN);
                }
                self.invalidate();
            }
        }
    }

    fn on_lbutton_up(&mut self, x: i32, y: i32) {
        if self.sb_drag_offset.take().is_some() {
            unsafe {
                ReleaseCapture();
            }
            self.invalidate();
            return;
        }
        if let Some(pressed) = self.pressed_btn.take() {
            unsafe {
                ReleaseCapture();
            }
            if self.hit_button(x, y) == Some(pressed) {
                self.on_button(pressed);
            }
            self.invalidate();
        }
    }

    fn on_button(&mut self, id: u8) {
        match id {
            BTN_SELECT => {
                unsafe {
                    PostMessageW(self.hwnd, WM_APP_OPEN_DIALOG, 0, 0);
                }
            }
            BTN_CLOSE => {
                self.close();
            }
            BTN_COPY => {
                let (total, ok_count, text) = self.batch_copy_info();
                if ok_count == 0 {
                    return;
                }
                if self.copy_text(&text) {
                    if total > 1 {
                        self.set_status(
                            format!(
                                "已把 {} 个 SHA256 复制到剪贴板（每行：哈希  文件名）",
                                ok_count
                            ),
                            C_SUCCESS,
                        );
                    } else {
                        self.set_status("SHA256 已复制到剪贴板，可直接粘贴使用", C_SUCCESS);
                    }
                } else {
                    self.set_status("剪贴板写入失败，请手动选中复制", C_WARN);
                }
                self.invalidate();
            }
            _ => {}
        }
    }

    fn on_wheel(&mut self, delta: i32) {
        if self.max_scroll() <= 0 {
            return;
        }
        let steps = delta as f64 / 120.0;
        let step = self.s(84);
        let target = self.scroll_y - (steps * step as f64).round() as i32;
        self.set_scroll(target);
    }

    fn on_key(&mut self, vk: i32) {
        let page = (self.view_height() * 3 / 4).max(self.s(40));
        match vk {
            v if v == VK_ESCAPE as i32 => {
                self.close();
            }
            v if v == VK_PRIOR as i32 => self.set_scroll(self.scroll_y - page),
            v if v == VK_NEXT as i32 => self.set_scroll(self.scroll_y + page),
            v if v == VK_HOME as i32 => self.set_scroll(0),
            v if v == VK_END as i32 => self.set_scroll(self.max_scroll()),
            v if v == VK_C as i32 => {
                let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
                if ctrl {
                    self.on_button(BTN_COPY);
                }
            }
            _ => {}
        }
    }

    fn on_dropfiles(&mut self, hdrop: HDROP) {
        unsafe {
            let count = DragQueryFileW(hdrop, u32::MAX, null_mut(), 0) as usize;
            let mut paths = Vec::with_capacity(count);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i as u32, null_mut(), 0) as usize;
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; len + 1];
                let copied =
                    DragQueryFileW(hdrop, i as u32, buf.as_mut_ptr(), (len + 1) as u32) as usize;
                if copied == 0 {
                    continue;
                }
                buf.truncate(copied);
                paths.push(PathBuf::from(OsString::from_wide(&buf)));
            }
            DragFinish(hdrop);
            self.enqueue_paths(paths);
        }
    }

    fn close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.shared.cancel();
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }

    fn on_size(&mut self, w: i32, h: i32) {
        self.client_w = w.max(1);
        self.client_h = h.max(1);
        self.recompute_layout();
        self.invalidate();
    }

    // -----------------------------------------------------------------------
    // 绘制
    // -----------------------------------------------------------------------

    fn pick_mono_font(&self, dc: HDC, text: &str, available: i32) -> HFONT {
        for font in [self.fonts.mono, self.fonts.mono_sm, self.fonts.mono_xs] {
            if text_width(dc, text, font) <= available {
                return font;
            }
        }
        self.fonts.mono_xs
    }

    fn paint_all(&self, dc: HDC) {
        let w = self.client_w;
        let h = self.client_h;
        // 纯色背景
        fill_solid(dc, Rect::new(0, 0, w, h), C_BG);

        // 顶部标题区
        let title_rect = Rect::new(self.s(20), self.s(10), w - self.s(20), self.s(40));
        draw_text(
            dc,
            "文件哈希计算",
            title_rect.to_win(),
            self.fonts.title,
            C_TEXT,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        let sub_rect = Rect::new(self.s(21), self.s(39), w - self.s(220), self.s(59));
        draw_text(
            dc,
            "MD5 / SHA1 / SHA256 / SHA512  ·  拖放文件到程序图标或窗口即可计算",
            sub_rect.to_win(),
            self.fonts.subtitle,
            C_SUBTEXT,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        if w >= self.s(760) {
            let hint_rect = Rect::new(w - self.s(260), self.s(39), w - self.s(20), self.s(59));
            draw_text(
                dc,
                "点击任意哈希行可单独复制",
                hint_rect.to_win(),
                self.fonts.subtitle,
                C_MUTED,
                DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
            );
        }
        fill_solid(dc, Rect::new(0, self.header_h - 1, w, self.header_h), C_BORDER);

        // 滚动内容区
        let content_top = self.header_h;
        let content_bottom = h - self.footer_h;
        unsafe {
            IntersectClipRect(dc, 0, content_top, w, content_bottom);
        }
        if self.cards.is_empty() {
            self.paint_drop_zone(dc);
        } else {
            let total = self.displayed_total().max(1);
            for card in &self.cards {
                let view = card.rect.offset(0, self.header_h - self.scroll_y);
                if view.b < content_top || view.t > content_bottom {
                    continue;
                }
                self.paint_card(dc, card, total);
            }
        }
        // 自定义滚动条
        if let Some((track, thumb)) = self.scrollbar_geometry() {
            let _ = track;
            let color = if self.hover_scrollbar || self.sb_drag_offset.is_some() {
                C_THUMB_HOVER
            } else {
                C_THUMB
            };
            let r = self.s(4);
            round_rect(dc, thumb, r, Some(color), None);
        }
        unsafe {
            SelectClipRgn(dc, null_mut());
        }

        // 底部状态栏与按钮
        let footer_top = h - self.footer_h;
        fill_solid(dc, Rect::new(0, footer_top, w, h), C_BG);
        fill_solid(dc, Rect::new(0, footer_top, w, footer_top + 1), C_BORDER);

        let first_btn_left = self
            .buttons
            .iter()
            .map(|b| b.rect.l)
            .min()
            .unwrap_or(w - self.s(16));
        let status_rect = Rect::new(
            self.s(20),
            footer_top + 1,
            (first_btn_left - self.s(12)).max(self.s(60)),
            h,
        );
        draw_text(
            dc,
            &self.status,
            status_rect.to_win(),
            self.fonts.body,
            self.status_color,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );

        for button in &self.buttons {
            let hovered = self.hover_btn == Some(button.id);
            let pressed = self.pressed_btn == Some(button.id);
            let radius = self.s(6);
            let (bg, border, text_color) = if button.primary {
                if !button.enabled {
                    (C_BTN_DISABLED_BG, None, C_BTN_DISABLED_TEXT)
                } else if pressed {
                    (C_ACCENT_PRESSED, None, rgb(255, 255, 255))
                } else if hovered {
                    (C_ACCENT_HOVER, None, rgb(255, 255, 255))
                } else {
                    (C_ACCENT, None, rgb(255, 255, 255))
                }
            } else if pressed {
                (C_PRESSED, Some((C_BORDER_DARK, 1)), C_TEXT)
            } else if hovered {
                (C_HOVER, Some((C_BTN_BORDER_COLOR, 1)), C_TEXT)
            } else {
                (C_CARD, Some((C_BORDER_DARK, 1)), C_TEXT)
            };
            round_rect(dc, button.rect, radius, Some(bg), border);
            let label = match button.id {
                BTN_SELECT => "选择文件…",
                BTN_CLOSE => "关闭",
                BTN_COPY => "复制 SHA256",
                _ => "",
            };
            let font = self.fonts.body_bold;
            draw_text(
                dc,
                label,
                button.rect.to_win(),
                font,
                text_color,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
        }
    }

    fn paint_drop_zone(&self, dc: HDC) {
        let view_top = self.header_h;
        let view_bottom = self.client_h - self.footer_h;
        let margin_x = self.s(16);
        let margin_y = self.s(14);
        let area = Rect::new(
            margin_x,
            view_top + margin_y,
            self.client_w - margin_x,
            view_bottom - margin_y,
        );
        let radius = self.s(14);
        unsafe {
            let brush = CreateSolidBrush(C_DROP_BG);
            let pen = CreatePen(PS_DASH, 1, C_BORDER_DARK);
            let old_b = SelectObject(dc, brush as HGDIOBJ);
            let old_p = SelectObject(dc, pen as HGDIOBJ);
            RoundRect(dc, area.l, area.t, area.r, area.b, radius * 2, radius * 2);
            SelectObject(dc, old_b);
            SelectObject(dc, old_p);
            DeleteObject(brush as HGDIOBJ);
            DeleteObject(pen as HGDIOBJ);
        }
        let cy = (view_top + view_bottom) / 2;
        let full = |y0: i32, hh: i32| -> RECT {
            Rect::new(self.s(40), y0, self.client_w - self.s(40), y0 + hh).to_win()
        };
        let text1 = "把文件拖到这里";
        let text2 = "也可以直接把文件拖到桌面图标上，或点击下方“选择文件…”";
        let text3 = "支持一次拖入多个文件 · 自动复制 SHA256 · 点击任意哈希行可单独复制";
        let mut r1 = full(cy - self.s(46), self.s(34));
        let mut r2 = full(cy - self.s(4), self.s(24));
        let mut r3 = full(cy + self.s(24), self.s(22));
        draw_text_raw(
            dc,
            text1,
            &mut r1,
            self.fonts.hero,
            C_TEXT,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
        draw_text_raw(
            dc,
            text2,
            &mut r2,
            self.fonts.body,
            C_SUBTEXT,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        draw_text_raw(
            dc,
            text3,
            &mut r3,
            self.fonts.subtitle,
            C_MUTED,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
    }

    fn paint_card(&self, dc: HDC, card: &CardLayout, total: usize) {
        let view = card.rect.offset(0, self.header_h - self.scroll_y);
        let radius = self.s(10);
        round_rect(dc, view, radius, Some(C_CARD), Some((C_BORDER, 1)));

        let Some(idx) = card.entry_index else {
            self.paint_current(dc, card, total);
            return;
        };
        let Some(entry) = self.results.get(idx) else {
            return;
        };

        match entry.kind {
            EntryKind::Folder => {
                let text = format!("[{}] 跳过（这是文件夹）: {}", idx + 1, entry.full_path);
                draw_text(
                    dc,
                    &text,
                    card.title.offset(0, self.header_h - self.scroll_y).to_win(),
                    self.fonts.card_title_sm,
                    C_WARN,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS,
                );
            }
            EntryKind::NotFound => {
                let text = format!("[{}] 找不到文件: {}", idx + 1, entry.full_path);
                draw_text(
                    dc,
                    &text,
                    card.title.offset(0, self.header_h - self.scroll_y).to_win(),
                    self.fonts.card_title_sm,
                    C_ERROR,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS,
                );
            }
            EntryKind::Failed => {
                self.paint_entry_title(dc, idx, total, &entry.name, C_ACCENT, &card.title);
                let path_text = format!("路径: {}", entry.full_path);
                draw_text(
                    dc,
                    &path_text,
                    card.path.offset(0, self.header_h - self.scroll_y).to_win(),
                    self.fonts.body,
                    C_SUBTEXT,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                );
                let info_text = format!(
                    "大小: {} ({} 字节)      修改: {}",
                    format_size(entry.size),
                    group_u64(entry.size),
                    entry
                        .modified
                        .map(format_local_time)
                        .unwrap_or_else(|| "-".to_string())
                );
                draw_text(
                    dc,
                    &info_text,
                    card.info.offset(0, self.header_h - self.scroll_y).to_win(),
                    self.fonts.body,
                    C_SUBTEXT,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                );
                let err_text = format!("计算失败: {}", entry.error);
                draw_text(
                    dc,
                    &err_text,
                    card.footer.offset(0, self.header_h - self.scroll_y).to_win(),
                    self.fonts.body,
                    C_ERROR,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                );
            }
            EntryKind::Ok => {
                self.paint_entry_title(dc, idx, total, &entry.name, C_ACCENT, &card.title);
                let path_text = format!("路径: {}", entry.full_path);
                draw_text(
                    dc,
                    &path_text,
                    card.path.offset(0, self.header_h - self.scroll_y).to_win(),
                    self.fonts.body,
                    C_SUBTEXT,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                );
                let info_text = format!(
                    "大小: {} ({} 字节)      修改: {}",
                    format_size(entry.size),
                    group_u64(entry.size),
                    entry
                        .modified
                        .map(format_local_time)
                        .unwrap_or_else(|| "-".to_string())
                );
                draw_text(
                    dc,
                    &info_text,
                    card.info.offset(0, self.header_h - self.scroll_y).to_win(),
                    self.fonts.body,
                    C_SUBTEXT,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                );
                let divider = card.divider.offset(0, self.header_h - self.scroll_y);
                fill_solid(dc, divider, C_DIVIDER);

                let labels = ["MD5", "SHA1", "SHA256", "SHA512"];
                let values = [
                    entry.md5.as_str(),
                    entry.sha1.as_str(),
                    entry.sha256.as_str(),
                    entry.sha512.as_str(),
                ];
                let row_hover = self.hover_hash;
                let label_w = self.s(72);
                for k in 0..4 {
                    let row = card.rows[k].offset(0, self.header_h - self.scroll_y);
                    let hovered = row_hover == Some((idx, k));
                    if hovered {
                        round_rect(dc, row, self.s(6), Some(C_HOVER), None);
                    }
                    let text_x = row.l + self.s(6);
                    let label_rect =
                        Rect::new(text_x, row.t, text_x + label_w, row.b);
                    let label_color = if k == 2 { C_ACCENT } else { C_SUBTEXT };
                    draw_text(
                        dc,
                        labels[k],
                        label_rect.to_win(),
                        self.fonts.mono_bold,
                        label_color,
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    );
                    let value_x = text_x + label_w;
                    let avail = (row.r - self.s(10) - value_x).max(10);
                    let font = self.pick_mono_font(dc, values[k], avail);
                    let value_rect = Rect::new(value_x, row.t, row.r - self.s(10), row.b);
                    draw_text(
                        dc,
                        values[k],
                        value_rect.to_win(),
                        font,
                        C_TEXT,
                        DT_LEFT | DT_SINGLELINE | DT_VCENTER,
                    );
                }
                let footer_text = entry.format_duration_text();
                draw_text(
                    dc,
                    &footer_text,
                    card.footer.offset(0, self.header_h - self.scroll_y).to_win(),
                    self.fonts.body,
                    C_SUBTEXT,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
                );
            }
        }
    }

    fn paint_entry_title(
        &self,
        dc: HDC,
        idx: usize,
        total: usize,
        name: &str,
        badge_color: Color,
        title_rect: &Rect,
    ) {
        let view = title_rect.offset(0, self.header_h - self.scroll_y);
        let badge = format!("[{}/{}]", idx + 1, total);
        let font = self.fonts.card_title;
        let badge_w = text_width(dc, &badge, font);
        let badge_rect = Rect::new(view.l, view.t, view.l + badge_w, view.b);
        draw_text(
            dc,
            &badge,
            badge_rect.to_win(),
            font,
            badge_color,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        let name_rect = Rect::new(view.l + badge_w + self.s(8), view.t, view.r, view.b);
        draw_text(
            dc,
            name,
            name_rect.to_win(),
            font,
            C_TEXT,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
    }

    fn paint_current(&self, dc: HDC, card: &CardLayout, total: usize) {
        let Some(entry) = &self.current else {
            return;
        };
        let idx = self.results.len();
        self.paint_entry_title(dc, idx, total, &entry.name, C_ACCENT, &card.title);
        let path_text = format!("路径: {}", entry.full_path);
        draw_text(
            dc,
            &path_text,
            card.path.offset(0, self.header_h - self.scroll_y).to_win(),
            self.fonts.body,
            C_SUBTEXT,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        let info_text = format!(
            "大小: {} ({} 字节)      修改: {}",
            format_size(entry.size),
            group_u64(entry.size),
            entry
                .modified
                .map(format_local_time)
                .unwrap_or_else(|| "-".to_string())
        );
        draw_text(
            dc,
            &info_text,
            card.info.offset(0, self.header_h - self.scroll_y).to_win(),
            self.fonts.body,
            C_SUBTEXT,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        let pct = self.progress_pct.clamp(0, 100);
        let footer_view = card.footer.offset(0, self.header_h - self.scroll_y);
        let progress_text = format!("正在读取并计算 … {}%", pct);
        draw_text(
            dc,
            &progress_text,
            footer_view.to_win(),
            self.fonts.body,
            C_SUBTEXT,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
        if self.progress_mbps >= 0.5 {
            let speed_text = format!("{} MB/s", group_decimal(self.progress_mbps, 0));
            draw_text(
                dc,
                &speed_text,
                footer_view.to_win(),
                self.fonts.body,
                C_SUBTEXT,
                DT_RIGHT | DT_SINGLELINE | DT_VCENTER,
            );
        }
        let bar = card.bar.offset(0, self.header_h - self.scroll_y);
        let bar_radius = self.s(4);
        round_rect(dc, bar, bar_radius, Some(C_TRACK), None);
        let fill_w = (bar.w() as i64 * pct as i64 / 100) as i32;
        if fill_w > 0 {
            if fill_w >= bar_radius * 2 {
                let fill_rect = Rect::new(bar.l, bar.t, bar.l + fill_w, bar.b);
                round_rect(dc, fill_rect, bar_radius, Some(C_ACCENT), None);
            } else {
                let fill_rect = Rect::new(bar.l, bar.t, bar.l + fill_w.max(2), bar.b);
                fill_solid(dc, fill_rect, C_ACCENT);
            }
        }
    }
}

const C_BTN_BORDER_COLOR: Color = rgb(203, 213, 225);

// ---------------------------------------------------------------------------
// GDI 辅助函数
// ---------------------------------------------------------------------------

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn fill_solid(dc: HDC, r: Rect, color: Color) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let wr = r.to_win();
        FillRect(dc, &wr, brush);
        DeleteObject(brush as HGDIOBJ);
    }
}

fn round_rect(
    dc: HDC,
    r: Rect,
    radius: i32,
    fill: Option<Color>,
    border: Option<(Color, i32)>,
) {
    unsafe {
        let brush = match fill {
            Some(c) => CreateSolidBrush(c) as HBRUSH,
            None => GetStockObject(NULL_BRUSH) as HBRUSH,
        };
        let pen = match border {
            Some((c, w)) => CreatePen(PS_SOLID, w, c) as HPEN,
            None => GetStockObject(NULL_PEN) as HPEN,
        };
        let old_b = SelectObject(dc, brush as HGDIOBJ);
        let old_p = SelectObject(dc, pen as HGDIOBJ);
        RoundRect(dc, r.l, r.t, r.r, r.b, radius * 2, radius * 2);
        SelectObject(dc, old_b);
        SelectObject(dc, old_p);
        if fill.is_some() {
            DeleteObject(brush as HGDIOBJ);
        }
        if border.is_some() {
            DeleteObject(pen as HGDIOBJ);
        }
    }
}

fn draw_text_raw(
    dc: HDC,
    text: &str,
    rect: &mut RECT,
    font: HFONT,
    color: Color,
    flags: u32,
) {
    if text.is_empty() {
        return;
    }
    unsafe {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let old = SelectObject(dc, font as HGDIOBJ);
        SetTextColor(dc, color);
        SetBkMode(dc, 1);
        DrawTextW(
            dc,
            wide.as_ptr(),
            wide.len() as i32,
            rect,
            flags | DT_NOPREFIX,
        );
        SelectObject(dc, old);
    }
}

fn draw_text(
    dc: HDC,
    text: &str,
    mut rect: RECT,
    font: HFONT,
    color: Color,
    flags: u32,
) {
    draw_text_raw(dc, text, &mut rect, font, color, flags);
}

fn text_width(dc: HDC, text: &str, font: HFONT) -> i32 {
    unsafe {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let old = SelectObject(dc, font as HGDIOBJ);
        let mut size = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(dc, wide.as_ptr(), wide.len() as i32, &mut size);
        SelectObject(dc, old);
        size.cx
    }
}

unsafe fn make_font(face: &str, pt: f32, dpi: i32, weight: i32) -> HFONT {
    let height = -mul_div((pt * 10.0) as i32, dpi, 720);
    let face_w = to_wide(face);
    CreateFontW(
        height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        (DEFAULT_PITCH | FF_DONTCARE) as u32,
        face_w.as_ptr(),
    )
}

fn create_fonts(dpi: i32) -> Fonts {
    unsafe {
        Fonts {
            title: make_font("Microsoft YaHei UI", 15.0, dpi, FW_BOLD as i32),
            subtitle: make_font("Microsoft YaHei UI", 9.0, dpi, FW_NORMAL as i32),
            card_title: make_font("Microsoft YaHei UI", 11.0, dpi, FW_BOLD as i32),
            card_title_sm: make_font("Microsoft YaHei UI", 10.0, dpi, FW_BOLD as i32),
            body: make_font("Microsoft YaHei UI", 9.0, dpi, FW_NORMAL as i32),
            body_bold: make_font("Microsoft YaHei UI", 9.0, dpi, FW_BOLD as i32),
            mono: make_font("Consolas", 9.0, dpi, FW_NORMAL as i32),
            mono_bold: make_font("Consolas", 9.0, dpi, FW_BOLD as i32),
            mono_sm: make_font("Consolas", 8.0, dpi, FW_NORMAL as i32),
            mono_xs: make_font("Consolas", 7.0, dpi, FW_NORMAL as i32),
            hero: make_font("Microsoft YaHei UI", 14.0, dpi, FW_BOLD as i32),
        }
    }
}

unsafe fn select_files_dialog(owner: HWND) -> Vec<PathBuf> {
    let mut buf: Vec<u16> = vec![0u16; 65536];
    let filter: Vec<u16> = "所有文件 (*.*)\0*.*\0\0".encode_utf16().collect();
    let title: Vec<u16> = "选择要计算哈希的文件（可多选）\0".encode_utf16().collect();
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_EXPLORER
        | OFN_ALLOWMULTISELECT
        | OFN_FILEMUSTEXIST
        | OFN_PATHMUSTEXIST
        | OFN_HIDEREADONLY
        | OFN_NOCHANGEDIR;
    if GetOpenFileNameW(&mut ofn) == 0 {
        return Vec::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < buf.len() {
        if buf[i] == 0 {
            if i == start {
                break;
            }
            parts.push(String::from_utf16_lossy(&buf[start..i]));
            start = i + 1;
            if parts.len() == 1 && buf.get(start).copied().unwrap_or(0) == 0 {
                break;
            }
        }
        i += 1;
    }
    if parts.is_empty() {
        return Vec::new();
    }
    if parts.len() == 1 {
        return vec![PathBuf::from(&parts[0])];
    }
    let dir = PathBuf::from(&parts[0]);
    parts[1..].iter().map(|name| dir.join(name)).collect()
}

// ---------------------------------------------------------------------------
// 窗口过程与入口
// ---------------------------------------------------------------------------

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return 0;
    }
    if msg == WM_NCDESTROY {
        return 0;
    }
    if msg == WM_APP_OPEN_DIALOG {
        OPEN_DIALOG_REQUESTED.store(true, Ordering::SeqCst);
        return 0;
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let app = &mut *ptr;
    let handled: Option<LRESULT> = match msg {
        WM_ERASEBKGND => Some(1),
        WM_SIZE => {
            let w = (lparam & 0xFFFF) as u16 as i32;
            let h = ((lparam >> 16) & 0xFFFF) as u16 as i32;
            app.on_size(w, h);
            Some(0)
        }
        WM_PAINT => {
            app.on_paint();
            Some(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            app.on_mouse_move(x, y);
            Some(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            app.on_lbutton_down(x, y);
            Some(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            app.on_lbutton_up(x, y);
            Some(0)
        }
        WM_MOUSELEAVE => {
            app.on_mouse_leave();
            Some(0)
        }
        WM_SETCURSOR => {
            if (lparam as u32 & 0xFFFF) == HTCLIENT {
                app.apply_cursor();
                Some(1)
            } else {
                None
            }
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16 as i32;
            app.on_wheel(delta);
            Some(0)
        }
        WM_KEYDOWN => {
            app.on_key(wparam as i32);
            Some(0)
        }
        WM_DROPFILES => {
            app.on_dropfiles(wparam as HDROP);
            Some(0)
        }
        WM_GETMINMAXINFO => {
            let info = &mut *(lparam as *mut MINMAXINFO);
            info.ptMinTrackSize.x = app.s(640);
            info.ptMinTrackSize.y = app.s(420);
            Some(0)
        }
        m if m == WM_APP_STARTED => {
            let entry = *Box::from_raw(lparam as *mut Entry);
            app.on_started(entry);
            Some(0)
        }
        m if m == WM_APP_PROGRESS => {
            let progress = *Box::from_raw(lparam as *mut MsgProgress);
            app.on_progress(progress);
            Some(0)
        }
        m if m == WM_APP_ENTRY => {
            let entry = *Box::from_raw(lparam as *mut Entry);
            app.on_entry(entry);
            Some(0)
        }
        m if m == WM_APP_IDLE => {
            app.on_idle();
            Some(0)
        }
        WM_CLOSE => {
            app.close();
            Some(0)
        }
        _ => None,
    };
    match handled {
        Some(v) => v,
        None => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

impl App {
    unsafe fn on_paint(&self) {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(self.hwnd, &mut ps);
        let w = self.client_w.max(1);
        let h = self.client_h.max(1);
        let mem = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old = SelectObject(mem, bmp);
        self.paint_all(mem);
        BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(self.hwnd, &ps);
    }
}

fn initial_files_from_args() -> Vec<PathBuf> {
    let mut files: Vec<String> = Vec::new();
    for arg in std::env::args_os().skip(1) {
        let text = arg.to_string_lossy();
        let trimmed = text.trim().trim_matches('"').trim();
        if !trimmed.is_empty() {
            files.push(trimmed.to_string());
        }
    }
    if files.len() > 1 {
        let joined = files.join(" ");
        if std::path::Path::new(&joined).exists() {
            files = vec![joined];
        }
    }
    files.into_iter().map(PathBuf::from).collect()
}

fn main() {
    unsafe {
        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name = to_wide("HashToolWindowClass");
        let icon = {
            let res = LoadIconW(hinstance, 1usize as *const u16);
            if res.is_null() {
                LoadIconW(null_mut(), IDI_APPLICATION)
            } else {
                res
            }
        };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon,
        };
        RegisterClassExW(&wc);

        let screen_dc = GetDC(null_mut());
        let dpi = GetDeviceCaps(screen_dc, LOGPIXELSX as i32);
        ReleaseDC(null_mut(), screen_dc);
        let scale = |v: i32| -> i32 { mul_div(v, dpi, 96) };

        let style = WS_OVERLAPPEDWINDOW;
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: scale(1000),
            bottom: scale(452),
        };
        AdjustWindowRectEx(&mut rc, style, 0, 0);
        let full_w = rc.right - rc.left;
        let full_h = rc.bottom - rc.top;
        let mut cursor_pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut cursor_pt);
        let monitor = MonitorFromPoint(cursor_pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(monitor, &mut mi);
        let x = mi.rcWork.left + (mi.rcWork.right - mi.rcWork.left - full_w) / 2;
        let y = mi.rcWork.top + (mi.rcWork.bottom - mi.rcWork.top - full_h) / 2;

        let fonts = create_fonts(dpi);
        let shared = Shared::new(null_mut());
        let header_h = scale(66);
        let footer_h = scale(60);
        let app = Box::new(App {
            hwnd: null_mut(),
            dpi,
            fonts,
            client_w: scale(1000),
            client_h: scale(452),
            header_h,
            footer_h,
            results: Vec::new(),
            current: None,
            progress_pct: 0,
            progress_mbps: 0.0,
            scroll_y: 0,
            content_h: 0,
            cards: Vec::new(),
            buttons: Vec::new(),
            hover_btn: None,
            pressed_btn: None,
            hover_hash: None,
            hover_scrollbar: false,
            sb_drag_offset: None,
            tracking_mouse: false,
            sb_visible: false,
            status: "拖入文件即可开始计算，结果会自动复制 SHA256".to_string(),
            status_color: C_SUBTEXT,
            batch_start: 0,
            pending_count: 0,
            shared,
            worker: None,
            worker_running: false,
            closing: false,
        });
        let app_ptr = Box::into_raw(app);
        let title = to_wide("文件哈希计算  v2.0");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            full_w,
            full_h,
            null_mut(),
            null_mut(),
            hinstance,
            app_ptr as *const core::ffi::c_void,
        );
        if hwnd.is_null() {
            drop(Box::from_raw(app_ptr));
            return;
        }
        {
            let app = &mut *app_ptr;
            app.hwnd = hwnd;
            app.shared.set_hwnd(hwnd);
            let mut client = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            GetClientRect(hwnd, &mut client);
            app.client_w = (client.right - client.left).max(1);
            app.client_h = (client.bottom - client.top).max(1);
            app.recompute_layout();
        }
        DragAcceptFiles(hwnd, 1);
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_DROPFILES, MSGFLT_ALLOW, null_mut());
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, null_mut());
        let _ = ChangeWindowMessageFilterEx(hwnd, 0x0049, MSGFLT_ALLOW, null_mut());

        ShowWindow(hwnd, SW_SHOWNORMAL);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);

        // 只有通过“拖文件到图标上”启动时才带参数并直接开始计算；
        // 双击打开时只显示窗口和拖放提示，由用户自己拖入文件或点击「选择文件…」。
        let files = initial_files_from_args();
        if !files.is_empty() {
            let app = &mut *app_ptr;
            app.enqueue_paths(files);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if OPEN_DIALOG_REQUESTED.swap(false, Ordering::SeqCst) {
                let picked = select_files_dialog(hwnd);
                if !picked.is_empty() {
                    let app = &mut *app_ptr;
                    app.enqueue_paths(picked);
                }
            }
        }

        {
            let app = &mut *app_ptr;
            app.shared.cancel();
            if let Some(handle) = app.worker.take() {
                let _ = handle.join();
            }
        }
        drop(Box::from_raw(app_ptr));
    }
}
