use std::ffi::c_void;

use windows::core::{w, Interface};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1DeviceContext, ID2D1Factory,
    ID2D1LinearGradientBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_BRUSH_PROPERTIES, D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::config::{ColorTheme, VisualizerMode};
use crate::i18n::{tr, Language};
use crate::media::{AlbumArtData, MediaSnapshot};
use crate::visualizer::{AudioVisSnapshot, NUM_BARS, WAVE_POINTS};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HitZone {
    None,
    DragGrip,
    Cover,
    Prev,
    PlayPause,
    Next,
    Heart,
    SeekBar(f64),
    Body,
}

#[derive(Debug, Clone, Copy)]
pub struct BarLayout {
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub card_rect: D2D_RECT_F,
    pub card_radius: f32,
    pub grip_x: f32,
    pub grip_cy: f32,
    pub grip_half_h: f32,
    pub cover_rect: D2D_RECT_F,
    pub cover_cx: f32,
    pub cover_cy: f32,
    pub cover_half: f32,
    pub show_text: bool,
    pub text_left: f32,
    pub text_right: f32,
    pub show_prev: bool,
    pub prev_cx: f32,
    pub play_pill: D2D_RECT_F,
    pub play_cx: f32,
    pub next_cx: f32,
    pub show_heart: bool,
    pub heart_cx: f32,
    pub btn_cy: f32,
    pub btn_hit_r: f32,
    pub vis_left: f32,
    pub vis_right: f32,
    pub seek_left: f32,
    pub seek_right: f32,
    pub seek_y: f32,
}

impl BarLayout {
    pub fn compute(width: i32, height: i32, scale: f32) -> Self {
        let w = width.max(100) as f32;
        let h = height.max(26) as f32;
        let pad = (1.0 * scale).round().max(1.0);

        let card_rect = D2D_RECT_F {
            left: pad,
            top: pad,
            right: w - pad,
            bottom: h - pad,
        };
        let card_h = (card_rect.bottom - card_rect.top).max(20.0);
        let card_radius = (8.0 * scale).min(card_h * 0.35);
        let cy = (card_rect.top + card_rect.bottom) * 0.5;

        // Subtle left vertical drag handle `|` (shown smoothly on hover)
        let grip_x = card_rect.left + 8.5 * scale;
        let grip_cy = cy;
        let grip_half_h = (7.0 * scale).min(card_h * 0.26);

        // Rounded-square cover art (29x29 logical px)
        let cover_size = (card_h - 8.0 * scale).clamp(22.0 * scale, 30.0 * scale);
        let cover_half = cover_size * 0.5;
        let cover_left = card_rect.left + 17.5 * scale;
        let cover_cx = cover_left + cover_half;
        let cover_cy = cy;
        let cover_rect = D2D_RECT_F {
            left: cover_cx - cover_half,
            top: cover_cy - cover_half,
            right: cover_cx + cover_half,
            bottom: cover_cy + cover_half,
        };

        // Clean symmetrical right side: Prev (`|◀`), Play/Pause pill, Next (`▶|`), Heart (`♡`/`♥`)
        let pill_w = 42.0 * scale;
        let pill_h = (26.0 * scale).min(card_h - 8.0 * scale);
        let btn_hit_r = 11.5 * scale;

        let show_heart = w >= 210.0 * scale;
        let right_pad = 12.0 * scale;
        let heart_cx = card_rect.right - right_pad - 6.5 * scale;
        let next_cx = if show_heart {
            heart_cx - 23.0 * scale
        } else {
            card_rect.right - right_pad - 6.0 * scale
        };
        let play_right = next_cx - 15.0 * scale;
        let play_left = play_right - pill_w;
        let play_cx = (play_left + play_right) * 0.5;
        let play_pill = D2D_RECT_F {
            left: play_left,
            top: cy - pill_h * 0.5,
            right: play_right,
            bottom: cy + pill_h * 0.5,
        };

        let show_prev = w >= 185.0 * scale;
        let prev_cx = if show_prev {
            play_left - 15.0 * scale
        } else {
            play_cx
        };

        let controls_left = if show_prev {
            prev_cx - btn_hit_r
        } else {
            play_left - 4.0 * scale
        };

        let text_left = cover_rect.right + 9.5 * scale;
        let text_right = controls_left - 8.0 * scale;
        let show_text = (text_right - text_left) >= 42.0 * scale;

        let vis_left = text_left;
        let vis_right = card_rect.right - 9.0 * scale;

        let seek_left = text_left;
        let seek_right = card_rect.right - 9.0 * scale;
        let seek_y = card_rect.bottom - 1.5 * scale;

        Self {
            width,
            height,
            scale,
            card_rect,
            card_radius,
            grip_x,
            grip_cy,
            grip_half_h,
            cover_rect,
            cover_cx,
            cover_cy,
            cover_half,
            show_text,
            text_left,
            text_right,
            show_prev,
            prev_cx,
            play_pill,
            play_cx,
            next_cx,
            show_heart,
            heart_cx,
            btn_cy: cy,
            btn_hit_r,
            vis_left,
            vis_right,
            seek_left,
            seek_right,
            seek_y,
        }
    }

    pub fn hit_test(&self, x: f32, y: f32, can_seek: bool, bar_hovered: bool) -> HitZone {
        if x < self.card_rect.left
            || x > self.card_rect.right
            || y < self.card_rect.top
            || y > self.card_rect.bottom
        {
            return HitZone::None;
        }

        // 1. Left vertical drag grip `|`
        if x <= self.cover_rect.left - 2.0 * self.scale {
            return HitZone::DragGrip;
        }

        // 2. Album cover art
        if x >= self.cover_rect.left - 1.5 * self.scale
            && x <= self.cover_rect.right + 1.5 * self.scale
            && y >= self.cover_rect.top - 1.5 * self.scale
            && y <= self.cover_rect.bottom + 1.5 * self.scale
        {
            return HitZone::Cover;
        }

        // 3. Transport buttons
        if self.show_prev
            && ((x - self.prev_cx).powi(2) + (y - self.btn_cy).powi(2)).sqrt() <= self.btn_hit_r
        {
            return HitZone::Prev;
        }
        if x >= self.play_pill.left - 2.0 * self.scale
            && x <= self.play_pill.right + 2.0 * self.scale
            && y >= self.play_pill.top - 2.0 * self.scale
            && y <= self.play_pill.bottom + 2.0 * self.scale
        {
            return HitZone::PlayPause;
        }
        if ((x - self.next_cx).powi(2) + (y - self.btn_cy).powi(2)).sqrt() <= self.btn_hit_r {
            return HitZone::Next;
        }
        if self.show_heart
            && ((x - self.heart_cx).powi(2) + (y - self.btn_cy).powi(2)).sqrt() <= self.btn_hit_r
        {
            return HitZone::Heart;
        }

        // 4. Bottom seek strip when hovered
        if bar_hovered
            && can_seek
            && self.seek_right > self.seek_left + 20.0
            && x >= self.seek_left
            && x <= self.seek_right
            && y >= self.card_rect.bottom - 4.8 * self.scale
        {
            let ratio = ((x - self.seek_left) / (self.seek_right - self.seek_left)).clamp(0.0, 1.0);
            return HitZone::SeekBar(ratio as f64);
        }

        HitZone::Body
    }
}

pub struct OutgoingTabView<'a> {
    pub top_text: &'a str,
    pub title: &'a str,
    pub album_art: Option<&'a AlbumArtData>,
    /// Normalized 0.0 ..= 1.0 left-to-right transition progress
    pub progress: f32,
}

pub struct RenderState<'a> {
    pub media: &'a MediaSnapshot,
    pub vis: &'a AudioVisSnapshot,
    pub visualizer_mode: VisualizerMode,
    pub color_theme: ColorTheme,
    pub bass_cover_pulse: bool,
    pub ambient_edge_glow: bool,
    pub vinyl_style: bool,
    pub disc_angle_rad: f32,
    pub title_scroll_px: f32,
    pub title_text_width: f32,
    pub current_accent: (f32, f32, f32),
    pub light_taskbar: bool,
    pub hovered: HitZone,
    pub pressed: HitZone,
    pub is_liked: bool,
    pub heart_pop: f32,
    /// Active dual-layer left-to-right tab switch transition
    pub tab_transition: Option<OutgoingTabView<'a>>,
    /// True when SoundCloud is held in background tab waiting to auto-resume
    pub has_suspended_sc_tab: bool,
    /// Smooth 0.0 ..= 1.0 hover transition
    pub hover_t: f32,
    pub is_dragging: bool,
    pub lang: Language,
    pub volume_toast: Option<(f32, bool, f32)>,
    pub status_toast: Option<&'a str>,
}

struct DibSurface {
    mem_dc: HDC,
    dib_bmp: HBITMAP,
    old_bmp: HGDIOBJ,
    w: i32,
    h: i32,
}

impl DibSurface {
    fn new() -> Self {
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        Self {
            mem_dc,
            dib_bmp: HBITMAP::default(),
            old_bmp: HGDIOBJ::default(),
            w: 0,
            h: 0,
        }
    }

