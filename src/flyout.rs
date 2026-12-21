use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Instant;

use windows::core::{w, Interface};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F,
    D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_BRUSH_PROPERTIES,
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, KillTimer, LoadCursorW, RegisterClassW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, HCURSOR,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZENS, SPI_GETWORKAREA, SWP_SHOWWINDOW,
    SW_HIDE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WHEEL_DELTA, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_SETCURSOR, WM_SIZE, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::i18n::{tr, Language};
use crate::media::AlbumArtData;
use crate::renderer::{draw_heart_vector, rgba};
use crate::soundcloud::{ScCommand, ScQueueSource, ScSnapshot, ScTrack, SoundCloudController};

pub const FLYOUT_WINDOW_CLASS: windows::core::PCWSTR = w!("SodaTray_ScFlyout_Wnd");

const TIMER_CARET_ID: usize = 101;
const TIMER_DEBOUNCE_SEARCH_ID: usize = 102;
const CF_UNICODETEXT_VAL: u32 = 13;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyoutTab {
    Discover,
    Favorites,
    Playlists,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlyoutHit {
    None,
    TabDiscover,
    TabFavorites,
    TabPlaylists,
    SearchBox,
    SearchClear,
    BtnRefreshDiscover,
    MoodChip(usize),
    // Toolbar controls on Favorites / Playlists tabs
    BtnPlayAll,
    BtnToggleShuffle,
    BtnSwitchPlaylist,
    BtnNewPlaylist,
    BtnSyncFromFavs,
    BtnResumeSuspended,
    // Row controls
    RowPlay(usize),
    RowAddPlaylist(usize),
    RowHeart(usize),
    RowMoveUp(usize),
    RowMoveDown(usize),
    RowRemovePlaylist(usize),
}

pub struct ScFlyout {
    pub hwnd: HWND,
    pub is_visible: bool,
    pub last_auto_closed: Option<Instant>,
    pub scale: f32,
    pub width: i32,
    pub height: i32,
    pub lang: Language,

    tab: FlyoutTab,
    query_input: String,
    pending_high_surrogate: Option<u16>,
    caret_visible: bool,
    scroll_y: f32,
    hovered_hit: FlyoutHit,
    pressed_hit: FlyoutHit,
    tracking_leave: bool,
    eq_phase: f32,

    // Drag-to-reorder state inside `Playlists` tab
    drag_reorder_from: Option<usize>,
    drag_reorder_press_y: f32,
    drag_reorder_active: bool,
    drag_reorder_target: usize,

    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    round_stroke: ID2D1StrokeStyle,
    rt: Option<ID2D1HwndRenderTarget>,

    fmt_scale: f32,
    header_fmt: Option<IDWriteTextFormat>,
    tab_fmt: Option<IDWriteTextFormat>,
    tool_fmt: Option<IDWriteTextFormat>,
    input_fmt: Option<IDWriteTextFormat>,
    row_title_fmt: Option<IDWriteTextFormat>,
    row_sub_fmt: Option<IDWriteTextFormat>,
    footer_fmt: Option<IDWriteTextFormat>,

    thumb_cache: HashMap<u64, (u64, ID2D1Bitmap)>,
    cursor_arrow: HCURSOR,
    cursor_hand: HCURSOR,
    cursor_ibeam: HCURSOR,
    cursor_sizens: HCURSOR,
}

impl ScFlyout {
    pub fn register_class(wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) {
        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance.into(),
                hCursor: arrow,
                lpszClassName: FLYOUT_WINDOW_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
        }
    }

    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                FLYOUT_WINDOW_CLASS,
                w!("SodaTray SoundCloud"),
                WS_POPUP,
                0,
                0,
                396,
                456,
                None,
                None,
                hinstance,
                None,
            )?;

            let dark_val: u32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_val as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let corner_pref = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_pref as *const _ as *const c_void,
                std::mem::size_of_val(&corner_pref) as u32,
            );

            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite_factory: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let round_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 2.0,
                ..Default::default()
            };
            let round_stroke = d2d_factory.CreateStrokeStyle(&round_props, None)?;

            let cursor_arrow = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let cursor_hand = LoadCursorW(None, IDC_HAND).unwrap_or_default();
            let cursor_ibeam = LoadCursorW(None, IDC_IBEAM).unwrap_or_default();
            let cursor_sizens = LoadCursorW(None, IDC_SIZENS).unwrap_or_default();

            Ok(Self {
                hwnd,
                is_visible: false,
                last_auto_closed: None,
                scale: 1.0,
                width: 396,
                height: 456,
                lang: Language::Vietnamese,
                tab: FlyoutTab::Discover,
                query_input: String::new(),
                pending_high_surrogate: None,
                caret_visible: true,
                scroll_y: 0.0,
                hovered_hit: FlyoutHit::None,
                pressed_hit: FlyoutHit::None,
                tracking_leave: false,
                eq_phase: 0.0,
                drag_reorder_from: None,
                drag_reorder_press_y: 0.0,
                drag_reorder_active: false,
                drag_reorder_target: 0,
                d2d_factory,
                dwrite_factory,
                round_stroke,
                rt: None,
                fmt_scale: 0.0,
                header_fmt: None,
                tab_fmt: None,
                tool_fmt: None,
                input_fmt: None,
                row_title_fmt: None,
                row_sub_fmt: None,
                footer_fmt: None,
                thumb_cache: HashMap::new(),
                cursor_arrow,
                cursor_hand,
                cursor_ibeam,
                cursor_sizens,
            })
        }
    }

    pub fn toggle(
        &mut self,
        bar_screen_rc: RECT,
        scale: f32,
        sc_ctl: &SoundCloudController,
        sc_snap: &ScSnapshot,
    ) {
        if self.is_visible {
            self.hide();
            return;
        }
        if let Some(t) = self.last_auto_closed {
            if t.elapsed().as_millis() < 220 {
                return;
            }
        }
        self.show(bar_screen_rc, scale, sc_ctl, sc_snap);
    }

    pub fn set_language(&mut self, lang: Language) {
        self.lang = lang;
    }

    pub fn show(
        &mut self,
        bar_screen_rc: RECT,
        scale: f32,
        sc_ctl: &SoundCloudController,
        sc_snap: &ScSnapshot,
    ) {
        self.scale = scale.clamp(1.0, 3.0);
        let w = (396.0 * self.scale).round() as i32;
        let h = (458.0 * self.scale).round() as i32;
        self.width = w;
        self.height = h;

        let mut work_rc = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        unsafe {
            // Multi-monitor aware work area: open on the exact monitor where the taskbar bar sits!
            let hmon = MonitorFromRect(&bar_screen_rc, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !hmon.is_invalid() && GetMonitorInfoW(hmon, &mut mi).as_bool() {
                work_rc = mi.rcWork;
            } else {
                let _ = SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    Some(&mut work_rc as *mut RECT as *mut c_void),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                );
            }
        }

        let bar_cx = (bar_screen_rc.left + bar_screen_rc.right) / 2;
        let margin = (10.0 * self.scale).round() as i32;
        let min_x = work_rc.left + margin;
        let max_x = (work_rc.right - w - margin).max(min_x);
        let x = (bar_cx - w / 2).clamp(min_x, max_x);

        let gap_y = (8.0 * self.scale).round() as i32;
        let y_raw = if bar_screen_rc.top - work_rc.top >= h + gap_y {
            bar_screen_rc.top - h - gap_y
        } else {
            bar_screen_rc.bottom + gap_y
        };
        let min_y = work_rc.top + margin;
        let max_y = (work_rc.bottom - h - margin).max(min_y);
        let y = y_raw.clamp(min_y, max_y);

        sc_ctl.send(ScCommand::EnsureInitialFeed);

        self.is_visible = true;
        self.caret_visible = true;

        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(self.hwnd);
            let _ = SetTimer(self.hwnd, TIMER_CARET_ID, 520, None);
        }

        self.render(sc_snap);
    }

    pub fn hide(&mut self) {
        if !self.is_visible {
            return;
        }
        self.is_visible = false;
        self.hovered_hit = FlyoutHit::None;
        self.pressed_hit = FlyoutHit::None;
        self.drag_reorder_from = None;
        self.drag_reorder_active = false;
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_CARET_ID);
            let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn ensure_rt_and_fonts(&mut self) -> bool {
        let s = self.scale;
        if (self.fmt_scale - s).abs() > 0.01 || self.header_fmt.is_none() {
            unsafe {
                let make_fmt =
                    |size: f32, weight, align, trim: bool| -> Option<IDWriteTextFormat> {
                        let f = self
                            .dwrite_factory
                            .CreateTextFormat(
                                w!("Segoe UI Variable Text"),
                                None,
                                weight,
                                DWRITE_FONT_STYLE_NORMAL,
                                DWRITE_FONT_STRETCH_NORMAL,
                                size,
                                w!("vi-VN"),
                            )
                            .or_else(|_| {
                                self.dwrite_factory.CreateTextFormat(
                                    w!("Segoe UI"),
                                    None,
                                    weight,
                                    DWRITE_FONT_STYLE_NORMAL,
                                    DWRITE_FONT_STRETCH_NORMAL,
                                    size,
                                    w!("vi-VN"),
                                )
                            })
                            .ok()?;
                        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                        let _ = f.SetTextAlignment(align);
                        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                        if trim {
                            if let Ok(ellipsis) = self.dwrite_factory.CreateEllipsisTrimmingSign(&f)
                            {
                                let trim_opts = DWRITE_TRIMMING {
                                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                                    delimiter: 0,
                                    delimiterCount: 0,
                                };
                                let _ = f.SetTrimming(&trim_opts, &ellipsis);
                            }
                        }
                        Some(f)
                    };

                self.header_fmt = make_fmt(
                    13.2 * s,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    false,
                );
                self.tab_fmt = make_fmt(
                    11.0 * s,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    false,
                );
                self.tool_fmt = make_fmt(
                    10.8 * s,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    true,
                );
                self.input_fmt = make_fmt(
                    12.3 * s,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    true,
                );
                self.row_title_fmt = make_fmt(
                    12.2 * s,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    true,
                );
                self.row_sub_fmt = make_fmt(
                    10.5 * s,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    true,
                );
                self.footer_fmt = make_fmt(
                    10.6 * s,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    true,
                );
                self.fmt_scale = s;
            }
        }

        if self.rt.is_none() {
            unsafe {
                let mut rc = RECT::default();
                let _ = GetClientRect(self.hwnd, &mut rc);
                let uw = (rc.right - rc.left).max(1) as u32;
                let uh = (rc.bottom - rc.top).max(1) as u32;

                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U {
                        width: uw,
                        height: uh,
                    },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                if let Ok(rt) = self.d2d_factory.CreateHwndRenderTarget(&props, &hwnd_props) {
                    self.thumb_cache.clear();
                    self.rt = Some(rt);
                }
            }
        }

        self.rt.is_some()
    }

    fn geometry(&self, has_suspended_banner: bool) -> FlyoutGeom {
        let s = self.scale;
        let w = self.width as f32;
        let h = self.height as f32;
        let pad = 13.0 * s;

        let tab_h = 25.0 * s;
        let tab_y0 = 11.0 * s;
        let pl_w = 98.0 * s;
        let fav_w = 80.0 * s;
        let disc_w = 72.0 * s;
        let gap = 5.0 * s;

        let tab_pl = D2D_RECT_F {
            left: w - pad - pl_w,
            top: tab_y0,
            right: w - pad,
            bottom: tab_y0 + tab_h,
        };
        let tab_fav = D2D_RECT_F {
            left: tab_pl.left - gap - fav_w,
            top: tab_y0,
            right: tab_pl.left - gap,
            bottom: tab_y0 + tab_h,
        };
        let tab_disc = D2D_RECT_F {
            left: tab_fav.left - gap - disc_w,
            top: tab_y0,
            right: tab_fav.left - gap,
            bottom: tab_y0 + tab_h,
        };

        let mut cur_y = 45.0 * s;

        // Optional suspended-tab quick-resume banner
        let resume_banner = if has_suspended_banner {
            let b = D2D_RECT_F {
                left: pad,
                top: cur_y,
                right: w - pad,
                bottom: cur_y + 28.0 * s,
            };
            cur_y = b.bottom + 7.0 * s;
            Some(b)
        } else {
            None
        };

        // Sub-header bar (`SearchBox` + `↻ Đổi` on Discover, `Toolbar` on Favorites & Playlists)
        let sub_h = 32.0 * s;
        let sub_bar = D2D_RECT_F {
            left: pad,
            top: cur_y,
            right: w - pad,
            bottom: cur_y + sub_h,
        };

        let (search_rc, refresh_rc, mood_chips) = if self.tab == FlyoutTab::Discover {
            let ref_w = 58.0 * s;
            let gap_x = 6.0 * s;
            let sr = D2D_RECT_F {
                left: sub_bar.left,
                top: sub_bar.top,
                right: sub_bar.right - ref_w - gap_x,
                bottom: sub_bar.bottom,
            };
            let rr = D2D_RECT_F {
                left: sr.right + gap_x,
                top: sub_bar.top,
                right: sub_bar.right,
                bottom: sub_bar.bottom,
            };
            let chip_y0 = sub_bar.bottom + 6.0 * s;
            let chip_h = 22.0 * s;
            let chip_gap = 4.5 * s;
            let total_w = sub_bar.right - sub_bar.left;
            let chip_w = (total_w - chip_gap * 5.0) / 6.0;
            let mut chips = [D2D_RECT_F::default(); 6];
            for (i, c) in chips.iter_mut().enumerate() {
                let x0 = sub_bar.left + i as f32 * (chip_w + chip_gap);
                *c = D2D_RECT_F {
                    left: x0,
                    top: chip_y0,
                    right: x0 + chip_w,
                    bottom: chip_y0 + chip_h,
                };
            }
            (sr, rr, chips)
        } else {
            (sub_bar, D2D_RECT_F::default(), [D2D_RECT_F::default(); 6])
        };

        // Toolbar buttons layout inside `sub_bar`
        // On Playlists: [▾ Playlist Name (flex)] [+ Mới] [▶ Phát] [🔀 Ngẫu nhiên] [♥ Đồng bộ]
        // On Favorites: [▶ Phát tất cả] [🔀 Ngẫu nhiên] [+ Chép sang Playlist]
        let bh = 28.0 * s;
        let by0 = (sub_bar.top + sub_bar.bottom - bh) * 0.5;
        let by1 = by0 + bh;

        let (btn_pl_select, btn_pl_new, btn_play_all, btn_shuffle, btn_sync_fav) =
            if self.tab == FlyoutTab::Playlists {
                let sync_w = 64.0 * s;
                let shuf_w = 82.0 * s;
                let play_w = 52.0 * s;
                let new_w = 42.0 * s;
                let g_sm = 4.5 * s;

                let r_sync = D2D_RECT_F {
                    left: sub_bar.right - sync_w,
                    top: by0,
                    right: sub_bar.right,
                    bottom: by1,
                };
                let r_shuf = D2D_RECT_F {
                    left: r_sync.left - g_sm - shuf_w,
                    top: by0,
                    right: r_sync.left - g_sm,
                    bottom: by1,
                };
                let r_play = D2D_RECT_F {
                    left: r_shuf.left - g_sm - play_w,
                    top: by0,
                    right: r_shuf.left - g_sm,
                    bottom: by1,
                };
                let r_new = D2D_RECT_F {
                    left: r_play.left - g_sm - new_w,
                    top: by0,
                    right: r_play.left - g_sm,
                    bottom: by1,
                };
                let r_sel = D2D_RECT_F {
                    left: sub_bar.left,
                    top: by0,
                    right: (r_new.left - g_sm).max(sub_bar.left + 40.0 * s),
                    bottom: by1,
                };
                (r_sel, r_new, r_play, r_shuf, r_sync)
            } else {
                // Favorites toolbar
                let play_w = 96.0 * s;
                let shuf_w = 106.0 * s;
                let g_sm = 6.0 * s;
                let r_play = D2D_RECT_F {
                    left: sub_bar.left,
                    top: by0,
                    right: sub_bar.left + play_w,
                    bottom: by1,
                };
                let r_shuf = D2D_RECT_F {
                    left: r_play.right + g_sm,
                    top: by0,
                    right: r_play.right + g_sm + shuf_w,
                    bottom: by1,
                };
                let r_sync = D2D_RECT_F {
                    left: r_shuf.right + g_sm,
                    top: by0,
                    right: sub_bar.right,
                    bottom: by1,
                };
                let z = D2D_RECT_F::default();
                (z, z, r_play, r_shuf, r_sync)
            };

        let list_top = if self.tab == FlyoutTab::Discover {
            mood_chips[0].bottom + 7.0 * s
        } else {
            sub_bar.bottom + 8.0 * s
        };
        let footer_h = 29.0 * s;
        let list_bottom = h - footer_h - 4.0 * s;
        let row_h = 52.0 * s;

        FlyoutGeom {
            w,
            h,
            s,
            pad,
            tab_disc,
            tab_fav,
            tab_pl,
            resume_banner,
            search_rc,
            refresh_rc,
            mood_chips,
            btn_pl_select,
            btn_pl_new,
            btn_play_all,
            btn_shuffle,
            btn_sync_fav,
            list_top,
            list_bottom,
            row_h,
            footer_top: h - footer_h,
        }
    }

    fn active_tracks<'a>(&self, snap: &'a ScSnapshot) -> &'a [ScTrack] {
        match self.tab {
            FlyoutTab::Discover => &snap.search_results,
            FlyoutTab::Favorites => &snap.favorites,
            FlyoutTab::Playlists => snap
                .active_playlist()
                .map(|p| p.tracks.as_slice())
                .unwrap_or(&[]),
        }
    }

    fn hit_test(&self, x: f32, y: f32, snap: &ScSnapshot) -> FlyoutHit {
        let g = self.geometry(snap.suspended_for_external);

        if pt_in_rect(x, y, &g.tab_disc) {
            return FlyoutHit::TabDiscover;
        }
        if pt_in_rect(x, y, &g.tab_fav) {
            return FlyoutHit::TabFavorites;
        }
        if pt_in_rect(x, y, &g.tab_pl) {
            return FlyoutHit::TabPlaylists;
        }

        if let Some(ref banner) = g.resume_banner {
            if pt_in_rect(x, y, banner) {
                return FlyoutHit::BtnResumeSuspended;
            }
        }

        if self.tab == FlyoutTab::Discover {
            if pt_in_rect(x, y, &g.refresh_rc) {
                return FlyoutHit::BtnRefreshDiscover;
            }
            if pt_in_rect(x, y, &g.search_rc) {
                if !self.query_input.is_empty() && x >= g.search_rc.right - 26.0 * g.s {
                    return FlyoutHit::SearchClear;
                }
                return FlyoutHit::SearchBox;
            }
            for (i, chip) in g.mood_chips.iter().enumerate() {
                if pt_in_rect(x, y, chip) {
                    return FlyoutHit::MoodChip(i);
                }
            }
        } else if self.tab == FlyoutTab::Favorites {
            if pt_in_rect(x, y, &g.btn_play_all) {
                return FlyoutHit::BtnPlayAll;
            }
            if pt_in_rect(x, y, &g.btn_shuffle) {
                return FlyoutHit::BtnToggleShuffle;
            }
            if pt_in_rect(x, y, &g.btn_sync_fav) {
                return FlyoutHit::BtnSyncFromFavs;
            }
        } else if self.tab == FlyoutTab::Playlists {
            if pt_in_rect(x, y, &g.btn_pl_select) {
                return FlyoutHit::BtnSwitchPlaylist;
            }
            if pt_in_rect(x, y, &g.btn_pl_new) {
                return FlyoutHit::BtnNewPlaylist;
            }
            if pt_in_rect(x, y, &g.btn_play_all) {
                return FlyoutHit::BtnPlayAll;
            }
            if pt_in_rect(x, y, &g.btn_shuffle) {
                return FlyoutHit::BtnToggleShuffle;
            }
            if pt_in_rect(x, y, &g.btn_sync_fav) {
                return FlyoutHit::BtnSyncFromFavs;
            }
        }

        if y >= g.list_top && y <= g.list_bottom && x >= g.pad && x <= g.w - g.pad {
            let rel_y = y - g.list_top + self.scroll_y;
            if rel_y >= 0.0 {
                let idx = (rel_y / g.row_h).floor() as usize;
                let tracks = self.active_tracks(snap);
                if idx < tracks.len() {
                    let row_right = g.w - g.pad;
                    if self.tab == FlyoutTab::Playlists {
                        // Rightmost 3 micro-buttons: [↑] [↓] [×]
                        if x >= row_right - 24.0 * g.s {
                            return FlyoutHit::RowRemovePlaylist(idx);
                        }
                        if x >= row_right - 46.0 * g.s {
                            return FlyoutHit::RowMoveDown(idx);
                        }
                        if x >= row_right - 68.0 * g.s {
                            return FlyoutHit::RowMoveUp(idx);
                        }
                        return FlyoutHit::RowPlay(idx);
                    } else {
                        // Rightmost 2 micro-buttons: [+ Playlist] [♡ Heart]
                        if x >= row_right - 28.0 * g.s {
                            return FlyoutHit::RowHeart(idx);
                        }
                        if x >= row_right - 54.0 * g.s {
                            return FlyoutHit::RowAddPlaylist(idx);
                        }
                        return FlyoutHit::RowPlay(idx);
                    }
                }
            }
        }

        FlyoutHit::None
    }

    fn clamp_scroll(&mut self, snap: &ScSnapshot) {
        let g = self.geometry(snap.suspended_for_external);
        let total_h = self.active_tracks(snap).len() as f32 * g.row_h;
        let view_h = (g.list_bottom - g.list_top).max(10.0);
        let max_scroll = (total_h - view_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
    }

    pub fn render(&mut self, snap: &ScSnapshot) {
        if !self.is_visible || !self.ensure_rt_and_fonts() {
            return;
        }
        self.clamp_scroll(snap);

        if let Some(ref rt) = self.rt {
            for (&tid, art) in &snap.thumbs {
                let up_to_date = self
                    .thumb_cache
                    .get(&tid)
                    .map(|(id, _)| *id == art.id)
                    .unwrap_or(false);
                if !up_to_date {
                    if let Some(bmp) = create_d2d_thumb(rt, art) {
                        self.thumb_cache.insert(tid, (art.id, bmp));
                    }
                }
            }
        }

        let g = self.geometry(snap.suspended_for_external);
        let Some(rt) = self.rt.clone() else {
            return;
        };
        let Ok(base_rt) = rt.cast::<ID2D1RenderTarget>() else {
            return;
        };

        unsafe {
            rt.BeginDraw();
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);

            rt.Clear(Some(&rgba(0.08, 0.09, 0.11, 1.0)));
            let bg_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(0.11, 0.115, 0.14, 1.0),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(0.07, 0.075, 0.095, 1.0),
                },
            ];
            if let Ok(sc) =
                rt.CreateGradientStopCollection(&bg_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            {
                let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 },
                    endPoint: D2D_POINT_2F { x: g.w, y: g.h },
                };
                if let Ok(gb) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: g.w,
                            bottom: g.h,
                        },
                        &gb,
                    );
                }
            }

            // 1. Header + 3 Tabs (`Khám phá` | `♥ Thích` | `☰ Playlist`)
            self.draw_header_and_tabs(&rt, &g, snap);

            // 2. Optional Background-Suspended Tab Quick-Resume Banner
            if let Some(ref banner_rc) = g.resume_banner {
                self.draw_suspended_banner(&rt, banner_rc, g.s, snap);
            }

            // 3. Sub-header (Search box + Refresh + Mood Chips OR Playlist/Favorites Toolbar)
            match self.tab {
                FlyoutTab::Discover => self.draw_search_box(&rt, &g, snap),
                FlyoutTab::Favorites | FlyoutTab::Playlists => {
                    self.draw_playlist_toolbar(&rt, &g, snap);
                }
            }

            // 4. Track List
            self.draw_track_list(&rt, &base_rt, &g, snap);

            // 5. Status Footer
            self.draw_footer(&rt, &g, snap);

            if rt.EndDraw(None, None).is_err() {
                self.rt = None;
                self.thumb_cache.clear();
            }
        }
    }

    unsafe fn draw_header_and_tabs(
        &self,
        rt: &ID2D1HwndRenderTarget,
        g: &FlyoutGeom,
        snap: &ScSnapshot,
    ) {
        let s = g.s;
        let cy = (g.tab_disc.top + g.tab_disc.bottom) * 0.5;

        let badge_r = 10.0 * s;
        let badge_cx = g.pad + badge_r;
        if let Ok(ob) = rt.CreateSolidColorBrush(&rgba(1.0, 0.36, 0.12, 0.96), None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: badge_cx, y: cy },
                    radiusX: badge_r,
                    radiusY: badge_r,
                },
                &ob,
            );
        }
        if let Ok(wb) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.96), None) {
            let bars = [-4.0f32, -1.3, 1.3, 4.0];
            let heights = [4.2f32, 7.8, 6.0, 3.6];
            for (dx, bh) in bars.iter().zip(heights.iter()) {
                let bx = badge_cx + dx * s;
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: bx,
                        y: cy - bh * 0.5 * s,
                    },
                    D2D_POINT_2F {
                        x: bx,
                        y: cy + bh * 0.5 * s,
                    },
                    &wb,
                    1.45 * s,
                    Some(&self.round_stroke),
                );
            }
        }

        if let Some(ref hfmt) = self.header_fmt {
            if let Ok(tb) = rt.CreateSolidColorBrush(&rgba(0.97, 0.98, 1.0, 0.98), None) {
                let title = "SoundCloud";
                let wide: Vec<u16> = title.encode_utf16().collect();
                rt.DrawText(
                    &wide,
                    hfmt,
                    &D2D_RECT_F {
                        left: badge_cx + badge_r + 7.0 * s,
                        top: g.tab_disc.top,
                        right: g.tab_disc.left - 4.0 * s,
                        bottom: g.tab_disc.bottom,
                    },
                    &tb,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let Some(ref tfmt) = self.tab_fmt else {
            return;
        };

        let draw_tab =
            |rc: &D2D_RECT_F, label: &str, active: bool, hovered: bool, accent: (f32, f32, f32)| {
                let rr = D2D1_ROUNDED_RECT {
                    rect: *rc,
                    radiusX: (rc.bottom - rc.top) * 0.5,
                    radiusY: (rc.bottom - rc.top) * 0.5,
                };
                let bg = if active {
                    rgba(accent.0, accent.1, accent.2, 0.24)
                } else if hovered {
                    rgba(1.0, 1.0, 1.0, 0.10)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.05)
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&bg, None) {
                    rt.FillRoundedRectangle(&rr, &b);
                }
                if active {
                    if let Ok(bb) = rt
                        .CreateSolidColorBrush(&rgba(accent.0, accent.1, accent.2, 0.56), None)
                    {
                        rt.DrawRoundedRectangle(&rr, &bb, 1.0 * s, None);
                    }
                }
                let fg = if active {
                    rgba(1.0, 1.0, 1.0, 0.98)
                } else {
                    rgba(0.78, 0.82, 0.88, 0.78)
                };
                if let Ok(fb) = rt.CreateSolidColorBrush(&fg, None) {
                    let wide: Vec<u16> = label.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        tfmt,
                        rc,
                        &fb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            };

        let t = tr(self.lang);
        draw_tab(
            &g.tab_disc,
            t.sc_tab_discover,
            self.tab == FlyoutTab::Discover,
            self.hovered_hit == FlyoutHit::TabDiscover,
            (1.0, 0.44, 0.18),
        );
        let fav_label = format!("♥ {} ({})", t.sc_tab_fav, snap.favorites.len());
        draw_tab(
            &g.tab_fav,
            &fav_label,
            self.tab == FlyoutTab::Favorites,
            self.hovered_hit == FlyoutHit::TabFavorites,
            (1.0, 0.30, 0.45),
        );
        let pl_count = snap
            .active_playlist()
            .map(|p| p.tracks.len())
            .unwrap_or(0);
        let pl_label = format!("☰ {} ({})", t.sc_tab_playlist, pl_count);
        draw_tab(
            &g.tab_pl,
            &pl_label,
            self.tab == FlyoutTab::Playlists,
            self.hovered_hit == FlyoutHit::TabPlaylists,
            (0.0, 0.88, 0.62),
        );
    }

    unsafe fn draw_suspended_banner(
        &self,
        rt: &ID2D1HwndRenderTarget,
        rc: &D2D_RECT_F,
        s: f32,
        snap: &ScSnapshot,
    ) {
        let hov = self.hovered_hit == FlyoutHit::BtnResumeSuspended;
        let rr = D2D1_ROUNDED_RECT {
            rect: *rc,
            radiusX: 7.0 * s,
            radiusY: 7.0 * s,
        };
        let bg = rgba(0.0, 0.88, 0.60, if hov { 0.24 } else { 0.15 });
        if let Ok(b) = rt.CreateSolidColorBrush(&bg, None) {
            rt.FillRoundedRectangle(&rr, &b);
        }
        if let Ok(bb) = rt.CreateSolidColorBrush(&rgba(0.0, 0.92, 0.65, 0.45), None) {
            rt.DrawRoundedRectangle(&rr, &bb, 1.0 * s, None);
        }
        if let Some(ref fmt) = self.tool_fmt {
            let track_name = snap
                .current_track
                .as_ref()
                .map(|t| t.title.as_str())
                .unwrap_or("SoundCloud");
            let text = format!("{} {}", tr(self.lang).sc_resume_now_prefix, track_name);
            if let Ok(tb) = rt.CreateSolidColorBrush(&rgba(0.45, 0.98, 0.80, 0.98), None) {
                let wide: Vec<u16> = text.encode_utf16().collect();
                let inner = D2D_RECT_F {
                    left: rc.left + 8.0 * s,
                    top: rc.top,
                    right: rc.right - 8.0 * s,
                    bottom: rc.bottom,
                };
                rt.DrawText(
                    &wide,
                    fmt,
                    &inner,
                    &tb,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    unsafe fn draw_playlist_toolbar(
        &self,
        rt: &ID2D1HwndRenderTarget,
        g: &FlyoutGeom,
        snap: &ScSnapshot,
    ) {
        let Some(ref fmt) = self.tool_fmt else {
            return;
        };
        let s = g.s;

        let draw_pill_btn =
            |rc: &D2D_RECT_F, label: &str, active: bool, hov: bool, accent: (f32, f32, f32)| {
                let rr = D2D1_ROUNDED_RECT {
                    rect: *rc,
                    radiusX: 7.0 * s,
                    radiusY: 7.0 * s,
                };
                let bg = if active {
                    rgba(accent.0, accent.1, accent.2, if hov { 0.30 } else { 0.22 })
                } else if hov {
                    rgba(1.0, 1.0, 1.0, 0.13)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.065)
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&bg, None) {
                    rt.FillRoundedRectangle(&rr, &b);
                }
                let border = if active {
                    rgba(accent.0, accent.1, accent.2, 0.52)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.10)
                };
                if let Ok(bb) = rt.CreateSolidColorBrush(&border, None) {
                    rt.DrawRoundedRectangle(&rr, &bb, 0.9 * s, None);
                }
                let fg = if active {
                    rgba(1.0, 1.0, 1.0, 0.98)
                } else {
                    rgba(0.86, 0.89, 0.94, 0.86)
                };
                if let Ok(fb) = rt.CreateSolidColorBrush(&fg, None) {
                    let wide: Vec<u16> = label.encode_utf16().collect();
                    let pad_rc = D2D_RECT_F {
                        left: rc.left + 4.0 * s,
                        top: rc.top,
                        right: rc.right - 4.0 * s,
                        bottom: rc.bottom,
                    };
                    rt.DrawText(
                        &wide,
                        fmt,
                        &pad_rc,
                        &fb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            };

        let t = tr(self.lang);
        if self.tab == FlyoutTab::Playlists {
            let pl_name = snap
                .active_playlist()
                .map(|p| p.name.as_str())
                .unwrap_or(t.sc_tab_playlist);
            let sel_label = if snap.playlists.len() > 1 {
                format!(
                    "▾ {} ({}/{})",
                    pl_name,
                    snap.active_playlist_idx + 1,
                    snap.playlists.len()
                )
            } else {
                format!("♪ {}", pl_name)
            };
            draw_pill_btn(
                &g.btn_pl_select,
                &sel_label,
                false,
                self.hovered_hit == FlyoutHit::BtnSwitchPlaylist,
                (0.0, 0.88, 0.62),
            );
            draw_pill_btn(
                &g.btn_pl_new,
                t.sc_btn_new_pl,
                false,
                self.hovered_hit == FlyoutHit::BtnNewPlaylist,
                (0.0, 0.88, 0.62),
            );
            draw_pill_btn(
                &g.btn_play_all,
                t.sc_btn_play,
                false,
                self.hovered_hit == FlyoutHit::BtnPlayAll,
                (1.0, 0.45, 0.18),
            );
            let shuf_label = if snap.shuffle_enabled {
                t.sc_btn_shuffle_on
            } else {
                t.sc_btn_order
            };
            draw_pill_btn(
                &g.btn_shuffle,
                shuf_label,
                snap.shuffle_enabled,
                self.hovered_hit == FlyoutHit::BtnToggleShuffle,
                (0.0, 0.88, 0.62),
            );
            draw_pill_btn(
                &g.btn_sync_fav,
                t.sc_btn_sync_fav,
                false,
                self.hovered_hit == FlyoutHit::BtnSyncFromFavs,
                (1.0, 0.30, 0.45),
            );
        } else {
            // Favorites tab toolbar
            draw_pill_btn(
                &g.btn_play_all,
                t.sc_btn_play_all,
                false,
                self.hovered_hit == FlyoutHit::BtnPlayAll,
                (1.0, 0.30, 0.45),
            );
            let shuf_label = if snap.shuffle_enabled {
                t.sc_btn_fav_shuf_on
            } else {
                t.sc_btn_fav_order
            };
            draw_pill_btn(
                &g.btn_shuffle,
                shuf_label,
                snap.shuffle_enabled,
                self.hovered_hit == FlyoutHit::BtnToggleShuffle,
                (0.0, 0.88, 0.62),
            );
            draw_pill_btn(
                &g.btn_sync_fav,
                t.sc_btn_copy_to_pl,
                false,
                self.hovered_hit == FlyoutHit::BtnSyncFromFavs,
                (0.0, 0.88, 0.62),
            );
        }
    }

    unsafe fn draw_search_box(
        &self,
        rt: &ID2D1HwndRenderTarget,
        g: &FlyoutGeom,
        snap: &ScSnapshot,
    ) {
        let s = g.s;
        let t = tr(self.lang);
        let rr = D2D1_ROUNDED_RECT {
            rect: g.search_rc,
            radiusX: 9.0 * s,
            radiusY: 9.0 * s,
        };

        if let Ok(bg) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.065), None) {
            rt.FillRoundedRectangle(&rr, &bg);
        }
        if let Ok(bb) = rt.CreateSolidColorBrush(&rgba(1.0, 0.45, 0.20, 0.42), None) {
            rt.DrawRoundedRectangle(&rr, &bb, 1.0 * s, None);
        }

        let cy = (g.search_rc.top + g.search_rc.bottom) * 0.5;
        let icon_cx = g.search_rc.left + 14.5 * s;
        if let Ok(ib) = rt.CreateSolidColorBrush(&rgba(0.85, 0.88, 0.94, 0.65), None) {
            let gr = 4.5 * s;
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: icon_cx - 1.0 * s,
                        y: cy - 1.0 * s,
                    },
                    radiusX: gr,
                    radiusY: gr,
                },
                &ib,
                1.4 * s,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F {
                    x: icon_cx + 2.3 * s,
                    y: cy + 2.3 * s,
                },
                D2D_POINT_2F {
                    x: icon_cx + 5.5 * s,
                    y: cy + 5.5 * s,
                },
                &ib,
                1.5 * s,
                Some(&self.round_stroke),
            );
        }

        if let Some(ref ifmt) = self.input_fmt {
            let text_rc = D2D_RECT_F {
                left: g.search_rc.left + 29.0 * s,
                top: g.search_rc.top + 2.0 * s,
                right: g.search_rc.right - 25.0 * s,
                bottom: g.search_rc.bottom - 2.0 * s,
            };

            if self.query_input.is_empty() {
                let raw_ph = t.sc_search_placeholder;
                let ph = if self.caret_visible {
                    format!("|{}", raw_ph)
                } else {
                    format!(" {}", raw_ph)
                };
                if let Ok(pb) = rt.CreateSolidColorBrush(&rgba(0.75, 0.79, 0.86, 0.46), None) {
                    let wide: Vec<u16> = ph.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        ifmt,
                        &text_rc,
                        &pb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            } else {
                let disp = if self.caret_visible {
                    format!("{}|", self.query_input)
                } else {
                    self.query_input.clone()
                };
                if let Ok(tb) = rt.CreateSolidColorBrush(&rgba(0.97, 0.98, 1.0, 0.96), None) {
                    let wide: Vec<u16> = disp.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        ifmt,
                        &text_rc,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                let cx = g.search_rc.right - 13.0 * s;
                let ca = if self.hovered_hit == FlyoutHit::SearchClear {
                    0.92
                } else {
                    0.46
                };
                if let Ok(cb) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, ca), None) {
                    let d = 3.2 * s;
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: cx - d,
                            y: cy - d,
                        },
                        D2D_POINT_2F {
                            x: cx + d,
                            y: cy + d,
                        },
                        &cb,
                        1.3 * s,
                        Some(&self.round_stroke),
                    );
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: cx + d,
                            y: cy - d,
                        },
                        D2D_POINT_2F {
                            x: cx - d,
                            y: cy + d,
                        },
                        &cb,
                        1.3 * s,
                        Some(&self.round_stroke),
                    );
                }
            }
        }

        // Refresh Discover button (crisp vector refresh icon + localized text)
        let ref_hov = self.hovered_hit == FlyoutHit::BtnRefreshDiscover;
        let ref_rr = D2D1_ROUNDED_RECT {
            rect: g.refresh_rc,
            radiusX: 8.5 * s,
            radiusY: 8.5 * s,
        };
        let ref_bg = if ref_hov {
            rgba(1.0, 0.45, 0.20, 0.30)
        } else {
            rgba(1.0, 0.45, 0.20, 0.16)
        };
        if let Ok(rb) = rt.CreateSolidColorBrush(&ref_bg, None) {
            rt.FillRoundedRectangle(&ref_rr, &rb);
        }
        let ref_bd = rgba(1.0, 0.48, 0.24, if ref_hov { 0.72 } else { 0.42 });
        if let Ok(bb) = rt.CreateSolidColorBrush(&ref_bd, None) {
            rt.DrawRoundedRectangle(&ref_rr, &bb, 0.95 * s, None);
        }
        if let Ok(fb) = rt.CreateSolidColorBrush(&rgba(1.0, 0.92, 0.86, 0.96), None) {
            // Crisp vector refresh icon on left side of button
            let icx = g.refresh_rc.left + 13.5 * s;
            let icy = (g.refresh_rc.top + g.refresh_rc.bottom) * 0.5;
            let ir = 4.2 * s;
            if let Ok(path) = self.d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = path.Open() {
                    use windows::Win32::Graphics::Direct2D::Common::{
                        D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
                    };
                    use windows::Win32::Graphics::Direct2D::{
                        D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    };
                    use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F;
                    let a0 = -0.35f32;
                    let a1 = 4.65f32;
                    sink.BeginFigure(
                        D2D_POINT_2F {
                            x: icx + ir * a0.cos(),
                            y: icy + ir * a0.sin(),
                        },
                        D2D1_FIGURE_BEGIN_HOLLOW,
                    );
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: D2D_POINT_2F {
                            x: icx + ir * a1.cos(),
                            y: icy + ir * a1.sin(),
                        },
                        size: D2D_SIZE_F {
                            width: ir,
                            height: ir,
                        },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_LARGE,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    if sink.Close().is_ok() {
                        rt.DrawGeometry(&path, &fb, 1.35 * s, Some(&self.round_stroke));
                    }
                }
            }
            // Small arrowhead at top-right of arc
            let tip_x = icx + ir * 0.92;
            let tip_y = icy - ir * 0.34;
            rt.DrawLine(
                D2D_POINT_2F { x: tip_x - 2.6 * s, y: tip_y - 0.6 * s },
                D2D_POINT_2F { x: tip_x + 0.3 * s, y: tip_y + 0.1 * s },
                &fb,
                1.3 * s,
                Some(&self.round_stroke),
            );
            rt.DrawLine(
                D2D_POINT_2F { x: tip_x + 0.2 * s, y: tip_y - 2.7 * s },
                D2D_POINT_2F { x: tip_x + 0.3 * s, y: tip_y + 0.1 * s },
                &fb,
                1.3 * s,
                Some(&self.round_stroke),
            );

            if let Some(ref tfmt) = self.tool_fmt {
                let lbl_rc = D2D_RECT_F {
                    left: g.refresh_rc.left + 17.5 * s,
                    top: g.refresh_rc.top,
                    right: g.refresh_rc.right - 2.0 * s,
                    bottom: g.refresh_rc.bottom,
                };
                let wide: Vec<u16> = t.sc_btn_refresh.encode_utf16().collect();
                rt.DrawText(
                    &wide,
                    tfmt,
                    &lbl_rc,
                    &fb,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // 6 clickable mood/genre chips (`Tất cả` | `V-Pop` | `Chill` | `Remix` | `Rap` | `Quốc tế`)
        if let Some(ref tfmt) = self.tool_fmt {
            for (i, chip_rc) in g.mood_chips.iter().enumerate() {
                let active =
                    self.query_input.is_empty() && snap.discover_mood_idx == i;
                let hov = self.hovered_hit == FlyoutHit::MoodChip(i);
                let c_rr = D2D1_ROUNDED_RECT {
                    rect: *chip_rc,
                    radiusX: (chip_rc.bottom - chip_rc.top) * 0.5,
                    radiusY: (chip_rc.bottom - chip_rc.top) * 0.5,
                };
                let c_bg = if active {
                    rgba(1.0, 0.44, 0.18, 0.26)
                } else if hov {
                    rgba(1.0, 1.0, 1.0, 0.12)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.05)
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&c_bg, None) {
                    rt.FillRoundedRectangle(&c_rr, &b);
                }
                if active {
                    if let Ok(bb) = rt.CreateSolidColorBrush(&rgba(1.0, 0.48, 0.22, 0.58), None) {
                        rt.DrawRoundedRectangle(&c_rr, &bb, 0.9 * s, None);
                    }
                }
                let fg = if active {
                    rgba(1.0, 0.96, 0.92, 0.98)
                } else {
                    rgba(0.80, 0.84, 0.90, if hov { 0.92 } else { 0.72 })
                };
                if let Ok(fb) = rt.CreateSolidColorBrush(&fg, None) {
                    let wide: Vec<u16> = t.sc_moods[i].encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        tfmt,
                        chip_rc,
                        &fb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
    }

    unsafe fn draw_track_list(
        &self,
        rt: &ID2D1HwndRenderTarget,
        base_rt: &ID2D1RenderTarget,
        g: &FlyoutGeom,
        snap: &ScSnapshot,
    ) {
        let s = g.s;
        let list_clip = D2D_RECT_F {
            left: g.pad - 2.0 * s,
            top: g.list_top,
            right: g.w - 4.0 * s,
            bottom: g.list_bottom,
        };
        rt.PushAxisAlignedClip(&list_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        let tracks = self.active_tracks(snap);
        if tracks.is_empty() {
            if let Some(ref sub_fmt) = self.row_sub_fmt {
                let t = tr(self.lang);
                let empty_msg = match self.tab {
                    FlyoutTab::Favorites => t.sc_empty_fav,
                    FlyoutTab::Playlists => t.sc_empty_pl,
                    FlyoutTab::Discover => {
                        if snap.is_searching {
                            t.sc_empty_searching
                        } else {
                            t.sc_empty_discover
                        }
                    }
                };
                if let Ok(eb) = rt.CreateSolidColorBrush(&rgba(0.78, 0.82, 0.88, 0.58), None) {
                    let wide: Vec<u16> = empty_msg.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        sub_fmt,
                        &D2D_RECT_F {
                            left: g.pad + 6.0 * s,
                            top: g.list_top + 26.0 * s,
                            right: g.w - g.pad - 6.0 * s,
                            bottom: g.list_top + 90.0 * s,
                        },
                        &eb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            rt.PopAxisAlignedClip();
            return;
        }

        let cur_playing_id = if snap.active_mode || snap.suspended_for_external {
            snap.current_track.as_ref().map(|t| t.id).unwrap_or(0)
        } else {
            0
        };

        for (idx, track) in tracks.iter().enumerate() {
            let y0 = g.list_top + idx as f32 * g.row_h - self.scroll_y;
            let y1 = y0 + g.row_h - 3.0 * s;
            if y1 < g.list_top || y0 > g.list_bottom {
                continue;
            }

            let is_current = cur_playing_id == track.id && track.id != 0;
            let is_being_dragged = self.drag_reorder_active && self.drag_reorder_from == Some(idx);
            let is_row_hov = matches!(
                self.hovered_hit,
                FlyoutHit::RowPlay(i)
                    | FlyoutHit::RowHeart(i)
                    | FlyoutHit::RowAddPlaylist(i)
                    | FlyoutHit::RowMoveUp(i)
                    | FlyoutHit::RowMoveDown(i)
                    | FlyoutHit::RowRemovePlaylist(i) if i == idx
            );

            let row_rc = D2D_RECT_F {
                left: g.pad,
                top: y0,
                right: g.w - g.pad,
                bottom: y1,
            };

            if is_being_dragged || is_current || is_row_hov {
                let bg = if is_being_dragged {
                    rgba(0.0, 0.88, 0.62, 0.22)
                } else if is_current {
                    rgba(1.0, 0.40, 0.16, if is_row_hov { 0.19 } else { 0.13 })
                } else {
                    rgba(1.0, 1.0, 1.0, 0.065)
                };
                if let Ok(rb) = rt.CreateSolidColorBrush(&bg, None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: row_rc,
                            radiusX: 8.0 * s,
                            radiusY: 8.0 * s,
                        },
                        &rb,
                    );
                }
            }

            // 1. Cover Art Thumbnail (`38x38`)
            let thumb_sz = 38.0 * s;
            let cy = (y0 + y1) * 0.5;
            let thumb_rc = D2D_RECT_F {
                left: row_rc.left + 6.0 * s,
                top: cy - thumb_sz * 0.5,
                right: row_rc.left + 6.0 * s + thumb_sz,
                bottom: cy + thumb_sz * 0.5,
            };
            let thumb_rr = D2D1_ROUNDED_RECT {
                rect: thumb_rc,
                radiusX: 6.0 * s,
                radiusY: 6.0 * s,
            };

            if let Some((_, bmp)) = self.thumb_cache.get(&track.id) {
                let bsz = bmp.GetSize();
                let bp = D2D1_BRUSH_PROPERTIES {
                    opacity: 1.0,
                    transform: Matrix3x2 {
                        M11: thumb_sz / bsz.width.max(1.0),
                        M12: 0.0,
                        M21: 0.0,
                        M22: thumb_sz / bsz.height.max(1.0),
                        M31: thumb_rc.left,
                        M32: thumb_rc.top,
                    },
                };
                let bbp = D2D1_BITMAP_BRUSH_PROPERTIES {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                };
                if let Ok(bbrush) = rt.CreateBitmapBrush(bmp, Some(&bbp), Some(&bp)) {
                    rt.FillRoundedRectangle(&thumb_rr, &bbrush);
                }
            } else if let Ok(fb) = rt.CreateSolidColorBrush(&rgba(0.18, 0.20, 0.25, 1.0), None) {
                rt.FillRoundedRectangle(&thumb_rr, &fb);
            }

            if is_current {
                if let Ok(ov) = rt.CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 0.46), None) {
                    rt.FillRoundedRectangle(&thumb_rr, &ov);
                }
                let eq_col = if snap.suspended_for_external {
                    rgba(0.35, 0.94, 0.72, 0.96)
                } else {
                    rgba(1.0, 0.48, 0.20, 0.98)
                };
                if let Ok(eb) = rt.CreateSolidColorBrush(&eq_col, None) {
                    let tcx = (thumb_rc.left + thumb_rc.right) * 0.5;
                    for (bi, dx) in [-4.5f32, 0.0, 4.5].iter().enumerate() {
                        let h_anim = if snap.is_playing && snap.active_mode {
                            (4.0 + 6.5 * ((self.eq_phase + bi as f32 * 1.4).sin().abs())) * s
                        } else {
                            3.5 * s
                        };
                        rt.DrawLine(
                            D2D_POINT_2F {
                                x: tcx + dx * s,
                                y: cy + 5.5 * s,
                            },
                            D2D_POINT_2F {
                                x: tcx + dx * s,
                                y: cy + 5.5 * s - h_anim,
                            },
                            &eb,
                            2.1 * s,
                            Some(&self.round_stroke),
                        );
                    }
                }
            }

            // 2. Title & Subtitle
            let txt_left = thumb_rc.right + 10.0 * s;
            let actions_width = if self.tab == FlyoutTab::Playlists {
                70.0 * s
            } else {
                56.0 * s
            };
            let txt_right = row_rc.right - actions_width;

            if let Some(ref tfmt) = self.row_title_fmt {
                let disp_title = if self.tab == FlyoutTab::Playlists {
                    format!("{}. {}", idx + 1, track.title)
                } else {
                    track.title.clone()
                };
                let title_col = if is_current {
                    rgba(1.0, 0.58, 0.30, 0.99)
                } else {
                    rgba(0.96, 0.97, 0.99, 0.96)
                };
                if let Ok(tb) = rt.CreateSolidColorBrush(&title_col, None) {
                    let wide: Vec<u16> = disp_title.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        tfmt,
                        &D2D_RECT_F {
                            left: txt_left,
                            top: y0 + 5.0 * s,
                            right: txt_right,
                            bottom: cy + 1.0 * s,
                        },
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            if let Some(ref sfmt) = self.row_sub_fmt {
                let dur_str = format_duration_ms(track.duration_ms);
                let sub = if track.playback_count > 0 {
                    format!(
                        "{} • {} • ▶ {}",
                        track.artist,
                        dur_str,
                        format_compact_count(track.playback_count)
                    )
                } else if track.duration_ms > 0 {
                    format!("{} • {}", track.artist, dur_str)
                } else {
                    track.artist.clone()
                };

                if let Ok(sb) = rt.CreateSolidColorBrush(&rgba(0.75, 0.79, 0.86, 0.68), None) {
                    let wide: Vec<u16> = sub.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        sfmt,
                        &D2D_RECT_F {
                            left: txt_left,
                            top: cy,
                            right: txt_right,
                            bottom: y1 - 4.0 * s,
                        },
                        &sb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // 3. Row Right Action Buttons
            if self.tab == FlyoutTab::Playlists {
                // [↑] [↓] [×] reorder & remove buttons
                let up_cx = row_rc.right - 57.0 * s;
                let dn_cx = row_rc.right - 35.0 * s;
                let rm_cx = row_rc.right - 13.5 * s;

                let up_a = if idx == 0 {
                    0.18
                } else if self.hovered_hit == FlyoutHit::RowMoveUp(idx) {
                    0.96
                } else {
                    0.52
                };
                self.draw_chevron_arrow(rt, up_cx, cy, s, true, up_a);

                let dn_a = if idx + 1 >= tracks.len() {
                    0.18
                } else if self.hovered_hit == FlyoutHit::RowMoveDown(idx) {
                    0.96
                } else {
                    0.52
                };
                self.draw_chevron_arrow(rt, dn_cx, cy, s, false, dn_a);

                let rm_hov = self.hovered_hit == FlyoutHit::RowRemovePlaylist(idx);
                let rm_col = if rm_hov {
                    rgba(1.0, 0.42, 0.46, 0.96)
                } else {
                    rgba(0.85, 0.88, 0.92, 0.46)
                };
                if let Ok(rb) = rt.CreateSolidColorBrush(&rm_col, None) {
                    let d = 3.2 * s;
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: rm_cx - d,
                            y: cy - d,
                        },
                        D2D_POINT_2F {
                            x: rm_cx + d,
                            y: cy + d,
                        },
                        &rb,
                        1.35 * s,
                        Some(&self.round_stroke),
                    );
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: rm_cx + d,
                            y: cy - d,
                        },
                        D2D_POINT_2F {
                            x: rm_cx - d,
                            y: cy + d,
                        },
                        &rb,
                        1.35 * s,
                        Some(&self.round_stroke),
                    );
                }
            } else {
                // [+ / ✓ Add to Playlist] and [♡ / ♥ Like]
                let add_cx = row_rc.right - 41.0 * s;
                let heart_cx = row_rc.right - 15.0 * s;

                let in_pl = snap.is_in_active_playlist(track.id);
                let add_hov = self.hovered_hit == FlyoutHit::RowAddPlaylist(idx);
                self.draw_add_or_check_icon(rt, add_cx, cy, s, in_pl, add_hov);

                let liked = snap.is_liked(track.id, &track.title, &track.artist);
                let h_hov = self.hovered_hit == FlyoutHit::RowHeart(idx);
                let h_rgb = if liked {
                    (1.0, 0.29, 0.43)
                } else if h_hov {
                    (1.0, 0.56, 0.66)
                } else {
                    (0.82, 0.85, 0.90)
                };
                let h_alpha = if liked || h_hov { 0.96 } else { 0.52 };
                draw_heart_vector(
                    &self.d2d_factory,
                    base_rt,
                    &self.round_stroke,
                    heart_cx,
                    cy,
                    s * 0.90,
                    liked,
                    h_rgb,
                    h_alpha,
                );
            }
        }

        // Visual drop-line indicator during drag-reorder in Playlists tab
        if self.drag_reorder_active && self.tab == FlyoutTab::Playlists {
            let line_y = g.list_top + (self.drag_reorder_target as f32) * g.row_h - self.scroll_y;
            if let Ok(lb) = rt.CreateSolidColorBrush(&rgba(0.0, 0.94, 0.64, 0.95), None) {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: g.pad + 4.0 * s,
                        y: line_y,
                    },
                    D2D_POINT_2F {
                        x: g.w - g.pad - 4.0 * s,
                        y: line_y,
                    },
                    &lb,
                    2.2 * s,
                    Some(&self.round_stroke),
                );
            }
        }

        // Thin scrollbar
        let total_h = tracks.len() as f32 * g.row_h;
        let view_h = (g.list_bottom - g.list_top).max(10.0);
        if total_h > view_h + 2.0 {
            let thumb_h = ((view_h / total_h) * view_h).max(24.0 * s);
            let max_sc = (total_h - view_h).max(1.0);
            let thumb_y = g.list_top + (self.scroll_y / max_sc) * (view_h - thumb_h);
            if let Ok(sb) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.18), None) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: g.w - 6.5 * s,
                            top: thumb_y,
                            right: g.w - 3.5 * s,
                            bottom: thumb_y + thumb_h,
                        },
                        radiusX: 1.5 * s,
                        radiusY: 1.5 * s,
                    },
                    &sb,
                );
            }
        }

        rt.PopAxisAlignedClip();
    }

    unsafe fn draw_chevron_arrow(
        &self,
        rt: &ID2D1HwndRenderTarget,
        cx: f32,
        cy: f32,
        s: f32,
        up: bool,
        alpha: f32,
    ) {
        let Ok(b) = rt.CreateSolidColorBrush(&rgba(0.92, 0.95, 1.0, alpha), None) else {
            return;
        };
        let dy = if up { -2.4 * s } else { 2.4 * s };
        let tip = D2D_POINT_2F { x: cx, y: cy + dy };
        let left = D2D_POINT_2F {
            x: cx - 4.0 * s,
            y: cy - dy * 0.85,
        };
        let right = D2D_POINT_2F {
            x: cx + 4.0 * s,
            y: cy - dy * 0.85,
        };
        rt.DrawLine(left, tip, &b, 1.45 * s, Some(&self.round_stroke));
        rt.DrawLine(tip, right, &b, 1.45 * s, Some(&self.round_stroke));
    }

    unsafe fn draw_add_or_check_icon(
        &self,
        rt: &ID2D1HwndRenderTarget,
        cx: f32,
        cy: f32,
        s: f32,
        in_playlist: bool,
        hov: bool,
    ) {
        if in_playlist {
            let a = if hov { 1.0 } else { 0.90 };
            if let Ok(b) = rt.CreateSolidColorBrush(&rgba(0.0, 0.92, 0.62, a), None) {
                let p0 = D2D_POINT_2F {
                    x: cx - 4.2 * s,
                    y: cy + 0.2 * s,
                };
                let p1 = D2D_POINT_2F {
                    x: cx - 1.2 * s,
                    y: cy + 3.4 * s,
                };
                let p2 = D2D_POINT_2F {
                    x: cx + 4.5 * s,
                    y: cy - 3.2 * s,
                };
                rt.DrawLine(p0, p1, &b, 1.55 * s, Some(&self.round_stroke));
                rt.DrawLine(p1, p2, &b, 1.55 * s, Some(&self.round_stroke));
            }
        } else {
            let a = if hov { 0.96 } else { 0.50 };
            let col = if hov {
                rgba(0.35, 0.95, 0.72, a)
            } else {
                rgba(0.84, 0.88, 0.92, a)
            };
            if let Ok(b) = rt.CreateSolidColorBrush(&col, None) {
                let r = 4.2 * s;
                rt.DrawLine(
                    D2D_POINT_2F { x: cx - r, y: cy },
                    D2D_POINT_2F { x: cx + r, y: cy },
                    &b,
                    1.4 * s,
                    Some(&self.round_stroke),
                );
                rt.DrawLine(
                    D2D_POINT_2F { x: cx, y: cy - r },
                    D2D_POINT_2F { x: cx, y: cy + r },
                    &b,
                    1.4 * s,
                    Some(&self.round_stroke),
                );
            }
        }
    }

    unsafe fn draw_footer(&self, rt: &ID2D1HwndRenderTarget, g: &FlyoutGeom, snap: &ScSnapshot) {
        let s = g.s;
        if let Ok(line_b) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.07), None) {
            rt.DrawLine(
                D2D_POINT_2F {
                    x: g.pad,
                    y: g.footer_top,
                },
                D2D_POINT_2F {
                    x: g.w - g.pad,
                    y: g.footer_top,
                },
                &line_b,
                1.0 * s,
                None,
            );
        }

        if let Some(ref ffmt) = self.footer_fmt {
            let t = tr(self.lang);
            let base_status = if snap.status_msg == "Sẵn sàng khám phá SoundCloud" {
                t.sc_ready_status
            } else {
                snap.status_msg.as_str()
            };
            let footer_txt = if self.tab == FlyoutTab::Playlists && !snap.is_searching {
                format!("{} ({})", base_status, t.sc_pl_reorder_hint)
            } else {
                base_status.to_string()
            };
            let col = if snap.is_buffering || snap.is_searching {
                rgba(1.0, 0.62, 0.30, 0.90)
            } else {
                rgba(0.75, 0.80, 0.86, 0.68)
            };
            if let Ok(fb) = rt.CreateSolidColorBrush(&col, None) {
                let wide: Vec<u16> = footer_txt.encode_utf16().collect();
                rt.DrawText(
                    &wide,
                    ffmt,
                    &D2D_RECT_F {
                        left: g.pad,
                        top: g.footer_top,
                        right: g.w - g.pad,
                        bottom: g.h - 2.0 * s,
                    },
                    &fb,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    pub fn handle_wnd_msg(
        &mut self,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        sc_ctl: &SoundCloudController,
        sc_snap: &ScSnapshot,
        on_start_sc_playback: &mut dyn FnMut(),
        on_shuffle_toggled: &mut dyn FnMut(bool),
    ) -> Option<LRESULT> {
        unsafe {
            match msg {
                WM_ACTIVATE => {
                    let state = (wparam.0 & 0xFFFF) as u32;
                    if state == 0 && self.is_visible {
                        self.last_auto_closed = Some(Instant::now());
                        self.hide();
                    }
                    Some(LRESULT(0))
                }
                WM_SIZE => {
                    let nw = (lparam.0 & 0xFFFF) as i16 as u32;
                    let nh = ((lparam.0 >> 16) & 0xFFFF) as i16 as u32;
                    if let Some(ref rt) = self.rt {
                        let _ = rt.Resize(&D2D_SIZE_U {
                            width: nw.max(1),
                            height: nh.max(1),
                        });
                    }
                    Some(LRESULT(0))
                }
                WM_PAINT => {
                    self.render(sc_snap);
                    let _ = ValidateRect(self.hwnd, None);
                    Some(LRESULT(0))
                }
                WM_TIMER => {
                    match wparam.0 {
                        TIMER_CARET_ID => {
                            self.caret_visible = !self.caret_visible;
                            self.eq_phase += 0.9;
                            self.render(sc_snap);
                        }
                        TIMER_DEBOUNCE_SEARCH_ID => {
                            let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID);
                            sc_ctl.send(ScCommand::Search(self.query_input.clone()));
                        }
                        _ => {}
                    }
                    Some(LRESULT(0))
                }
                WM_MOUSEMOVE => {
                    if !self.tracking_leave {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: self.hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        self.tracking_leave = true;
                    }
                    let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                    let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

                    // Drag-to-reorder rows in `Playlists` tab!
                    if let Some(from_idx) = self.drag_reorder_from {
                        if !self.drag_reorder_active
                            && (my - self.drag_reorder_press_y).abs() >= 6.0 * self.scale
                        {
                            self.drag_reorder_active = true;
                            SetCapture(self.hwnd);
                        }
                        if self.drag_reorder_active {
                            let g = self.geometry(sc_snap.suspended_for_external);
                            let len = self.active_tracks(sc_snap).len();
                            if len > 0 {
                                let rel_y = (my - g.list_top + self.scroll_y).max(0.0);
                                let target = ((rel_y / g.row_h).round() as usize).min(len);
                                self.drag_reorder_target = target;
                            }
                            let _ = from_idx;
                            self.render(sc_snap);
                            return Some(LRESULT(0));
                        }
                    }

                    let hit = self.hit_test(mx, my, sc_snap);
                    if hit != self.hovered_hit {
                        self.hovered_hit = hit;
                        self.render(sc_snap);
                    }
                    Some(LRESULT(0))
                }
                WM_MOUSELEAVE => {
                    self.tracking_leave = false;
                    if !self.drag_reorder_active {
                        self.hovered_hit = FlyoutHit::None;
                        self.pressed_hit = FlyoutHit::None;
                        self.drag_reorder_from = None;
                        self.render(sc_snap);
                    }
                    Some(LRESULT(0))
                }
                WM_CAPTURECHANGED => {
                    self.drag_reorder_from = None;
                    self.drag_reorder_active = false;
                    Some(LRESULT(0))
                }
                WM_SETCURSOR => {
                    let cur = if self.drag_reorder_active {
                        self.cursor_sizens
                    } else {
                        match self.hovered_hit {
                            FlyoutHit::SearchBox => self.cursor_ibeam,
                            FlyoutHit::None => self.cursor_arrow,
                            _ => self.cursor_hand,
                        }
                    };
                    SetCursor(cur);
                    Some(LRESULT(1))
                }
                WM_LBUTTONDOWN => {
                    let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                    let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let hit = self.hit_test(mx, my, sc_snap);
                    self.pressed_hit = hit;
                    if self.tab == FlyoutTab::Playlists {
                        if let FlyoutHit::RowPlay(idx) = hit {
                            self.drag_reorder_from = Some(idx);
                            self.drag_reorder_press_y = my;
                            self.drag_reorder_active = false;
                            self.drag_reorder_target = idx;
                        }
                    }
                    Some(LRESULT(0))
                }
                WM_LBUTTONUP => {
                    if self.drag_reorder_active {
                        let from = self.drag_reorder_from.take();
                        self.drag_reorder_active = false;
                        self.pressed_hit = FlyoutHit::None;
                        let _ = ReleaseCapture();

                        if let Some(from_idx) = from {
                            let len = self.active_tracks(sc_snap).len();
                            if len > 1 {
                                let mut to_idx = self.drag_reorder_target;
                                if to_idx > from_idx {
                                    to_idx = to_idx.saturating_sub(1);
                                }
                                to_idx = to_idx.min(len - 1);
                                if to_idx != from_idx {
                                    sc_ctl.send(ScCommand::MovePlaylistTrack { from_idx, to_idx });
                                }
                            }
                        }
                        self.render(sc_snap);
                        return Some(LRESULT(0));
                    }
                    self.drag_reorder_from = None;

                    let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                    let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let rel_hit = self.hit_test(mx, my, sc_snap);
                    let pressed = self.pressed_hit;
                    self.pressed_hit = FlyoutHit::None;

                    if rel_hit == pressed {
                        match rel_hit {
                            FlyoutHit::TabDiscover => {
                                if self.tab != FlyoutTab::Discover {
                                    self.tab = FlyoutTab::Discover;
                                    self.scroll_y = 0.0;
                                    self.render(sc_snap);
                                }
                            }
                            FlyoutHit::TabFavorites => {
                                if self.tab != FlyoutTab::Favorites {
                                    self.tab = FlyoutTab::Favorites;
                                    self.scroll_y = 0.0;
                                    self.render(sc_snap);
                                }
                            }
                            FlyoutHit::TabPlaylists => {
                                if self.tab != FlyoutTab::Playlists {
                                    self.tab = FlyoutTab::Playlists;
                                    self.scroll_y = 0.0;
                                    self.render(sc_snap);
                                }
                            }
                            FlyoutHit::BtnResumeSuspended => {
                                on_start_sc_playback();
                                sc_ctl.send(ScCommand::ResumeFromSuspend);
                            }
                            FlyoutHit::SearchClear => {
                                self.query_input.clear();
                                self.scroll_y = 0.0;
                                let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID);
                                sc_ctl.send(ScCommand::RefreshDiscover {
                                    mood_idx: sc_snap.discover_mood_idx,
                                });
                                self.render(sc_snap);
                            }
                            FlyoutHit::BtnRefreshDiscover => {
                                self.query_input.clear();
                                self.scroll_y = 0.0;
                                let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID);
                                sc_ctl.send(ScCommand::RefreshDiscover {
                                    mood_idx: sc_snap.discover_mood_idx,
                                });
                            }
                            FlyoutHit::MoodChip(idx) => {
                                self.query_input.clear();
                                self.scroll_y = 0.0;
                                let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID);
                                sc_ctl.send(ScCommand::RefreshDiscover { mood_idx: idx });
                            }
                            FlyoutHit::BtnPlayAll => {
                                let src = match self.tab {
                                    FlyoutTab::Playlists => {
                                        ScQueueSource::Playlist(sc_snap.active_playlist_idx)
                                    }
                                    FlyoutTab::Favorites => ScQueueSource::Favorites,
                                    FlyoutTab::Discover => ScQueueSource::Search,
                                };
                                on_start_sc_playback();
                                sc_ctl.send(ScCommand::PlayAllFromSource(src));
                            }
                            FlyoutHit::BtnToggleShuffle => {
                                let next_shuf = !sc_snap.shuffle_enabled;
                                on_shuffle_toggled(next_shuf);
                                sc_ctl.send(ScCommand::ToggleShuffle);
                            }
                            FlyoutHit::BtnSwitchPlaylist => {
                                if sc_snap.playlists.len() > 1 {
                                    let next_idx =
                                        (sc_snap.active_playlist_idx + 1) % sc_snap.playlists.len();
                                    self.scroll_y = 0.0;
                                    sc_ctl.send(ScCommand::SelectPlaylist(next_idx));
                                }
                            }
                            FlyoutHit::BtnNewPlaylist => {
                                self.scroll_y = 0.0;
                                sc_ctl.send(ScCommand::CreateNewPlaylist);
                            }
                            FlyoutHit::BtnSyncFromFavs => {
                                sc_ctl.send(ScCommand::ImportFavoritesToActivePlaylist);
                                if self.tab == FlyoutTab::Favorites {
                                    self.tab = FlyoutTab::Playlists;
                                    self.scroll_y = 0.0;
                                }
                            }
                            FlyoutHit::RowPlay(idx) => {
                                let tracks = self.active_tracks(sc_snap);
                                if let Some(track) = tracks.get(idx).cloned() {
                                    let q_src = match self.tab {
                                        FlyoutTab::Discover => ScQueueSource::Search,
                                        FlyoutTab::Favorites => ScQueueSource::Favorites,
                                        FlyoutTab::Playlists => {
                                            ScQueueSource::Playlist(sc_snap.active_playlist_idx)
                                        }
                                    };
                                    on_start_sc_playback();
                                    sc_ctl.send(ScCommand::PlayTrack {
                                        track,
                                        source: q_src,
                                    });
                                }
                            }
                            FlyoutHit::RowAddPlaylist(idx) => {
                                let tracks = self.active_tracks(sc_snap);
                                if let Some(track) = tracks.get(idx).cloned() {
                                    sc_ctl.send(ScCommand::AddTrackToActivePlaylist(track));
                                }
                            }
                            FlyoutHit::RowHeart(idx) => {
                                let tracks = self.active_tracks(sc_snap);
                                if let Some(track) = tracks.get(idx).cloned() {
                                    sc_ctl.send(ScCommand::ToggleFavoriteTrack(track));
                                }
                            }
                            FlyoutHit::RowMoveUp(idx) => {
                                if idx > 0 {
                                    sc_ctl.send(ScCommand::MovePlaylistTrack {
                                        from_idx: idx,
                                        to_idx: idx - 1,
                                    });
                                }
                            }
                            FlyoutHit::RowMoveDown(idx) => {
                                let len = self.active_tracks(sc_snap).len();
                                if idx + 1 < len {
                                    sc_ctl.send(ScCommand::MovePlaylistTrack {
                                        from_idx: idx,
                                        to_idx: idx + 1,
                                    });
                                }
                            }
                            FlyoutHit::RowRemovePlaylist(idx) => {
                                sc_ctl.send(ScCommand::RemoveTrackFromActivePlaylist(idx));
                            }
                            _ => {}
                        }
                    }
                    Some(LRESULT(0))
                }
                WM_MOUSEWHEEL => {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let steps = delta / (WHEEL_DELTA as f32);
                    self.scroll_y -= steps * 46.0 * self.scale;
                    self.clamp_scroll(sc_snap);
                    self.render(sc_snap);
                    Some(LRESULT(0))
                }
                WM_KEYDOWN => {
                    let vk = wparam.0 as u32;
                    if vk == 0x1B {
                        self.hide();
                        return Some(LRESULT(0));
                    }
                    None
                }
                WM_CHAR => {
                    let unit = (wparam.0 & 0xFFFF) as u16;
                    if self.tab != FlyoutTab::Discover && unit >= 0x20 {
                        self.tab = FlyoutTab::Discover;
                        self.scroll_y = 0.0;
                    }

                    match unit {
                        0x08 => {
                            self.pending_high_surrogate = None;
                            self.query_input.pop();
                            self.caret_visible = true;
                            let _ = SetTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID, 450, None);
                            self.render(sc_snap);
                        }
                        0x7F => {
                            self.pending_high_surrogate = None;
                            let trimmed = self.query_input.trim_end();
                            if let Some(pos) = trimmed.rfind(' ') {
                                self.query_input.truncate(pos + 1);
                            } else {
                                self.query_input.clear();
                            }
                            let _ = SetTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID, 450, None);
                            self.render(sc_snap);
                        }
                        0x0D => {
                            let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID);
                            self.scroll_y = 0.0;
                            sc_ctl.send(ScCommand::Search(self.query_input.clone()));
                        }
                        0x16 => {
                            if let Some(pasted) = read_clipboard_unicode(self.hwnd) {
                                let clean: String = pasted
                                    .chars()
                                    .filter(|&c| c != '\r' && c != '\n' && c != '\t')
                                    .take(100)
                                    .collect();
                                if !clean.is_empty() {
                                    self.query_input.push_str(&clean);
                                    self.scroll_y = 0.0;
                                    let _ = KillTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID);
                                    sc_ctl.send(ScCommand::Search(self.query_input.clone()));
                                    self.render(sc_snap);
                                }
                            }
                        }
                        0x1B => {
                            self.hide();
                        }
                        u if (0xD800..=0xDBFF).contains(&u) => {
                            self.pending_high_surrogate = Some(u);
                        }
                        u if (0xDC00..=0xDFFF).contains(&u) => {
                            if let Some(hi) = self.pending_high_surrogate.take() {
                                let cp =
                                    0x10000 + (((hi as u32 - 0xD800) << 10) | (u as u32 - 0xDC00));
                                if let Some(ch) = char::from_u32(cp) {
                                    self.query_input.push(ch);
                                    let _ =
                                        SetTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID, 450, None);
                                    self.render(sc_snap);
                                }
                            }
                        }
                        u if u >= 0x20 => {
                            self.pending_high_surrogate = None;
                            if let Some(ch) = char::from_u32(u as u32) {
                                if self.query_input.chars().count() < 100 {
                                    self.query_input.push(ch);
                                    self.caret_visible = true;
                                    let _ =
                                        SetTimer(self.hwnd, TIMER_DEBOUNCE_SEARCH_ID, 450, None);
                                    self.render(sc_snap);
                                }
                            }
                        }
                        _ => {}
                    }
                    Some(LRESULT(0))
                }
                _ => None,
            }
        }
    }
}

