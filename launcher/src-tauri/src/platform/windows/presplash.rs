//! Native pre-splash: the intro painted with plain Win32/GDI before the
//! webview exists.
//!
//! WebView2 initialization is the single largest startup cost (hundreds of
//! milliseconds); without this window the player stares at a dark rectangle
//! until the webview first paints. The pre-splash shows the same branded
//! intro (emblem, wordmark, progress bar) in well under 200 ms, and hands
//! over seamlessly: once the webview has painted its own static splash, the
//! frontend invokes `splash_takeover` and this window is destroyed. A 10 s
//! in-window watchdog keeps the window from ever outliving a dead webview.
//!
//! Every Win32 call is checked and failure-tolerant: if anything goes wrong
//! the pre-splash silently does nothing and the launcher starts exactly as
//! before — it must never turn a working launch into a broken one.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicIsize, Ordering},
};

use windows::core::{PCWSTR, w};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateFontW, CreatePen, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    DEFAULT_CHARSET, DEFAULT_QUALITY, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    FONT_WEIGHT, FW_BOLD, FW_NORMAL, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    PS_SOLID, Polygon, Rectangle, RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetClientRect,
    GetSystemMetrics, IDC_ARROW, KillTimer, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, SM_CYSCREEN, SM_CXSCREEN, SW_SHOWNORMAL, SetTimer, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DESTROY, WM_PAINT, WM_TIMER,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

/// Brand palette (COLORREF is 0x00BBGGRR).
const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
}

const BG: COLORREF = rgb(0x0a, 0x06, 0x14); // deep violet-black, matches the splash page
const EMBLEM: COLORREF = rgb(0x7c, 0x3a, 0xed); // violet emblem body
const EMBLEM_LIGHT: COLORREF = rgb(0xa8, 0x55, 0xf7); // purple highlight
const EMBLEM_DARK: COLORREF = rgb(0x12, 0x08, 0x26); // the "V" cut-out
const WORDMARK_COLOR: COLORREF = rgb(0xe9, 0xd5, 0xff); // pale lavender
const SUBTITLE_COLOR: COLORREF = rgb(0xb9, 0xa8, 0xdd);
const BAR_TRACK: COLORREF = rgb(0x1a, 0x0f, 0x2e);
const BAR_FILL: COLORREF = rgb(0xd8, 0xb4, 0xfe);

const CLASS_NAME: PCWSTR = w!("VICECRY-PreSplash");
const WORDMARK_TEXT: PCWSTR = w!("VICECRY");
const SUBTITLE_TEXT: PCWSTR = w!("by VortexAI");
/// Hard self-destruct deadline so the window can never outlive the app.
const WATCHDOG_MS: u32 = 10_000;

struct Inner {
    hwnd: AtomicIsize,
    closing: AtomicBool,
}

/// Owned marker for the active pre-splash. `close` posts `WM_CLOSE` and never
/// blocks: the message loop lives on its own thread.
struct Presplash {
    inner: Arc<Inner>,
}

impl Presplash {
    fn spawn() -> Self {
        let inner = Arc::new(Inner {
            hwnd: AtomicIsize::new(0),
            closing: AtomicBool::new(false),
        });
        let thread_inner = inner.clone();
        let _ = std::thread::Builder::new()
            .name("vicecry-presplash".into())
            .spawn(move || unsafe { run_presplash(&thread_inner) });
        Self { inner }
    }