    fn ensure(&mut self, w: i32, h: i32) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        if self.w == w && self.h == h && !self.dib_bmp.is_invalid() {
            return true;
        }
        unsafe {
            if !self.dib_bmp.is_invalid() {
                if !self.old_bmp.is_invalid() {
                    SelectObject(self.mem_dc, self.old_bmp);
                }
                let _ = DeleteObject(self.dib_bmp);
                self.dib_bmp = HBITMAP::default();
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(hbmp) = CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                return false;
            };
            if hbmp.is_invalid() || bits.is_null() {
                return false;
            }
            self.old_bmp = SelectObject(self.mem_dc, hbmp);
            self.dib_bmp = hbmp;
            self.w = w;
            self.h = h;
            true
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.dib_bmp.is_invalid() {
                if !self.old_bmp.is_invalid() {
                    SelectObject(self.mem_dc, self.old_bmp);
                }
                let _ = DeleteObject(self.dib_bmp);
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

pub struct SodaRenderer {
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    dc_rt: ID2D1DCRenderTarget,
    d2d_ctx: Option<ID2D1DeviceContext>,
    round_stroke: ID2D1StrokeStyle,
    dashed_stroke: ID2D1StrokeStyle,

    main_surface: DibSurface,
    preview_surface: DibSurface,

    fmt_scale: f32,
    top_sub_fmt: Option<IDWriteTextFormat>,
    bot_bold_fmt: Option<IDWriteTextFormat>,
    drop_hint_fmt: Option<IDWriteTextFormat>,

    cached_art_id: u64,
    cached_art_bmp: Option<ID2D1Bitmap>,
    cached_prev_art_id: u64,
    cached_prev_art_bmp: Option<ID2D1Bitmap>,

    last_measured_title: String,
    last_measured_scale: f32,
    last_measured_width: f32,
}

impl SodaRenderer {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite_factory: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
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
            let dc_rt = d2d_factory.CreateDCRenderTarget(&rt_props)?;
            // Cast to D2D 1.1 DeviceContext so multi-color Windows 11 COLRv1 emojis render natively!
            let d2d_ctx = dc_rt.cast::<ID2D1DeviceContext>().ok();

            let round_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 2.0,
                ..Default::default()
            };
            let round_stroke = d2d_factory.CreateStrokeStyle(&round_props, None)?;

            let dash_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_FLAT,
                endCap: D2D1_CAP_STYLE_FLAT,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 2.0,
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                dashOffset: 0.0,
            };
            let dashes = [4.5f32, 3.2f32];
            let dashed_stroke = d2d_factory.CreateStrokeStyle(&dash_props, Some(&dashes))?;

            Ok(Self {
                d2d_factory,
                dwrite_factory,
                dc_rt,
                d2d_ctx,
                round_stroke,
                dashed_stroke,
                main_surface: DibSurface::new(),
                preview_surface: DibSurface::new(),
                fmt_scale: 0.0,
                top_sub_fmt: None,
                bot_bold_fmt: None,
                drop_hint_fmt: None,
                cached_art_id: 0,
                cached_art_bmp: None,
                cached_prev_art_id: 0,
                cached_prev_art_bmp: None,
                last_measured_title: String::new(),
                last_measured_scale: 0.0,
                last_measured_width: 0.0,
            })
        }
    }

    fn ensure_fonts(&mut self, scale: f32) {
        if (self.fmt_scale - scale).abs() < 0.01
            && self.top_sub_fmt.is_some()
            && self.bot_bold_fmt.is_some()
            && self.drop_hint_fmt.is_some()
        {
            return;
        }
        unsafe {
            let sub_size = (10.2 * scale).max(8.8);
            let bold_size = (12.4 * scale).max(10.5);
            let hint_size = (11.5 * scale).max(10.0);

            let sf = self
                .dwrite_factory
                .CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    sub_size,
                    w!("vi-VN"),
                )
                .or_else(|_| {
                    self.dwrite_factory.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        sub_size,
                        w!("vi-VN"),
                    )
                });

            let bf = self
                .dwrite_factory
                .CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    bold_size,
                    w!("vi-VN"),
                )
                .or_else(|_| {
                    self.dwrite_factory.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        DWRITE_FONT_WEIGHT_BOLD,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        bold_size,
                        w!("vi-VN"),
                    )
                });

            let hf = self.dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                hint_size,
                w!("vi-VN"),
            );

            if let Ok(s) = sf {
                let _ = s.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = s.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = s.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                self.top_sub_fmt = Some(s);
            }
            if let Ok(b) = bf {
                let _ = b.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = b.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = b.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                self.bot_bold_fmt = Some(b);
            }
            if let Ok(h) = hf {
                let _ = h.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = h.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = h.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                self.drop_hint_fmt = Some(h);
            }
            self.fmt_scale = scale;
        }
    }

    pub fn measure_title_width(&mut self, text: &str, scale: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        if self.last_measured_title == text && (self.last_measured_scale - scale).abs() < 0.01 {
            return self.last_measured_width;
        }
        self.ensure_fonts(scale);
        let Some(ref fmt) = self.bot_bold_fmt else {
            return 0.0;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        let w = unsafe {
            self.dwrite_factory
                .CreateTextLayout(&wide, fmt, 4096.0, 64.0)
                .and_then(|layout| {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    layout.GetMetrics(&mut m)?;
                    Ok(m.widthIncludingTrailingWhitespace)
                })
                .unwrap_or(0.0)
        };
        self.last_measured_title = text.to_string();
        self.last_measured_scale = scale;
        self.last_measured_width = w;
        w
    }

    fn sync_album_bitmap(&mut self, art: Option<&AlbumArtData>) {
        Self::sync_bitmap_slot(
            &self.dc_rt,
            art,
            &mut self.cached_art_id,
            &mut self.cached_art_bmp,
        );
    }

    fn sync_prev_album_bitmap(&mut self, art: Option<&AlbumArtData>) {
        Self::sync_bitmap_slot(
            &self.dc_rt,
            art,
            &mut self.cached_prev_art_id,
            &mut self.cached_prev_art_bmp,
        );
    }

    fn sync_bitmap_slot(
        dc_rt: &ID2D1DCRenderTarget,
        art: Option<&AlbumArtData>,
        slot_id: &mut u64,
        slot_bmp: &mut Option<ID2D1Bitmap>,
    ) {
        let Some(art) = art else {
            *slot_id = 0;
            *slot_bmp = None;
            return;
        };
        if *slot_id == art.id && slot_bmp.is_some() {
            return;
        }

        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };

        unsafe {
            if let Ok(bmp) = dc_rt.CreateBitmap(
                D2D_SIZE_U {
                    width: art.width,
                    height: art.height,
                },
                Some(art.pbgra.as_ptr() as *const c_void),
                art.width * 4,
                &props,
            ) {
                *slot_id = art.id;
                *slot_bmp = Some(bmp);
            }
        }
    }

    unsafe fn draw_rich_text(
        &self,
        wide: &[u16],
        fmt: &IDWriteTextFormat,
        rect: &D2D_RECT_F,
        brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    ) {
        // Use D2D1_DRAW_TEXT_OPTIONS_NONE on ID2D1DCRenderTarget so Segoe UI Emoji renders crisp
        // monochrome vector outlines matching the text brush instead of leaving blank COLRv1 gaps!
        let _ = &self.d2d_ctx;
        self.dc_rt.DrawText(
            wide,
            fmt,
            rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    pub fn render_and_present(
        &mut self,
        hwnd: HWND,
        win_pos: POINT,
        layout: &BarLayout,
        state: &RenderState<'_>,
    ) -> bool {
        if !self.main_surface.ensure(layout.width, layout.height) {
            return false;
        }
        self.ensure_fonts(layout.scale);

        let bind_rc = RECT {
            left: 0,
            top: 0,
            right: layout.width,
            bottom: layout.height,
        };

        unsafe {
            if self.dc_rt.BindDC(self.main_surface.mem_dc, &bind_rc).is_err() {
                return false;
            }
            self.sync_album_bitmap(state.media.album_art.as_ref());
            self.sync_prev_album_bitmap(
                state
                    .tab_transition
                    .as_ref()
                    .and_then(|tr| tr.album_art),
            );

            self.dc_rt.BeginDraw();
            self.dc_rt
                .SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.dc_rt
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.dc_rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

            // 1. Ultra-light glass hover background + left-to-right shimmer wave during tab switch
            self.draw_card_background(layout, state);
            self.draw_tab_sweep_shimmer(layout, state);

            // 2. Real-time Audio Visualizer & Ambient Edge Glow running directly on the Taskbar
            self.draw_visualizer_layer(layout, state);
            self.draw_ambient_bottom_line(layout, state);

            // 3. Album Art (with dual-layer left-to-right tab transition, Bass Pulse & Vinyl Spin)
            self.draw_cover_art(layout, state);

            // 4. Crisp 2-line Typography (with dual-layer left-to-right cascade & Karaoke Wipe)
            if layout.show_text {
                self.draw_two_line_texts(layout, state);
            }

            // 5. Sleek Transport Buttons + Subtle Drag Grip on Hover
            self.draw_transport_controls(layout, state);
            self.draw_hover_grip_and_seek(layout, state);

            if self.dc_rt.EndDraw(None, None).is_err() {
                self.cached_art_id = 0;
                self.cached_art_bmp = None;
                self.cached_prev_art_id = 0;
                self.cached_prev_art_bmp = None;
                return false;
            }

            present_layered_dib(
                hwnd,
                win_pos,
                layout.width,
                layout.height,
                self.main_surface.mem_dc,
            )
        }
    }

    pub fn render_drop_zone_preview(
        &mut self,
        preview_hwnd: HWND,
        pos: POINT,
        width: i32,
        height: i32,
        scale: f32,
        is_active_target: bool,
        lang: Language,
    ) -> bool {
        if !self.preview_surface.ensure(width, height) {
            return false;
        }
        self.ensure_fonts(scale);

        let bind_rc = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };

        unsafe {
            if self
                .dc_rt
                .BindDC(self.preview_surface.mem_dc, &bind_rc)
                .is_err()
            {
                return false;
            }

            self.dc_rt.BeginDraw();
            self.dc_rt
                .SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.dc_rt
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.dc_rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

            let inset = (1.5 * scale).max(1.0);
            let rect = D2D_RECT_F {
                left: inset,
                top: inset,
                right: width as f32 - inset,
                bottom: height as f32 - inset,
            };
            let radius = (8.0 * scale).min((rect.bottom - rect.top) * 0.35);
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };

            let fill_alpha = if is_active_target { 0.09 } else { 0.035 };
            let border_alpha = if is_active_target { 0.62 } else { 0.30 };
            let text_alpha = if is_active_target { 0.86 } else { 0.52 };

            if let Ok(fb) = self
                .dc_rt
                .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, fill_alpha), None)
            {
                self.dc_rt.FillRoundedRectangle(&rr, &fb);
            }

            if let Ok(bb) = self
                .dc_rt
                .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, border_alpha), None)
            {
                self.dc_rt.DrawRoundedRectangle(
                    &rr,
                    &bb,
                    (1.15 * scale).max(1.0),
                    Some(&self.dashed_stroke),
                );
            }

            if let Some(ref fmt) = self.drop_hint_fmt {
                if let Ok(tb) = self
                    .dc_rt
                    .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, text_alpha), None)
                {
                    let hint = tr(lang).drop_to_pin;
                    let wide: Vec<u16> = hint.encode_utf16().collect();
                    self.dc_rt.DrawText(
                        &wide,
                        fmt,
                        &rect,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            if self.dc_rt.EndDraw(None, None).is_err() {
                return false;
            }

            present_layered_dib(
                preview_hwnd,
                pos,
                width,
                height,
                self.preview_surface.mem_dc,
            )
        }
    }

    /// Feather-light translucent glass background:
    /// - Idle: alpha = 0.012 (visually 100% transparent, preserves mouse hover/wheel/right-click!)
    /// - Hover: subtle 6.5% native Windows 11 frosted glass highlight (NEVER heavy black!)
    unsafe fn draw_card_background(&self, layout: &BarLayout, state: &RenderState<'_>) {
        let rr = D2D1_ROUNDED_RECT {
            rect: layout.card_rect,
            radiusX: layout.card_radius,
            radiusY: layout.card_radius,
        };

        let ht = if state.is_dragging {
            1.0
        } else {
            state.hover_t.clamp(0.0, 1.0)
        };
        let tab_flash = state
            .tab_transition
            .as_ref()
            .map(|tr| (tr.progress.clamp(0.0, 1.0) * std::f32::consts::PI).sin())
            .unwrap_or(0.0);

        if ht <= 0.01 && tab_flash <= 0.02 {
            if let Ok(hit_b) = self
                .dc_rt
                .CreateSolidColorBrush(&rgba(0.0, 0.0, 0.0, 0.012), None)
            {
                self.dc_rt.FillRoundedRectangle(&rr, &hit_b);
            }
            return;
        }

        let (c1, _) = state.color_theme.palette_pair(state.current_accent);

        let fill_col = if state.is_dragging {
            if state.light_taskbar {
                rgba(0.88, 0.90, 0.94, 0.24)
            } else {
                rgba(1.0, 1.0, 1.0, 0.11)
            }
        } else if state.light_taskbar {
            rgba(
                0.0,
                0.0,
                0.0,
                (0.012 + 0.048 * ht + 0.05 * tab_flash).clamp(0.012, 0.14),
            )
        } else {
            rgba(
                (0.82 + c1.0 * 0.18).min(1.0),
                (0.84 + c1.1 * 0.16).min(1.0),
                (0.88 + c1.2 * 0.12).min(1.0),
                (0.012 + 0.058 * ht + 0.065 * tab_flash).clamp(0.012, 0.14),
            )
        };

        if let Ok(fb) = self.dc_rt.CreateSolidColorBrush(&fill_col, None) {
            self.dc_rt.FillRoundedRectangle(&rr, &fb);
        }

        let border_a = if state.is_dragging {
            0.22
        } else {
            (0.10 * ht + 0.34 * tab_flash).min(0.42)
        };
        let border_col = if tab_flash > 0.05 {
            rgba(
                (c1.0 * 0.6 + 0.4).min(1.0),
                (c1.1 * 0.6 + 0.4).min(1.0),
                (c1.2 * 0.6 + 0.4).min(1.0),
                border_a,
            )
        } else if state.light_taskbar {
            rgba(0.0, 0.0, 0.0, border_a * 0.8)
        } else {
            rgba(1.0, 1.0, 1.0, border_a)
        };
        if let Ok(bb) = self.dc_rt.CreateSolidColorBrush(&border_col, None) {
            self.dc_rt
                .DrawRoundedRectangle(&rr, &bb, (0.95 * layout.scale).max(0.85), None);
        }
    }

    /// Velvety translucent light ribbon sweeping strictly from Left to Right across the capsule during tab handoff
    unsafe fn draw_tab_sweep_shimmer(&self, layout: &BarLayout, state: &RenderState<'_>) {
        let Some(ref tr) = state.tab_transition else {
            return;
        };
        let p = tr.progress.clamp(0.0, 1.0);
        if p <= 0.005 || p >= 0.995 {
            return;
        }

        let s = layout.scale;
        let ease = ease_out_quart(p);
        let bell = (p * std::f32::consts::PI).sin();
        let (c1, c2) = state.color_theme.palette_pair(state.current_accent);

        let left = layout.card_rect.left;
        let right = layout.card_rect.right;
        let span = (right - left).max(40.0);
        let band_half = 58.0 * s;
        let cx = (left - band_half * 0.7) + (span + band_half * 1.4) * ease;

        let peak_a = (0.135 * bell).clamp(0.0, 0.16);
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(c1.0, c1.1, c1.2, 0.0),
            },
            D2D1_GRADIENT_STOP {
                position: 0.45,
                color: rgba(
                    (c1.0 * 0.65 + 0.35).min(1.0),
                    (c1.1 * 0.65 + 0.35).min(1.0),
                    (c1.2 * 0.65 + 0.35).min(1.0),
                    peak_a,
                ),
            },
            D2D1_GRADIENT_STOP {
                position: 0.62,
                color: rgba(
                    (c2.0 * 0.55 + 0.45).min(1.0),
                    (c2.1 * 0.55 + 0.45).min(1.0),
                    (c2.2 * 0.55 + 0.45).min(1.0),
                    peak_a * 0.85,
                ),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(c2.0, c2.1, c2.2, 0.0),
            },
        ];

        if let Ok(sc) =
            self.dc_rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: cx - band_half,
                    y: layout.card_rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: cx + band_half,
                    y: layout.card_rect.bottom,
                },
            };
            if let Ok(gb) = self.dc_rt.CreateLinearGradientBrush(&gp, None, &sc) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: layout.card_rect,
                    radiusX: layout.card_radius,
                    radiusY: layout.card_radius,
                };
                self.dc_rt.FillRoundedRectangle(&rr, &gb);
            }
        }
    }

    unsafe fn make_vis_gradient(
        &self,
        x0: f32,
        x1: f32,
        c1: (f32, f32, f32),
        c2: (f32, f32, f32),
        alpha: f32,
    ) -> Option<ID2D1LinearGradientBrush> {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(c1.0, c1.1, c1.2, alpha),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(c2.0, c2.1, c2.2, alpha),
            },
        ];
        let sc = self
            .dc_rt
            .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .ok()?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: D2D_POINT_2F { x: x0, y: 0.0 },
            endPoint: D2D_POINT_2F { x: x1, y: 0.0 },
        };
        self.dc_rt
            .CreateLinearGradientBrush(&props, None, &sc)
            .ok()
    }

    /// Renders the 5 selectable real-time WASAPI audio visualizers seamlessly inside the bar
    unsafe fn draw_visualizer_layer(&self, layout: &BarLayout, state: &RenderState<'_>) {
        if state.visualizer_mode == VisualizerMode::Off || !state.vis.has_signal {
            return;
        }
        if layout.vis_right <= layout.vis_left + 30.0 {
            return;
        }

        let (c1, c2) = state.color_theme.palette_pair(state.current_accent);
        let vis_clip = D2D_RECT_F {
            left: layout.card_rect.left + 2.0 * layout.scale,
            top: layout.card_rect.top + 2.0 * layout.scale,
            right: layout.card_rect.right - 2.0 * layout.scale,
            bottom: layout.card_rect.bottom - 1.5 * layout.scale,
        };

        self.dc_rt
            .PushAxisAlignedClip(&vis_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        match state.visualizer_mode {
            VisualizerMode::Off => {}
            VisualizerMode::ClassicBars => {
                self.draw_vis_classic_bars(layout, state, c1, c2);
            }
            VisualizerMode::MirrorPulse => {
                self.draw_vis_mirror_pulse(layout, state, c1, c2);
            }
            VisualizerMode::SodaRibbon => {
                self.draw_vis_soda_ribbon(layout, state, c1, c2);
            }
            VisualizerMode::Oscilloscope => {
                self.draw_vis_oscilloscope(layout, state, c1, c2);
            }
            VisualizerMode::SodaBubbles => {
                self.draw_vis_soda_bubbles(layout, state, c1, c2);
            }
        }

        self.dc_rt.PopAxisAlignedClip();
    }

    /// Mode 1: Classic Spectrum Bars with Floating Gravity Peak Caps
    unsafe fn draw_vis_classic_bars(
        &self,
        layout: &BarLayout,
        state: &RenderState<'_>,
        c1: (f32, f32, f32),
        c2: (f32, f32, f32),
    ) {
        let s = layout.scale;
        let x0 = layout.vis_left;
        let x1 = layout.vis_right;
        let span_w = x1 - x0;
        let step = span_w / NUM_BARS as f32;
        let bar_w = (step * 0.58).clamp(1.6 * s, 5.5 * s);
        let base_y = layout.card_rect.bottom - 2.4 * s;
        let max_h = (layout.card_rect.bottom - layout.card_rect.top) * 0.62;

        let Some(bar_brush) = self.make_vis_gradient(x0, x1, c1, c2, 0.36) else {
            return;
        };
        let Some(cap_brush) = self.make_vis_gradient(x0, x1, c1, c2, 0.78) else {
            return;
        };

        for i in 0..NUM_BARS {
            let val = state.vis.bars[i];
            let peak = state.vis.peaks[i];
            let cx = x0 + (i as f32 + 0.5) * step;

            if val > 0.012 {
                let bh = (val * max_h).max(1.5 * s);
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - bar_w * 0.5,
                        top: base_y - bh,
                        right: cx + bar_w * 0.5,
                        bottom: base_y,
                    },
                    radiusX: bar_w * 0.45,
                    radiusY: bar_w * 0.45,
                };
                self.dc_rt.FillRoundedRectangle(&rr, &bar_brush);
            }

            // Floating Peak Cap
            if peak > 0.04 {
                let cap_y = (base_y - peak * max_h - 1.6 * s).max(layout.card_rect.top + 3.0 * s);
                let cap_h = (1.4 * s).max(1.1);
                let cap_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - bar_w * 0.5,
                        top: cap_y - cap_h,
                        right: cx + bar_w * 0.5,
                        bottom: cap_y,
                    },
                    radiusX: cap_h * 0.5,
                    radiusY: cap_h * 0.5,
                };
                self.dc_rt.FillRoundedRectangle(&cap_rr, &cap_brush);
            }
        }
    }

    /// Mode 2: Symmetrical Center-Aligned Soundwave Capsules
    unsafe fn draw_vis_mirror_pulse(
        &self,
        layout: &BarLayout,
        state: &RenderState<'_>,
        c1: (f32, f32, f32),
        c2: (f32, f32, f32),
    ) {
        let s = layout.scale;
        let x0 = layout.vis_left;
        let x1 = layout.vis_right;
        let span_w = x1 - x0;
        let step = span_w / NUM_BARS as f32;
        let pill_w = (step * 0.50).clamp(1.5 * s, 4.4 * s);
        let cy = (layout.card_rect.top + layout.card_rect.bottom) * 0.5;
        let max_half_h = (layout.card_rect.bottom - layout.card_rect.top) * 0.40;

        let Some(glow_b) = self.make_vis_gradient(x0, x1, c1, c2, 0.16) else {
            return;
        };
        let Some(core_b) = self.make_vis_gradient(x0, x1, c1, c2, 0.44) else {
            return;
        };

        for i in 0..NUM_BARS {
            // Re-order bands so strong bass/mid energy sits harmoniously toward the middle-right too
            let band_idx = if i % 2 == 0 {
                i / 2
            } else {
                NUM_BARS - 1 - i / 2
            };
            let val = state.vis.bars[band_idx];
            let hh = (val * max_half_h).max(1.0 * s);
            let cx = x0 + (i as f32 + 0.5) * step;

            // Soft outer aura
            if val > 0.08 {
                let glow_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - pill_w * 0.85,
                        top: cy - hh - 1.5 * s,
                        right: cx + pill_w * 0.85,
                        bottom: cy + hh + 1.5 * s,
                    },
                    radiusX: pill_w * 0.85,
                    radiusY: pill_w * 0.85,
                };
                self.dc_rt.FillRoundedRectangle(&glow_rr, &glow_b);
            }

            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - pill_w * 0.5,
                    top: cy - hh,
                    right: cx + pill_w * 0.5,
                    bottom: cy + hh,
                },
                radiusX: pill_w * 0.5,
                radiusY: pill_w * 0.5,
            };
            self.dc_rt.FillRoundedRectangle(&rr, &core_b);
        }
    }

    /// Mode 3: Dual Layered Fluid Silk Ribbon (`汽水` Soda Liquid Wave)
    unsafe fn draw_vis_soda_ribbon(
        &self,
        layout: &BarLayout,
        state: &RenderState<'_>,
        c1: (f32, f32, f32),
        c2: (f32, f32, f32),
    ) {
        let s = layout.scale;
        let x0 = layout.vis_left;
        let x1 = layout.vis_right;
        let base_y = layout.card_rect.bottom - 1.5 * s;
        let max_amp = (layout.card_rect.bottom - layout.card_rect.top) * 0.56;
        let ph = state.vis.phase_rad;

        const N: usize = 16;
        let mut pts1 = [D2D_POINT_2F::default(); N];
        let mut pts2 = [D2D_POINT_2F::default(); N];

        for i in 0..N {
            let u = i as f32 / (N - 1) as f32;
            let taper = (std::f32::consts::PI * u).sin().powf(0.65);
            let x = x0 + u * (x1 - x0);

            let b1 = ((u * (NUM_BARS - 1) as f32) as usize).min(NUM_BARS - 1);
            let b2 = (((1.0 - u) * (NUM_BARS - 1) as f32) as usize).min(NUM_BARS - 1);

            let wave1 = (u * 7.5 + ph).sin() * 0.22 + 0.78;
            let wave2 = (u * 9.5 - ph * 1.18 + 1.3).sin() * 0.25 + 0.75;

            let h1 = (state.vis.bars[b1] * wave1 * taper * max_amp).max(1.2 * s);
            let h2 = (state.vis.bars[b2] * wave2 * taper * max_amp * 0.84).max(1.0 * s);

            pts1[i] = D2D_POINT_2F {
                x,
                y: base_y - h1,
            };
            pts2[i] = D2D_POINT_2F {
                x,
                y: base_y - h2,
            };
        }

        // Secondary back ribbon
        self.draw_smooth_ribbon(&pts2, base_y, x0, x1, c2, c1, 0.16, 0.50, 1.15 * s);
        // Primary front ribbon
        self.draw_smooth_ribbon(&pts1, base_y, x0, x1, c1, c2, 0.24, 0.74, 1.45 * s);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_smooth_ribbon(
        &self,
        pts: &[D2D_POINT_2F],
        base_y: f32,
        x0: f32,
        x1: f32,
        c1: (f32, f32, f32),
        c2: (f32, f32, f32),
        fill_alpha: f32,
        crest_alpha: f32,
        crest_width: f32,
    ) {
        if pts.len() < 4 {
            return;
        }
        let beziers = catmull_rom_to_beziers(pts);

        // 1. Soft translucent filled wave body
        if let Some(fill_b) = self.make_vis_gradient(x0, x1, c1, c2, fill_alpha) {
            if let Ok(path) = self.d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = path.Open() {
                    sink.BeginFigure(
                        D2D_POINT_2F { x: pts[0].x, y: base_y },
                        D2D1_FIGURE_BEGIN_FILLED,
                    );
                    sink.AddLines(&[pts[0]]);
                    sink.AddBeziers(&beziers);
                    sink.AddLines(&[D2D_POINT_2F {
                        x: pts[pts.len() - 1].x,
                        y: base_y,
                    }]);
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    if sink.Close().is_ok() {
                        self.dc_rt.FillGeometry(&path, &fill_b, None);
                    }
                }
            }
        }

        // 2. Crisp glowing wave crest line
        if let Some(crest_b) = self.make_vis_gradient(x0, x1, c1, c2, crest_alpha) {
            if let Ok(path) = self.d2d_factory.CreatePathGeometry() {
                if let Ok(sink) = path.Open() {
                    sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddBeziers(&beziers);
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    if sink.Close().is_ok() {
                        self.dc_rt.DrawGeometry(
                            &path,
                            &crest_b,
                            crest_width,
                            Some(&self.round_stroke),
                        );
                    }
                }
            }
        }
    }

    /// Mode 4: Real-time Time-Domain PCM Oscilloscope Spline
    unsafe fn draw_vis_oscilloscope(
        &self,
        layout: &BarLayout,
        state: &RenderState<'_>,
        c1: (f32, f32, f32),
        c2: (f32, f32, f32),
    ) {
        let s = layout.scale;
        let x0 = layout.vis_left;
        let x1 = layout.vis_right;
        let cy = (layout.card_rect.top + layout.card_rect.bottom) * 0.5 + 1.5 * s;
        let amp = (layout.card_rect.bottom - layout.card_rect.top) * 0.36;

        let mut pts = [D2D_POINT_2F::default(); WAVE_POINTS];
        for (i, p) in pts.iter_mut().enumerate() {
            let u = i as f32 / (WAVE_POINTS - 1) as f32;
            *p = D2D_POINT_2F {
                x: x0 + u * (x1 - x0),
                y: cy - state.vis.waveform[i] * amp,
            };
        }

        let beziers = catmull_rom_to_beziers(&pts);
        let Ok(path) = self.d2d_factory.CreatePathGeometry() else {
            return;
        };
        let Ok(sink) = path.Open() else {
            return;
        };
        sink.BeginFigure(pts[0], D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddBeziers(&beziers);
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        if sink.Close().is_err() {
            return;
        }

        // Soft neon outer aura
        if let Some(glow_b) = self.make_vis_gradient(x0, x1, c1, c2, 0.24) {
            self.dc_rt
                .DrawGeometry(&path, &glow_b, 3.4 * s, Some(&self.round_stroke));
        }
        // Razor-sharp inner waveform trace
        if let Some(core_b) = self.make_vis_gradient(x0, x1, c1, c2, 0.82) {
            self.dc_rt
                .DrawGeometry(&path, &core_b, 1.3 * s, Some(&self.round_stroke));
        }
    }

    /// Mode 5: Fizzy Soda Bubbles (`汽水`) Rising & Pulsing on Bass Beats
    unsafe fn draw_vis_soda_bubbles(
        &self,
        layout: &BarLayout,
        state: &RenderState<'_>,
        c1: (f32, f32, f32),
        c2: (f32, f32, f32),
    ) {
        let s = layout.scale;
        let x0 = layout.vis_left;
        let span_w = layout.vis_right - layout.vis_left;
        let top_y = layout.card_rect.top + 2.0 * s;
        let bot_y = layout.card_rect.bottom - 2.0 * s;
        let span_h = (bot_y - top_y).max(10.0);

        let bass_boost = 1.0 + state.vis.bass_pulse * 0.42;

        for b in &state.vis.bubbles {
            if b.alpha < 0.02 {
                continue;
            }
            // Fade out softly near top & bottom edges
            let edge_fade = (b.y_norm * 3.5).clamp(0.0, 1.0) * ((1.05 - b.y_norm) * 3.2).clamp(0.0, 1.0);
            let a = b.alpha * edge_fade;
            if a < 0.02 {
                continue;
            }

            let wobble = b.phase.sin() * 3.2 * s;
            let bx = x0 + b.x_norm * span_w + wobble;
            let by = bot_y - b.y_norm * span_h;
            let br = b.radius * s * bass_boost;

            let t = b.x_norm.clamp(0.0, 1.0);
            let cr = c1.0 * (1.0 - t) + c2.0 * t;
            let cg = c1.1 * (1.0 - t) + c2.1 * t;
            let cb = c1.2 * (1.0 - t) + c2.2 * t;

            let el = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: bx, y: by },
                radiusX: br,
                radiusY: br,
            };

            if let Ok(fill_b) = self
                .dc_rt
                .CreateSolidColorBrush(&rgba(cr, cg, cb, a * 0.28), None)
            {
                self.dc_rt.FillEllipse(&el, &fill_b);
            }
            if let Ok(rim_b) = self
                .dc_rt
                .CreateSolidColorBrush(&rgba((cr + 0.25).min(1.0), (cg + 0.25).min(1.0), (cb + 0.25).min(1.0), a * 0.76), None)
            {
                self.dc_rt
                    .DrawEllipse(&el, &rim_b, (0.85 * s).max(0.75), None);
            }
        }
    }

    /// Flowing ambient neon hairline along the bottom of the bar when music plays
    unsafe fn draw_ambient_bottom_line(&self, layout: &BarLayout, state: &RenderState<'_>) {
        if !state.ambient_edge_glow || !state.media.is_playing {
            return;
        }
        // Hide ambient line when hover seek bar or volume meter takes over the bottom strip
        let hover_seek_active = state.hover_t > 0.25 && state.media.can_seek;
        if hover_seek_active || state.volume_toast.is_some() {
            return;
        }
        if layout.seek_right <= layout.seek_left + 24.0 {
            return;
        }

        let s = layout.scale;
        let (c1, c2) = state.color_theme.palette_pair(state.current_accent);
        let energy_alpha = (0.30 + state.vis.rms_energy * 0.45 + state.vis.bass_pulse * 0.25)
            .clamp(0.28, 0.90);

        let x0 = layout.seek_left;
        let x1 = layout.seek_right;
        let span = x1 - x0;
        // Traveling wave highlight position (0.1 .. 0.9)
        let wave_pos = 0.5 + 0.38 * (state.vis.phase_rad * 0.65).sin();

        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(c1.0, c1.1, c1.2, 0.04),
            },
            D2D1_GRADIENT_STOP {
                position: (wave_pos - 0.28).clamp(0.05, 0.90),
                color: rgba(c1.0, c1.1, c1.2, energy_alpha * 0.72),
            },
            D2D1_GRADIENT_STOP {
                position: wave_pos.clamp(0.10, 0.92),
                color: rgba(
                    (c2.0 * 0.7 + 0.3).min(1.0),
                    (c2.1 * 0.7 + 0.3).min(1.0),
                    (c2.2 * 0.7 + 0.3).min(1.0),
                    energy_alpha,
                ),
            },
            D2D1_GRADIENT_STOP {
                position: (wave_pos + 0.28).clamp(0.15, 0.96),
                color: rgba(c2.0, c2.1, c2.2, energy_alpha * 0.65),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(c2.0, c2.1, c2.2, 0.04),
            },
        ];

        if let Ok(sc) =
            self.dc_rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: x0, y: 0.0 },
                endPoint: D2D_POINT_2F {
                    x: x0 + span,
                    y: 0.0,
                },
            };
            if let Ok(gb) = self.dc_rt.CreateLinearGradientBrush(&gp, None, &sc) {
                let lh = 1.4 * s;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x0,
                        top: layout.seek_y - lh * 0.5,
                        right: x1,
                        bottom: layout.seek_y + lh * 0.5,
                    },
                    radiusX: lh * 0.5,
                    radiusY: lh * 0.5,
                };
                self.dc_rt.FillRoundedRectangle(&rr, &gb);
            }
        }
    }

    unsafe fn draw_cover_art(&self, layout: &BarLayout, state: &RenderState<'_>) {
        let s = layout.scale;

        // If SoundCloud is suspended in background tab #1, draw a subtle stacked-tab card peek on the left!
        if state.has_suspended_sc_tab {
            let peek_alpha = match state.tab_transition {
                Some(ref tr) => smoothstep(0.15, 0.85, tr.progress) * 0.76,
                None => 0.76,
            };
            if peek_alpha > 0.02 {
                let peek_half = layout.cover_half * 0.90;
                let peek_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: layout.cover_cx - peek_half - 3.4 * s,
                        top: layout.cover_cy - peek_half + 1.2 * s,
                        right: layout.cover_cx - peek_half + 4.0 * s,
                        bottom: layout.cover_cy + peek_half - 1.2 * s,
                    },
                    radiusX: 3.5 * s,
                    radiusY: 3.5 * s,
                };
                if let Ok(pb) = self
                    .dc_rt
                    .CreateSolidColorBrush(&rgba(1.0, 0.44, 0.16, peek_alpha), None)
                {
                    self.dc_rt.FillRoundedRectangle(&peek_rr, &pb);
                }
            }
        }

        if let Some(ref tr) = state.tab_transition {
            let p = tr.progress.clamp(0.0, 1.0);
            let cover_clip = D2D_RECT_F {
                left: layout.card_rect.left + 2.0 * s,
                top: layout.card_rect.top + 1.0 * s,
                right: layout.text_right,
                bottom: layout.card_rect.bottom - 1.0 * s,
            };
            self.dc_rt
                .PushAxisAlignedClip(&cover_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            // 1. Outgoing cover art glides smoothly Left -> Right (`+dx`) and dissolves
            let p_out = (p * 1.15).clamp(0.0, 1.0);
            let e_out = ease_out_quart(p_out);
            let alpha_out = (1.0 - p_out).powi(2);
            if alpha_out > 0.015 {
                let cx_out = layout.cover_cx + e_out * 28.0 * s;
                let scale_out = 1.0 - 0.14 * e_out;
                self.draw_single_cover_instance(
                    layout,
                    state,
                    cx_out,
                    layout.cover_cy,
                    scale_out,
                    alpha_out,
                    self.cached_prev_art_bmp.as_ref(),
                    false,
                );
            }

            // 2. Incoming cover art glides smoothly Left -> Right (`-dx -> 0`) into resting place
            let e_in = ease_out_quart(p);
            let alpha_in = smoothstep(0.0, 0.82, p);
            if alpha_in > 0.01 {
                let cx_in = layout.cover_cx - (1.0 - e_in) * 26.0 * s;
                let scale_in = 0.88 + 0.12 * e_in;
                self.draw_single_cover_instance(
                    layout,
                    state,
                    cx_in,
                    layout.cover_cy,
                    scale_in,
                    alpha_in,
                    self.cached_art_bmp.as_ref(),
                    true,
                );
            }

            self.dc_rt.PopAxisAlignedClip();
            return;
        }

        self.draw_single_cover_instance(
            layout,
            state,
            layout.cover_cx,
            layout.cover_cy,
            1.0,
            1.0,
            self.cached_art_bmp.as_ref(),
            true,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_single_cover_instance(
        &self,
        layout: &BarLayout,
        state: &RenderState<'_>,
        cx: f32,
        cy: f32,
        scale_mul: f32,
        opacity: f32,
        bmp_opt: Option<&ID2D1Bitmap>,
        allow_halo: bool,
    ) {
        let s = layout.scale;
        let pulse = if allow_halo && state.bass_cover_pulse && state.vis.has_signal {
            state.vis.bass_pulse.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let half = layout.cover_half * scale_mul * (1.0 + pulse * 0.065);
        let (c1, _) = state.color_theme.palette_pair(state.current_accent);

        if allow_halo && (pulse > 0.04 || state.hovered == HitZone::Cover) {
            let halo_a = (if state.hovered == HitZone::Cover {
                (0.32 + pulse * 0.28).min(0.62)
            } else {
                (pulse * 0.46).min(0.50)
            }) * opacity;
            let halo_pad = (1.6 + pulse * 2.2) * s;
            if let Ok(hb) = self
                .dc_rt
                .CreateSolidColorBrush(&rgba(c1.0, c1.1, c1.2, halo_a), None)
            {
                if state.vinyl_style {
                    self.dc_rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: cy },
                            radiusX: half + halo_pad,
                            radiusY: half + halo_pad,
                        },
                        &hb,
                    );
                } else {
                    let hr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx - half - halo_pad,
                            top: cy - half - halo_pad,
                            right: cx + half + halo_pad,
                            bottom: cy + half + halo_pad,
                        },
                        radiusX: 6.5 * s,
                        radiusY: 6.5 * s,
                    };
                    self.dc_rt.FillRoundedRectangle(&hr, &hb);
                }
            }
        }

        let pulsed_rect = D2D_RECT_F {
            left: cx - half,
            top: cy - half,
            right: cx + half,
            bottom: cy + half,
        };

        if state.vinyl_style {
            let outer_el = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: half,
                radiusY: half,
            };
            if let Ok(vb) = self
                .dc_rt
                .CreateSolidColorBrush(&rgba(0.07, 0.08, 0.10, 0.96 * opacity), None)
            {
                self.dc_rt.FillEllipse(&outer_el, &vb);
            }
            let art_r = (half - 1.8 * s).max(5.0);
            let art_el = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: art_r,
                radiusY: art_r,
            };
            if let Some(bmp) = bmp_opt {
                let bsz = bmp.GetSize();
                let hw = (bsz.width * 0.5).max(1.0);
                let hh = (bsz.height * 0.5).max(1.0);
                let sc = art_r / hw.min(hh);
                let c = state.disc_angle_rad.cos() * sc;
                let sn = state.disc_angle_rad.sin() * sc;
                let bp = D2D1_BRUSH_PROPERTIES {
                    opacity,
                    transform: Matrix3x2 {
                        M11: c,
                        M12: sn,
                        M21: -sn,
                        M22: c,
                        M31: cx - hw * c + hh * sn,
                        M32: cy - hw * sn - hh * c,
                    },
                };
                let bbp = D2D1_BITMAP_BRUSH_PROPERTIES {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                };
                if let Ok(brush) = self.dc_rt.CreateBitmapBrush(bmp, Some(&bbp), Some(&bp)) {
                    self.dc_rt.FillEllipse(&art_el, &brush);
                }
                if let Ok(db) = self
                    .dc_rt
                    .CreateSolidColorBrush(&rgba(0.08, 0.09, 0.11, 0.85 * opacity), None)
                {
                    self.dc_rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: cy },
                            radiusX: 2.3 * s * scale_mul,
                            radiusY: 2.3 * s * scale_mul,
                        },
                        &db,
                    );
                }
            } else {
                self.draw_default_soda_cover(
                    &D2D1_ROUNDED_RECT {
                        rect: pulsed_rect,
                        radiusX: half,
                        radiusY: half,
                    },
                    opacity,
                );
            }
            return;
        }

        let corner_r = 5.2 * s * scale_mul;
        let cover_rr = D2D1_ROUNDED_RECT {
            rect: pulsed_rect,
            radiusX: corner_r,
            radiusY: corner_r,
        };

        if let Some(bmp) = bmp_opt {
            let bsz = bmp.GetSize();
            let sx = (pulsed_rect.right - pulsed_rect.left) / bsz.width.max(1.0);
            let sy = (pulsed_rect.bottom - pulsed_rect.top) / bsz.height.max(1.0);
            let bp = D2D1_BRUSH_PROPERTIES {
                opacity,
                transform: Matrix3x2 {
                    M11: sx,
                    M12: 0.0,
                    M21: 0.0,
                    M22: sy,
                    M31: pulsed_rect.left,
                    M32: pulsed_rect.top,
                },
            };
            let bbp = D2D1_BITMAP_BRUSH_PROPERTIES {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            };
            if let Ok(brush) = self.dc_rt.CreateBitmapBrush(bmp, Some(&bbp), Some(&bp)) {
                self.dc_rt.FillRoundedRectangle(&cover_rr, &brush);
            }
        } else {
            self.draw_default_soda_cover(&cover_rr, opacity);
        }

        let border_a = (if allow_halo && state.hovered == HitZone::Cover {
            0.50
        } else {
            0.16
        }) * opacity;
        if let Ok(rb) = self
            .dc_rt
            .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, border_a), None)
        {
            self.dc_rt
                .DrawRoundedRectangle(&cover_rr, &rb, (0.85 * s).max(0.8), None);
        }
    }

    unsafe fn draw_default_soda_cover(&self, rr: &D2D1_ROUNDED_RECT, opacity: f32) {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(0.0, 0.86, 0.58, 0.92 * opacity),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(0.04, 0.58, 0.84, 0.92 * opacity),
            },
        ];
        if let Ok(sc) =
            self.dc_rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: rr.rect.left,
                    y: rr.rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: rr.rect.right,
                    y: rr.rect.bottom,
                },
            };
            if let Ok(gb) = self.dc_rt.CreateLinearGradientBrush(&gp, None, &sc) {
                self.dc_rt.FillRoundedRectangle(rr, &gb);
            }
        }

        let cx = (rr.rect.left + rr.rect.right) * 0.5;
        let cy = (rr.rect.top + rr.rect.bottom) * 0.5;
        let s = ((rr.rect.right - rr.rect.left) / 28.0).max(0.7);
        if let Ok(wb) = self
            .dc_rt
            .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.94 * opacity), None)
        {
            let nr = 2.3 * s;
            let nx = cx - 1.2 * s;
            let ny = cy + 2.5 * s;
            self.dc_rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: nx, y: ny },
                    radiusX: nr,
                    radiusY: nr * 0.82,
                },
                &wb,
            );
            let stem_x = nx + nr - 0.5 * s;
            let stem_top = cy - 4.5 * s;
            self.dc_rt.DrawLine(
                D2D_POINT_2F { x: stem_x, y: ny },
                D2D_POINT_2F {
                    x: stem_x,
                    y: stem_top,
                },
                &wb,
                1.5 * s,
                Some(&self.round_stroke),
            );
            self.dc_rt.DrawLine(
                D2D_POINT_2F {
                    x: stem_x,
                    y: stem_top,
                },
                D2D_POINT_2F {
                    x: stem_x + 3.4 * s,
                    y: stem_top + 1.8 * s,
                },
                &wb,
                1.6 * s,
                Some(&self.round_stroke),
            );
        }
    }

    unsafe fn draw_two_line_texts(&self, layout: &BarLayout, state: &RenderState<'_>) {
        let Some(ref top_fmt) = self.top_sub_fmt else {
            return;
        };
        let Some(ref bot_fmt) = self.bot_bold_fmt else {
            return;
        };

        let s = layout.scale;
        let clip_w = (layout.text_right - layout.text_left).max(12.0);
        let card_h = layout.card_rect.bottom - layout.card_rect.top;
        let top_y = layout.card_rect.top + 2.0 * s;
        let split_y = layout.card_rect.top + card_h * 0.46;
        let bot_y = layout.card_rect.bottom - 2.2 * s;

        let dark_fg = state.light_taskbar;

        // Compute left-to-right staggered kinematics when switching tabs
        let (dx_in_top, alpha_in_top, dx_in_bot, alpha_in_bot, out_top_opt, out_bot_opt) =
            if let Some(ref tr) = state.tab_transition {
                let p = tr.progress.clamp(0.0, 1.0);

                // Outgoing tab glides smoothly Left -> Right (+dx) and dissolves
                let p_out_top = (p * 1.18).clamp(0.0, 1.0);
                let dx_o_top = ease_out_quart(p_out_top) * 58.0 * s;
                let a_o_top = (1.0 - p_out_top).powi(2);

                let p_out_bot = (p * 1.12).clamp(0.0, 1.0);
                let dx_o_bot = ease_out_quart(p_out_bot) * 66.0 * s;
                let a_o_bot = (1.0 - p_out_bot).powi(2);

                // Incoming tab glides smoothly Left -> Right (-dx -> 0) with gentle cascade stagger
                let p_in_top = p;
                let dx_i_top = -(1.0 - ease_out_quart(p_in_top)) * 48.0 * s;
                let a_i_top = smoothstep(0.02, 0.84, p_in_top);

                let p_in_bot = ((p - 0.055) / 0.945).clamp(0.0, 1.0);
                let dx_i_bot = -(1.0 - ease_out_quart(p_in_bot)) * 56.0 * s;
                let a_i_bot = smoothstep(0.0, 0.88, p_in_bot);

                (
                    dx_i_top,
                    a_i_top,
                    dx_i_bot,
                    a_i_bot,
                    if a_o_top > 0.015 {
                        Some((tr.top_text, dx_o_top, a_o_top))
                    } else {
                        None
                    },
                    if a_o_bot > 0.015 {
                        Some((tr.title, dx_o_bot, a_o_bot))
                    } else {
                        None
                    },
                )
            } else {
                (0.0, 1.0, 0.0, 1.0, None, None)
            };

        // --- 1. TOP LINE (Artist / Source / Background-Held SoundCloud Tab Badge / Volume Toast) ---
        let top_clip = D2D_RECT_F {
            left: layout.text_left,
            top: top_y,
            right: layout.text_right,
            bottom: split_y + 0.5 * s,
        };
        self.dc_rt
            .PushAxisAlignedClip(&top_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        if let Some(status_msg) = state.status_toast {
            let col = if dark_fg {
                rgba(0.05, 0.45, 0.32, 0.96)
            } else {
                rgba(0.38, 0.96, 0.75, 0.98)
            };
            if let Ok(b) = self.dc_rt.CreateSolidColorBrush(&col, None) {
                let wide: Vec<u16> = status_msg.encode_utf16().collect();
                self.draw_rich_text(&wide, top_fmt, &top_clip, &b);
            }
        } else if let Some((vol, muted, _)) = state.volume_toast {
            let t = tr(state.lang);
            let pct = (vol * 100.0).round() as i32;
            let label = if muted {
                t.muted_toast.to_string()
            } else {
                format!("{} {}%", t.volume_prefix, pct)
            };
            let col = if muted {
                rgba(1.0, 0.48, 0.48, 0.96)
            } else if dark_fg {
                rgba(0.05, 0.45, 0.32, 0.96)
            } else {
                rgba(0.38, 0.96, 0.75, 0.98)
            };
            if let Ok(b) = self.dc_rt.CreateSolidColorBrush(&col, None) {
                let wide: Vec<u16> = label.encode_utf16().collect();
                self.draw_rich_text(&wide, top_fmt, &top_clip, &b);
            }
        } else {
            if let Some((prev_top, dx_out, a_out)) = out_top_opt {
                let out_col = if dark_fg {
                    rgba(0.10, 0.12, 0.16, 0.64 * a_out)
                } else {
                    rgba(0.90, 0.92, 0.96, 0.60 * a_out)
                };
                if let Ok(ob) = self.dc_rt.CreateSolidColorBrush(&out_col, None) {
                    let wide_o: Vec<u16> = prev_top.encode_utf16().collect();
                    let out_rc = D2D_RECT_F {
                        left: layout.text_left + dx_out,
                        top: top_clip.top,
                        right: layout.text_right + dx_out + 160.0,
                        bottom: top_clip.bottom,
                    };
                    self.draw_rich_text(&wide_o, top_fmt, &out_rc, &ob);
                }
            }

            if alpha_in_top > 0.01 {
                let base_artist = if state.media.has_session {
                    if state.media.artist.is_empty() || state.media.artist == state.media.title {
                        state.media.source_name.clone()
                    } else {
                        state.media.artist.clone()
                    }
                } else {
                    "SodaTray".to_string()
                };

                let top_text = if state.has_suspended_sc_tab {
                    format!("{}  ⇄  ⏸ SoundCloud", base_artist)
                } else {
                    base_artist
                };

                let top_col = if state.has_suspended_sc_tab {
                    if dark_fg {
                        rgba(0.80, 0.30, 0.08, 0.88 * alpha_in_top)
                    } else {
                        rgba(1.0, 0.74, 0.48, 0.86 * alpha_in_top)
                    }
                } else if dark_fg {
                    rgba(0.10, 0.12, 0.16, 0.66 * alpha_in_top)
                } else {
                    rgba(0.90, 0.92, 0.96, 0.62 * alpha_in_top)
                };
                if let Ok(tb) = self.dc_rt.CreateSolidColorBrush(&top_col, None) {
                    let wide: Vec<u16> = top_text.encode_utf16().collect();
                    let draw_rc = D2D_RECT_F {
                        left: layout.text_left + dx_in_top,
                        top: top_clip.top,
                        right: layout.text_right + dx_in_top + 160.0,
                        bottom: top_clip.bottom,
                    };
                    self.draw_rich_text(&wide, top_fmt, &draw_rc, &tb);
                }
            }
        }
        self.dc_rt.PopAxisAlignedClip();

        // --- 2. BOTTOM LINE (Bold Song Title with Dual-Layer Left-to-Right Slide, Karaoke Wipe & Marquee) ---
        let bot_clip = D2D_RECT_F {
            left: layout.text_left,
            top: split_y - 0.5 * s,
            right: layout.text_right,
            bottom: bot_y,
        };

        self.dc_rt
            .PushAxisAlignedClip(&bot_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        if let Some((prev_bot, dx_out, a_out)) = out_bot_opt {
            let out_white = if dark_fg {
                rgba(0.04, 0.05, 0.08, 0.92 * a_out)
            } else {
                rgba(0.99, 0.995, 1.0, 0.94 * a_out)
            };
            if let Ok(ob) = self.dc_rt.CreateSolidColorBrush(&out_white, None) {
                let wide_o: Vec<u16> = prev_bot.encode_utf16().collect();
                let out_rc = D2D_RECT_F {
                    left: layout.text_left + dx_out,
                    top: bot_clip.top,
                    right: layout.text_right + dx_out + 240.0,
                    bottom: bot_clip.bottom,
                };
                self.draw_rich_text(&wide_o, bot_fmt, &out_rc, &ob);
            }
        }

        if alpha_in_bot > 0.01 {
            let bot_str = if state.media.has_session {
                state.media.title.as_str()
            } else {
                tr(state.lang).idle_no_music
            };
            let wide_bot: Vec<u16> = bot_str.encode_utf16().collect();
            let needs_marquee =
                state.tab_transition.is_none() && state.title_text_width > clip_w + 2.0;

            // Uniform, crisp solid title text (NO karaoke partial white/gray split!)
            let solid_title_col = if dark_fg {
                rgba(0.04, 0.05, 0.08, 0.95 * alpha_in_bot)
            } else {
                rgba(0.98, 0.99, 1.0, 0.96 * alpha_in_bot)
            };

            if let Ok(wb) = self.dc_rt.CreateSolidColorBrush(&solid_title_col, None) {
                if needs_marquee {
                    let gap = 36.0 * s;
                    let x0 = layout.text_left - state.title_scroll_px + dx_in_bot;
                    let r0 = D2D_RECT_F {
                        left: x0,
                        top: bot_clip.top,
                        right: x0 + state.title_text_width + 24.0,
                        bottom: bot_clip.bottom,
                    };
                    self.draw_rich_text(&wide_bot, bot_fmt, &r0, &wb);

                    let x1 = x0 + state.title_text_width + gap;
                    if x1 < layout.text_right {
                        let r1 = D2D_RECT_F {
                            left: x1,
                            top: bot_clip.top,
                            right: x1 + state.title_text_width + 24.0,
                            bottom: bot_clip.bottom,
                        };
                        self.draw_rich_text(&wide_bot, bot_fmt, &r1, &wb);
                    }
                } else {
                    let r0 = D2D_RECT_F {
                        left: layout.text_left + dx_in_bot,
                        top: bot_clip.top,
                        right: layout.text_right + dx_in_bot + 240.0,
                        bottom: bot_clip.bottom,
                    };
                    self.draw_rich_text(&wide_bot, bot_fmt, &r0, &wb);
                }
            }
        }

        self.dc_rt.PopAxisAlignedClip();
    }

    unsafe fn draw_transport_controls(&self, layout: &BarLayout, state: &RenderState<'_>) {
        let s = layout.scale;
        let dark_fg = state.light_taskbar;
        let fg_rgb = if dark_fg {
            (0.08, 0.10, 0.14)
        } else {
            (0.96, 0.97, 0.99)
        };

        let base_icon_alpha = if state.media.has_session { 0.80 } else { 0.40 };

        // 1. Previous (`|◀`)
        if layout.show_prev {
            let hov = state.hovered == HitZone::Prev;
            let prs = state.pressed == HitZone::Prev;
            if hov || prs {
                let a = if prs { 0.18 } else { 0.10 };
                if let Ok(b) = self
                    .dc_rt
                    .CreateSolidColorBrush(&rgba(fg_rgb.0, fg_rgb.1, fg_rgb.2, a), None)
                {
                    self.dc_rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: layout.prev_cx,
                                y: layout.btn_cy,
                            },
                            radiusX: layout.btn_hit_r,
                            radiusY: layout.btn_hit_r,
                        },
                        &b,
                    );
                }
            }
            let sc = if prs { 0.90 } else { 1.0 };
            let ia = if hov { 1.0 } else { base_icon_alpha };
            self.draw_skip_icon(layout.prev_cx, layout.btn_cy, s * sc, false, fg_rgb, ia);
        }

        // 2. Wide Stadium Play/Pause Pill
        {
            let hov = state.hovered == HitZone::PlayPause;
            let prs = state.pressed == HitZone::PlayPause;
            let pill_h = layout.play_pill.bottom - layout.play_pill.top;
            let pill_rr = D2D1_ROUNDED_RECT {
                rect: layout.play_pill,
                radiusX: pill_h * 0.5,
                radiusY: pill_h * 0.5,
            };

            let pill_alpha = if prs {
                0.20
            } else if hov {
                0.15
            } else {
                0.095
            };
            let pill_col = if dark_fg {
                rgba(0.08, 0.10, 0.14, pill_alpha)
            } else {
                rgba(1.0, 1.0, 1.0, pill_alpha)
            };
            if let Ok(pb) = self.dc_rt.CreateSolidColorBrush(&pill_col, None) {
                self.dc_rt.FillRoundedRectangle(&pill_rr, &pb);
            }

            let sc = if prs { 0.90 } else { 1.0 };
            let ia = if hov {
                1.0
            } else {
                base_icon_alpha.max(0.88)
            };
            if state.media.is_playing {
                self.draw_pause_icon(layout.play_cx, layout.btn_cy, s * sc, fg_rgb, ia);
            } else {
                self.draw_play_icon(layout.play_cx, layout.btn_cy, s * sc, fg_rgb, ia);
            }
        }

        // 3. Next (`▶|`)
        {
            let hov = state.hovered == HitZone::Next;
            let prs = state.pressed == HitZone::Next;
            if hov || prs {
                let a = if prs { 0.18 } else { 0.10 };
                if let Ok(b) = self
                    .dc_rt
                    .CreateSolidColorBrush(&rgba(fg_rgb.0, fg_rgb.1, fg_rgb.2, a), None)
                {
                    self.dc_rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: layout.next_cx,
                                y: layout.btn_cy,
                            },
                            radiusX: layout.btn_hit_r,
                            radiusY: layout.btn_hit_r,
                        },
                        &b,
                    );
                }
            }
            let sc = if prs { 0.90 } else { 1.0 };
            let ia = if hov { 1.0 } else { base_icon_alpha };
            self.draw_skip_icon(layout.next_cx, layout.btn_cy, s * sc, true, fg_rgb, ia);
        }

        // 4. Personal Favorites Heart Button (`♡` / `♥`)
        if layout.show_heart {
            let hov = state.hovered == HitZone::Heart;
            let prs = state.pressed == HitZone::Heart;
            if hov || prs {
                let a = if prs { 0.22 } else { 0.12 };
                let hover_col = if state.is_liked {
                    rgba(1.0, 0.30, 0.43, a)
                } else {
                    rgba(fg_rgb.0, fg_rgb.1, fg_rgb.2, a)
                };
                if let Ok(b) = self.dc_rt.CreateSolidColorBrush(&hover_col, None) {
                    self.dc_rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: layout.heart_cx,
                                y: layout.btn_cy,
                            },
                            radiusX: layout.btn_hit_r,
                            radiusY: layout.btn_hit_r,
                        },
                        &b,
                    );
                }
            }

            let pop = 1.0 + state.heart_pop * 0.28;
            let sc = (if prs { 0.88 } else { 1.0 }) * pop;
            let ia = if state.is_liked || hov {
                0.98
            } else {
                base_icon_alpha * 0.94
            };
            let heart_rgb = if state.is_liked {
                (1.0, 0.29, 0.43) // Vibrant Rose-Ruby `#FF4A6E`
            } else if hov {
                (1.0, 0.56, 0.66)
            } else {
                fg_rgb
            };

            draw_heart_vector(
                &self.d2d_factory,
                &self.dc_rt,
                &self.round_stroke,
                layout.heart_cx,
                layout.btn_cy,
                s * sc,
                state.is_liked,
                heart_rgb,
                ia,
            );
        }
    }

    /// Draws subtle left drag grip `|` and interactive seek/volume bar (NO `×` close button!)
    unsafe fn draw_hover_grip_and_seek(&self, layout: &BarLayout, state: &RenderState<'_>) {
        let s = layout.scale;
        let ht = if state.is_dragging {
            1.0
        } else {
            state.hover_t.clamp(0.0, 1.0)
        };

        // 1. Subtle Left Vertical Drag Grip `|` fading in smoothly on hover
        if ht > 0.02 {
            let grip_active = state.hovered == HitZone::DragGrip || state.is_dragging;
            let base_a = if grip_active { 0.78 } else { 0.32 };
            let grip_col = if state.light_taskbar {
                rgba(0.10, 0.12, 0.16, base_a * ht)
            } else {
                rgba(1.0, 1.0, 1.0, base_a * ht)
            };
            if let Ok(gb) = self.dc_rt.CreateSolidColorBrush(&grip_col, None) {
                let gw = 1.7 * s;
                let gr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: layout.grip_x - gw * 0.5,
                        top: layout.grip_cy - layout.grip_half_h,
                        right: layout.grip_x + gw * 0.5,
                        bottom: layout.grip_cy + layout.grip_half_h,
                    },
                    radiusX: gw * 0.5,
                    radiusY: gw * 0.5,
                };
                self.dc_rt.FillRoundedRectangle(&gr, &gb);
            }
        }

        // 2. Interactive Seek / Volume Meter Bar along bottom
        let show_vol = state.volume_toast.is_some();
        let show_seek = ht > 0.25 && state.media.can_seek;
        if (show_vol || show_seek) && layout.seek_right > layout.seek_left + 24.0 {
            let vis_alpha = if show_vol { 1.0 } else { ht };
            let ratio = if let Some((vol, muted, _)) = state.volume_toast {
                if muted {
                    0.0
                } else {
                    vol.clamp(0.0, 1.0)
                }
            } else {
                state.media.live_progress().2
            };

            let is_seek_hov = matches!(state.hovered, HitZone::SeekBar(_));
            let bh = if is_seek_hov || show_vol {
                2.2 * s
            } else {
                1.5 * s
            };
            let hh = bh * 0.5;

            if let Ok(rb) = self
                .dc_rt
                .CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.12 * vis_alpha), None)
            {
                self.dc_rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: layout.seek_left,
                            top: layout.seek_y - hh,
                            right: layout.seek_right,
                            bottom: layout.seek_y + hh,
                        },
                        radiusX: hh,
                        radiusY: hh,
                    },
                    &rb,
                );
            }

            if ratio > 0.002 {
                let fw = ((layout.seek_right - layout.seek_left) * ratio).max(bh);
                let fr = (layout.seek_left + fw).min(layout.seek_right);
                let (c1, c2) = state.color_theme.palette_pair(state.current_accent);

                if let Some(fb) =
                    self.make_vis_gradient(layout.seek_left, layout.seek_right, c1, c2, 0.88 * vis_alpha)
                {
                    self.dc_rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: layout.seek_left,
                                top: layout.seek_y - hh,
                                right: fr,
                                bottom: layout.seek_y + hh,
                            },
                            radiusX: hh,
                            radiusY: hh,
                        },
                        &fb,
                    );
                    if is_seek_hov {
                        self.dc_rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: fr,
                                    y: layout.seek_y,
                                },
                                radiusX: 2.9 * s,
                                radiusY: 2.9 * s,
                            },
                            &fb,
                        );
                    }
                }
            }
        }
    }

    unsafe fn draw_play_icon(
        &self,
        cx: f32,
        cy: f32,
        s: f32,
        fg: (f32, f32, f32),
        alpha: f32,
    ) {
        let Ok(brush) = self
            .dc_rt
            .CreateSolidColorBrush(&rgba(fg.0, fg.1, fg.2, alpha), None)
        else {
            return;
        };
        let ox = cx + 0.9 * s;
        let p0 = D2D_POINT_2F {
            x: ox - 3.6 * s,
            y: cy - 4.5 * s,
        };
        let p1 = D2D_POINT_2F {
            x: ox - 3.6 * s,
            y: cy + 4.5 * s,
        };
        let p2 = D2D_POINT_2F {
            x: ox + 4.5 * s,
            y: cy,
        };
        self.draw_rounded_triangle(p0, p1, p2, 1.25 * s, &brush);
    }

    unsafe fn draw_pause_icon(
        &self,
        cx: f32,
        cy: f32,
        s: f32,
        fg: (f32, f32, f32),
        alpha: f32,
    ) {
        let Ok(brush) = self
            .dc_rt
            .CreateSolidColorBrush(&rgba(fg.0, fg.1, fg.2, alpha), None)
        else {
            return;
        };
        let bar_w = 2.6 * s;
        let bar_h = 10.2 * s;
        let gap = 2.8 * s;

        for sign in [-1.0f32, 1.0f32] {
            let bx = cx + sign * (gap * 0.5 + bar_w * 0.5);
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bx - bar_w * 0.5,
                    top: cy - bar_h * 0.5,
                    right: bx + bar_w * 0.5,
                    bottom: cy + bar_h * 0.5,
                },
                radiusX: bar_w * 0.45,
                radiusY: bar_w * 0.45,
            };
            self.dc_rt.FillRoundedRectangle(&rr, &brush);
        }
    }

    unsafe fn draw_skip_icon(
        &self,
        cx: f32,
        cy: f32,
        s: f32,
        forward: bool,
        fg: (f32, f32, f32),
        alpha: f32,
    ) {
        let Ok(brush) = self
            .dc_rt
            .CreateSolidColorBrush(&rgba(fg.0, fg.1, fg.2, alpha), None)
        else {
            return;
        };
        let dir = if forward { 1.0f32 } else { -1.0f32 };

        let tip_x = cx + dir * 2.1 * s;
        let base_x = cx - dir * 3.9 * s;
        let p0 = D2D_POINT_2F {
            x: base_x,
            y: cy - 3.8 * s,
        };
        let p1 = D2D_POINT_2F {
            x: base_x,
            y: cy + 3.8 * s,
        };
        let p2 = D2D_POINT_2F { x: tip_x, y: cy };
        self.draw_rounded_triangle(p0, p1, p2, 0.95 * s, &brush);

        let bar_x = cx + dir * 3.8 * s;
        let bar_w = 1.6 * s;
        let bar_h = 8.0 * s;
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: bar_x - bar_w * 0.5,
                top: cy - bar_h * 0.5,
                right: bar_x + bar_w * 0.5,
                bottom: cy + bar_h * 0.5,
            },
            radiusX: bar_w * 0.45,
            radiusY: bar_w * 0.45,
        };
        self.dc_rt.FillRoundedRectangle(&rr, &brush);
    }

    unsafe fn draw_rounded_triangle(
        &self,
        p0: D2D_POINT_2F,
        p1: D2D_POINT_2F,
        p2: D2D_POINT_2F,
        round_stroke_w: f32,
        brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    ) {
        if let Ok(path) = self.d2d_factory.CreatePathGeometry() {
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLines(&[p1, p2]);
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                if sink.Close().is_ok() {
                    self.dc_rt.FillGeometry(&path, brush, None);
                    self.dc_rt.DrawGeometry(
                        &path,
                        brush,
                        round_stroke_w,
                        Some(&self.round_stroke),
                    );
                }
            }
        }
    }
}