struct FlyoutGeom {
    w: f32,
    h: f32,
    s: f32,
    pad: f32,
    tab_disc: D2D_RECT_F,
    tab_fav: D2D_RECT_F,
    tab_pl: D2D_RECT_F,
    resume_banner: Option<D2D_RECT_F>,
    search_rc: D2D_RECT_F,
    refresh_rc: D2D_RECT_F,
    mood_chips: [D2D_RECT_F; 6],
    btn_pl_select: D2D_RECT_F,
    btn_pl_new: D2D_RECT_F,
    btn_play_all: D2D_RECT_F,
    btn_shuffle: D2D_RECT_F,
    btn_sync_fav: D2D_RECT_F,
    list_top: f32,
    list_bottom: f32,
    row_h: f32,
    footer_top: f32,
}

fn pt_in_rect(x: f32, y: f32, r: &D2D_RECT_F) -> bool {
    r.right > r.left && x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn create_d2d_thumb(rt: &ID2D1HwndRenderTarget, art: &AlbumArtData) -> Option<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: art.width,
                height: art.height,
            },
            Some(art.pbgra.as_ptr() as *const c_void),
            art.width * 4,
            &props,
        )
        .ok()
    }
}

fn format_duration_ms(ms: u64) -> String {
    let total_sec = ms / 1000;
    let mins = total_sec / 60;
    let secs = total_sec % 60;
    if mins >= 60 {
        format!("{}:{:02}:{:02}", mins / 60, mins % 60, secs)
    } else {
        format!("{:02}:{:02}", mins, secs)
    }
}

fn format_compact_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

unsafe fn read_clipboard_unicode(owner: HWND) -> Option<String> {
    if OpenClipboard(owner).is_err() {
        return None;
    }
    let mut result = None;
    if let Ok(handle) = GetClipboardData(CF_UNICODETEXT_VAL) {
        let ptr = GlobalLock(windows::Win32::Foundation::HGLOBAL(handle.0)) as *const u16;
        if !ptr.is_null() {
            let mut len = 0usize;
            while len < 512 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            result = Some(String::from_utf16_lossy(slice));
            let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(handle.0));
        }
    }
    let _ = CloseClipboard();
    result
}