    /// Retire the pre-splash now (the webview splash has painted).
    fn close(&self) {
        self.inner.closing.store(true, Ordering::Release);
        let hwnd = self.inner.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl Drop for Presplash {
    fn drop(&mut self) {
        self.close();
    }
}

static ACTIVE: Mutex<Option<Presplash>> = Mutex::new(None);

/// Show the pre-splash unless a quick-play start keeps the launcher hidden.
pub(crate) fn show_presplash(play: bool) {
    if play {
        return;
    }
    let mut active = ACTIVE.lock().unwrap();
    if active.is_none() {
        *active = Some(Presplash::spawn());
    }
}

/// The webview splash painted; retire the native copy.
pub(crate) fn close_presplash() {
    if let Some(presplash) = ACTIVE.lock().unwrap().take() {
        presplash.close();
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn run_presplash(inner: &Arc<Inner>) {
    unsafe {
        // Per-monitor-v2 before any metric query, so the window is crisp on
        // high-DPI displays. Failure (already set) is harmless.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let Ok(module) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };

        let class_name = wide("VICECRY-PreSplash");
        // The class background brush stays owned by the class registration.
        let class = WNDCLASSW {
            style: Default::default(),
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance_from_module(module),
            hIcon: Default::default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: CreateSolidBrush(BG),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR::from_raw(class_name.as_ptr()),
        };
        if RegisterClassW(&class) == 0 {
            return;
        }

        // Logical 460x300 design box, scaled by the system DPI.
        let scale = (GetDpiForSystem() as f32 / 96.0).clamp(0.75, 3.0);
        let width = (460.0 * scale) as i32;
        let height = (300.0 * scale) as i32;
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let x = (screen_w - width).max(0) / 2;
        let y = ((screen_h - height).max(0) * 2 / 5).max(0);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0),
            CLASS_NAME,
            WORDMARK_TEXT,
            WINDOW_STYLE(WS_POPUP.0 | WS_VISIBLE.0),
            x,
            y,
            width,
            height,
            None,
            None,
            Some(hinstance_from_module(module)),
            None,
        ) else {
            return;
        };

        inner.hwnd.store(hwnd.0 as isize, Ordering::Release);
        if inner.closing.load(Ordering::Acquire) {
            // close() raced ahead of window creation: retire immediately.
            let _ = DestroyWindow(hwnd);
            return;
        }
        SetTimer(Some(hwnd), 1, WATCHDOG_MS, None);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = UpdateWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, Some(hwnd), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        inner.hwnd.store(0, Ordering::Release);
    }
}

fn hinstance_from_module(module: windows::Win32::Foundation::HMODULE) -> windows::Win32::Foundation::HINSTANCE {
    windows::Win32::Foundation::HINSTANCE(module.0)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                paint(hwnd);
                LRESULT(0)
            }
            WM_TIMER => {
                // Watchdog: the webview never took over (dead page, blocked load).
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(Some(hwnd), 1);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_invalid() {
            return;
        }
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err() {
            let _ = EndPaint(hwnd, &ps);
            return;
        }
        let w = client.right - client.left;
        let h = client.bottom - client.top;
        if w <= 0 || h <= 0 {
            let _ = EndPaint(hwnd, &ps);
            return;
        }

        let mem_dc = CreateCompatibleDC(Some(hdc));
        if mem_dc.is_invalid() {
            let _ = EndPaint(hwnd, &ps);
            return;
        }
        let bitmap = CreateCompatibleBitmap(hdc, w, h);
        if bitmap.is_invalid() {
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(hwnd, &ps);
            return;
        }
        let old_bitmap = SelectObject(mem_dc, HGDIOBJ(bitmap.0));

        // Background.
        let bg_brush = CreateSolidBrush(BG);
        FillRect(mem_dc, &client, bg_brush);
        let _ = DeleteObject(HGDIOBJ(bg_brush.0));

        let scale = (w as f32 / 460.0).clamp(0.5, 4.0);
        paint_emblem(mem_dc, w, scale);
        draw_centered_text(mem_dc, w, scale, 152.0, 42.0, WORDMARK_TEXT, WORDMARK_COLOR, FW_BOLD);
        draw_centered_text(mem_dc, w, scale, 208.0, 15.0, SUBTITLE_TEXT, SUBTITLE_COLOR, FW_NORMAL);
        paint_bar(mem_dc, w, scale);

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Rounded emblem with the dark "V" mark, centered horizontally.
unsafe fn paint_emblem(hdc: HDC, w: i32, scale: f32) {
    unsafe {
        let size = (72.0 * scale) as i32;
        let x = (w - size) / 2;
        let y = (44.0 * scale) as i32;
        let radius = (16.0 * scale) as i32;

        let body = CreateSolidBrush(EMBLEM);
        let light_pen = CreatePen(PS_SOLID, (2.0 * scale).max(1.0) as i32, EMBLEM_LIGHT);
        let old_brush = SelectObject(hdc, HGDIOBJ(body.0));
        let old_pen = SelectObject(hdc, HGDIOBJ(light_pen.0));
        let _ = RoundRect(hdc, x, y, x + size, y + size, radius, radius);

        // The "V" polygon, scaled from the 96-unit splash viewBox.
        let s = size as f32 / 96.0;
        let ox = x as f32;
        let oy = y as f32;
        let v: [(f32, f32); 7] = [
            (28.0, 30.0),
            (39.5, 30.0),
            (48.0, 55.0),
            (56.5, 30.0),
            (68.0, 30.0),
            (52.6, 68.0),
            (43.4, 68.0),
        ];
        let points: Vec<POINT> = v
            .iter()
            .map(|(px, py)| POINT {
                x: (ox + px * s) as i32,
                y: (oy + py * s) as i32,
            })
            .collect();
        let dark = CreateSolidBrush(EMBLEM_DARK);
        let no_pen = CreatePen(PS_SOLID, 1, EMBLEM_DARK);
        let old_v_brush = SelectObject(hdc, HGDIOBJ(dark.0));
        let old_v_pen = SelectObject(hdc, HGDIOBJ(no_pen.0));
        let _ = Polygon(hdc, &points);
        SelectObject(hdc, old_v_pen);
        SelectObject(hdc, old_v_brush);
        let _ = DeleteObject(HGDIOBJ(no_pen.0));
        let _ = DeleteObject(HGDIOBJ(dark.0));

        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        let _ = DeleteObject(HGDIOBJ(light_pen.0));
        let _ = DeleteObject(HGDIOBJ(body.0));
    }
}

/// One centered text line at `y` (logical units) with `font_px` height.
unsafe fn draw_centered_text(
    hdc: HDC,
    w: i32,
    scale: f32,
    y: f32,
    font_px: f32,
    text: PCWSTR,
    color: COLORREF,
    weight: FONT_WEIGHT,
) {
    unsafe {
        let font = font_handle((font_px * scale) as i32, weight);
        if font.0.is_null() {
            return;
        }
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let _ = SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, color);
        let mut rect = RECT {
            left: 0,
            right: w,
            top: (y * scale) as i32,
            bottom: ((y + font_px * 1.6) * scale) as i32,
        };
        // DrawTextW writes into the buffer for ellipsis handling: it lives on
        // the stack for the whole call.
        let mut encoded = wide_from_pcwstr(text);
        DrawTextW(hdc, &mut encoded, &mut rect, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
        SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
}

unsafe fn paint_bar(hdc: HDC, w: i32, scale: f32) {
    unsafe {
        let bar_w = (240.0 * scale) as i32;
        let bar_h = (6.0 * scale).max(3.0) as i32;
        let x = (w - bar_w) / 2;
        let y = (228.0 * scale) as i32;

        let track = CreateSolidBrush(BAR_TRACK);
        let old_brush = SelectObject(hdc, HGDIOBJ(track.0));
        let border = CreatePen(PS_SOLID, 1, EMBLEM_LIGHT);
        let old_pen = SelectObject(hdc, HGDIOBJ(border.0));
        let _ = Rectangle(hdc, x, y, x + bar_w, y + bar_h);
        SelectObject(hdc, old_pen);
        let _ = DeleteObject(HGDIOBJ(border.0));
        SelectObject(hdc, old_brush);
        let _ = DeleteObject(HGDIOBJ(track.0));

        // A calm static fill (40% width) — the webview splash animates from here.
        let fill_w = bar_w * 4 / 10;
        let fill = CreateSolidBrush(BAR_FILL);
        let old_fill = SelectObject(hdc, HGDIOBJ(fill.0));
        let fill_pen = CreatePen(PS_SOLID, 1, BAR_FILL);
        let old_fill_pen = SelectObject(hdc, HGDIOBJ(fill_pen.0));
        let _ = Rectangle(hdc, x + 1, y + 1, x + 1 + fill_w, y + bar_h - 1);
        SelectObject(hdc, old_fill_pen);
        let _ = DeleteObject(HGDIOBJ(fill_pen.0));
        SelectObject(hdc, old_fill);
        let _ = DeleteObject(HGDIOBJ(fill.0));
    }
}

unsafe fn font_handle(height_px: i32, weight: FONT_WEIGHT) -> HFONT {
    unsafe {
        let face = wide("Segoe UI");
        CreateFontW(
            -height_px,
            0,
            0,
            0,
            weight.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            0, // pitch and family: FF_DONTCARE
            PCWSTR::from_raw(face.as_ptr()),
        )
    }
}

/// DrawTextW needs an owned mutable buffer; copy from the PCWSTR constant.
unsafe fn wide_from_pcwstr(text: PCWSTR) -> Vec<u16> {
    unsafe {
        let mut len = 0usize;
        while *text.0.add(len) != 0 {
            len += 1;
        }
        std::slice::from_raw_parts(text.0, len).to_vec()
    }
}