/// Converts a sequence of points into smooth Catmull-Rom Cubic Bezier segments
fn catmull_rom_to_beziers(pts: &[D2D_POINT_2F]) -> Vec<D2D1_BEZIER_SEGMENT> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n - 1);
    for i in 0..(n - 1) {
        let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 < n { pts[i + 2] } else { pts[n - 1] };

        let c1 = D2D_POINT_2F {
            x: p1.x + (p2.x - p0.x) / 6.0,
            y: p1.y + (p2.y - p0.y) / 6.0,
        };
        let c2 = D2D_POINT_2F {
            x: p2.x - (p3.x - p1.x) / 6.0,
            y: p2.y - (p3.y - p1.y) / 6.0,
        };
        out.push(D2D1_BEZIER_SEGMENT {
            point1: c1,
            point2: c2,
            point3: p2,
        });
    }
    out
}

unsafe fn present_layered_dib(hwnd: HWND, pos: POINT, w: i32, h: i32, mem_dc: HDC) -> bool {
    let screen_dc = GetDC(None);
    let pt_src = POINT { x: 0, y: 0 };
    let sz = SIZE { cx: w, cy: h };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    let ok = UpdateLayeredWindow(
        hwnd,
        screen_dc,
        Some(&pos),
        Some(&sz),
        mem_dc,
        Some(&pt_src),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    )
    .is_ok();
    ReleaseDC(None, screen_dc);
    ok
}

#[inline]
pub fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// Shared crisp Direct2D cubic-Bezier Heart icon (`♡` hollow / `♥` filled) used on Taskbar & SoundCloud Flyout
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw_heart_vector(
    factory: &ID2D1Factory,
    rt: &windows::Win32::Graphics::Direct2D::ID2D1RenderTarget,
    stroke_style: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    s: f32,
    filled: bool,
    rgb: (f32, f32, f32),
    alpha: f32,
) {
    let Ok(brush) = rt.CreateSolidColorBrush(&rgba(rgb.0, rgb.1, rgb.2, alpha), None) else {
        return;
    };
    let Ok(path) = factory.CreatePathGeometry() else {
        return;
    };
    let Ok(sink) = path.Open() else {
        return;
    };

    let top_cleft = D2D_POINT_2F {
        x: cx,
        y: cy - 2.2 * s,
    };
    sink.BeginFigure(
        top_cleft,
        if filled {
            D2D1_FIGURE_BEGIN_FILLED
        } else {
            D2D1_FIGURE_BEGIN_HOLLOW
        },
    );
    sink.AddBeziers(&[
        // Left upper lobe
        D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F {
                x: cx - 1.6 * s,
                y: cy - 5.1 * s,
            },
            point2: D2D_POINT_2F {
                x: cx - 5.9 * s,
                y: cy - 4.3 * s,
            },
            point3: D2D_POINT_2F {
                x: cx - 5.5 * s,
                y: cy - 0.5 * s,
            },
        },
        // Left lower curve to bottom tip
        D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F {
                x: cx - 5.2 * s,
                y: cy + 2.3 * s,
            },
            point2: D2D_POINT_2F {
                x: cx - 1.8 * s,
                y: cy + 4.2 * s,
            },
            point3: D2D_POINT_2F {
                x: cx,
                y: cy + 5.5 * s,
            },
        },
        // Right lower curve from bottom tip
        D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F {
                x: cx + 1.8 * s,
                y: cy + 4.2 * s,
            },
            point2: D2D_POINT_2F {
                x: cx + 5.2 * s,
                y: cy + 2.3 * s,
            },
            point3: D2D_POINT_2F {
                x: cx + 5.5 * s,
                y: cy - 0.5 * s,
            },
        },
        // Right upper lobe back to top cleft
        D2D1_BEZIER_SEGMENT {
            point1: D2D_POINT_2F {
                x: cx + 5.9 * s,
                y: cy - 4.3 * s,
            },
            point2: D2D_POINT_2F {
                x: cx + 1.6 * s,
                y: cy - 5.1 * s,
            },
            point3: top_cleft,
        },
    ]);
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);

    if sink.Close().is_ok() {
        if filled {
            rt.FillGeometry(&path, &brush, None);
            rt.DrawGeometry(&path, &brush, 0.75 * s, Some(stroke_style));
        } else {
            rt.DrawGeometry(&path, &brush, (1.35 * s).max(1.1), Some(stroke_style));
        }
    }
}

#[inline]
fn ease_out_quart(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u * u
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
