#![windows_subsystem = "windows"]

mod audio;
mod config;
mod flyout;
mod i18n;
mod media;
mod renderer;
mod soundcloud;
mod tray;
mod updater;
mod visualizer;

use std::cell::RefCell;
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, ReleaseDC, LOGPIXELSX};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW, FindWindowW,
    GetCursorPos, GetMessageW, GetSystemMetrics, GetWindow, GetWindowRect, IsWindow, KillTimer,
    LoadCursorW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetCursor, SetForegroundWindow, SetParent, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, CS_DBLCLKS, GWL_EXSTYLE, GWL_STYLE, GW_CHILD, HICON, HWND_TOP,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEALL, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED, MSG,
    SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, WHEEL_DELTA, WM_APP,
    WM_CAPTURECHANGED, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    WS_VISIBLE,
};

use crate::config::{
    is_autostart_enabled, is_system_taskbar_light_theme, read_windows_taskbar_prefs,
    set_autostart_enabled, AppConfig, ColorTheme, TaskbarSlot, VisualizerMode,
};
use crate::flyout::ScFlyout;
use crate::i18n::{tr, Language};
use crate::media::{
    activate_player_window, AlbumArtData, MediaCommand, MediaController, MediaSnapshot,
    WM_APP_MEDIA_UPDATED,
};
use crate::renderer::{BarLayout, HitZone, OutgoingTabView, RenderState, SodaRenderer};
use crate::soundcloud::{ScCommand, ScSnapshot, SoundCloudController, WM_APP_SC_UPDATED};
use crate::tray::{
    show_context_menu, TrayIcon, CMD_CHECK_UPDATE, CMD_EXIT, CMD_FX_BASS_PULSE, CMD_FX_EDGE_GLOW,
    CMD_FX_VINYL_SPIN, CMD_INSTALL_UPDATE, CMD_LANG_EN, CMD_LANG_JA, CMD_LANG_KO, CMD_LANG_VI,
    CMD_LANG_ZH, CMD_MODE_FLOATING, CMD_NEXT, CMD_OPEN_PLAYER, CMD_OPEN_SOUNDCLOUD, CMD_PLAY_PAUSE,
    CMD_PREV, CMD_SET_GITHUB_REPO_CLIPBOARD, CMD_SLOT_FAR_LEFT, CMD_SLOT_NEAR_START,
    CMD_SLOT_NEAR_TRAY, CMD_SOURCE_AUTO, CMD_SOURCE_BASE, CMD_THEME_ALBUM, CMD_THEME_AURORA,
    CMD_THEME_FROST, CMD_THEME_MINT, CMD_THEME_SUNSET, CMD_TOGGLE_AUTOSTART,
    CMD_TOGGLE_AUTO_UPDATE, CMD_TOGGLE_LIKE, CMD_TOGGLE_VISIBLE, CMD_VIS_BARS, CMD_VIS_BUBBLES,
    CMD_VIS_MIRROR, CMD_VIS_OFF, CMD_VIS_RIBBON, CMD_VIS_SCOPE, WM_TRAYICON,
};
use crate::updater::{
    normalize_github_repo, read_clipboard_text, UpdateCommand, UpdateController, UpdateSnapshot,
    UpdateState, WM_APP_UPDATER_EVENT, WM_APP_UPDATER_RESTART,
};
use crate::visualizer::{AudioVisSnapshot, AudioVisualizerEngine};

const BAR_WINDOW_CLASS: PCWSTR = w!("SodaTray_MusicBar_Wnd");
const HELPER_WINDOW_CLASS: PCWSTR = w!("SodaTray_Helper_Wnd");
const PREVIEW_WINDOW_CLASS: PCWSTR = w!("SodaTray_DropPreview_Wnd");

const WM_APP_SHOW_EXISTING: u32 = WM_APP + 25;
const WM_APP_OPEN_CONTEXT_MENU: u32 = WM_APP + 26;

const TIMER_ANIM_ID: usize = 1;
const TIMER_HEARTBEAT_ID: usize = 2;
/// 15ms targets every single Windows 15.625ms clock tick = silky-smooth 64 FPS animations!
const ANIM_INTERVAL_MS: u32 = 15;
const HEARTBEAT_INTERVAL_MS: u32 = 350;
const TAB_TRANSITION_DURATION_SECS: f32 = 0.56;

#[derive(Clone)]
struct TabTransitionState {
    prev_top_text: String,
    prev_title: String,
    prev_art: Option<AlbumArtData>,
    started_at: Instant,
    progress: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct SlotRect {
    valid: bool,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[derive(Debug, Clone, Copy, Default)]
struct TaskbarSlots {
    tray_screen_rc: RECT,
    scale: f32,
    far_left: SlotRect,
    near_start: SlotRect,
    near_tray: SlotRect,
}

impl TaskbarSlots {
    fn get(&self, slot: TaskbarSlot) -> SlotRect {
        let primary = match slot {
            TaskbarSlot::FarLeft => self.far_left,
            TaskbarSlot::NearStart => self.near_start,
            TaskbarSlot::NearTray => self.near_tray,
        };
        if primary.valid {
            return primary;
        }
        for fallback in [self.far_left, self.near_start, self.near_tray] {
            if fallback.valid {
                return fallback;
            }
        }
        SlotRect::default()
    }

    fn nearest_slot(&self, rel_center_x: i32) -> TaskbarSlot {
        let candidates = [
            (TaskbarSlot::FarLeft, self.far_left),
            (TaskbarSlot::NearStart, self.near_start),
            (TaskbarSlot::NearTray, self.near_tray),
        ];
        let mut best_slot = TaskbarSlot::FarLeft;
        let mut best_dist = i32::MAX;
        for (slot, rect) in candidates {
            if rect.valid {
                let cx = rect.x + rect.w / 2;
                let d = (rel_center_x - cx).abs();
                if d < best_dist {
                    best_dist = d;
                    best_slot = slot;
                }
            }
        }
        best_slot
    }
}

struct AppState {
    hwnd: HWND,
    menu_hwnd: HWND,
    preview_hwnds: [HWND; 3],

    config: AppConfig,
    renderer: SodaRenderer,
    media_ctl: MediaController,
    smtc_media: MediaSnapshot,
    last_external_play_seq: u64,

    sc_ctl: SoundCloudController,
    sc_snap: ScSnapshot,
    flyout: ScFlyout,
    /// Countdown timer to auto-resume suspended SoundCloud tab after Facebook/YouTube stops
    auto_resume_sc_at: Option<Instant>,
    /// Grace timestamp so clicking Play in SoundCloud isn't cancelled by an in-flight external SMTC pause
    sc_user_started_at: Option<Instant>,
    /// Holds last active external session briefly during tab-close auto-resume so it never flashes "Chưa phát nhạc"
    held_external_media: Option<MediaSnapshot>,
    last_displayed_media: Option<MediaSnapshot>,

    vis_engine: AudioVisualizerEngine,
    vis_snap: AudioVisSnapshot,
    updater_ctl: UpdateController,
    updater_snap: UpdateSnapshot,
    last_updater_toast_seq: u64,
    tray: TrayIcon,
    msg_taskbar_created: u32,
    menu_open: bool,

    // Taskbar placement
    attached_tray_hwnd: HWND,
    preview_attached_tray: HWND,
    slots: TaskbarSlots,
    win_pos: POINT,
    layout: BarLayout,
    scale: f32,
    light_taskbar: bool,
    auto_hidden_no_space: bool,

    // Animation & visual state
    anim_timer_running: bool,
    last_anim_tick: Instant,
    last_z_check_tick: Instant,
    disc_angle_rad: f32,
    disc_vel_rad_per_sec: f32,
    hover_t: f32,
    heart_pop: f32,
    tab_transition: Option<TabTransitionState>,

    // Marquee state
    last_title_key: String,
    title_text_width: f32,
    title_scroll_px: f32,
    marquee_pause_rem: f32,

    // Smooth color crossfade
    current_accent: (f32, f32, f32),
    target_accent: (f32, f32, f32),

    // Mouse & Drag state
    tracking_mouse_leave: bool,
    bar_hovered: bool,
    hovered_zone: HitZone,
    pressed_zone: HitZone,

    pending_body_drag: bool,
    press_screen_pt: POINT,
    press_win_pos: POINT,
    dragging_taskbar: bool,
    drag_target_slot: TaskbarSlot,

    dragging_floating: bool,
    drag_offset: POINT,

    volume_toast: Option<(f32, bool, Instant)>,
    status_toast: Option<(String, Instant)>,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let mutex_handle = CreateMutexW(None, true, w!("Local\\SodaTray_SingleInstance_v1"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(existing) = FindWindowW(HELPER_WINDOW_CLASS, None) {
                if !existing.0.is_null() {
                    let _ = PostMessageW(existing, WM_APP_SHOW_EXISTING, WPARAM(0), LPARAM(0));
                }
            }
            if let Ok(h) = mutex_handle {
                let _ = CloseHandle(h);
            }
            return;
        }

        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let arrow_cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();

        let bar_wc = WNDCLASSW {
            lpfnWndProc: Some(bar_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: arrow_cursor,
            lpszClassName: BAR_WINDOW_CLASS,
            style: CS_DBLCLKS,
            ..Default::default()
        };
        let _ = RegisterClassW(&bar_wc);

        let helper_wc = WNDCLASSW {
            lpfnWndProc: Some(helper_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: HELPER_WINDOW_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&helper_wc);

        let preview_wc = WNDCLASSW {
            lpfnWndProc: Some(preview_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PREVIEW_WINDOW_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&preview_wc);

        ScFlyout::register_class(flyout_wnd_proc);

        let config = AppConfig::load();

        // IMPORTANT: Do NOT set WS_EX_NOACTIVATE on `menu_hwnd`, and DO set WS_EX_TOPMOST!
        // `TrackPopupMenu` requires `SetForegroundWindow(menu_hwnd)` to succeed so the context menu
        // renders above the topmost Taskbar and dismisses cleanly when clicking outside!
        let Ok(menu_hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            HELPER_WINDOW_CLASS,
            w!("SodaTray_Helper"),
            WS_POPUP,
            -32000,
            -32000,
            1,
            1,
            None,
            None,
            hinstance,
            None,
        ) else {
            CoUninitialize();
            return;
        };

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            BAR_WINDOW_CLASS,
            w!("SodaTray"),
            WS_POPUP | WS_CLIPSIBLINGS,
            0,
            0,
            374,
            42,
            None,
            None,
            hinstance,
            None,
        ) else {
            let _ = DestroyWindow(menu_hwnd);
            CoUninitialize();
            return;
        };

        let mut preview_hwnds = [HWND::default(); 3];
        for slot_p in &mut preview_hwnds {
            *slot_p = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PREVIEW_WINDOW_CLASS,
                w!("SodaTray_DropPreview"),
                WS_POPUP | WS_CLIPSIBLINGS,
                0,
                0,
                10,
                10,
                None,
                None,
                hinstance,
                None,
            )
            .unwrap_or_default();
        }

        let Ok(renderer) = SodaRenderer::new() else {
            let _ = DestroyWindow(hwnd);
            let _ = DestroyWindow(menu_hwnd);
            CoUninitialize();
            return;
        };

        let Ok(mut flyout) = ScFlyout::new() else {
            let _ = DestroyWindow(hwnd);
            let _ = DestroyWindow(menu_hwnd);
            CoUninitialize();
            return;
        };
        flyout.set_language(config.language);

        let hicon = LoadImageW(
            hinstance,
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
        .map(|h| HICON(h.0))
        .unwrap_or_default();

        let tray = TrayIcon::new(menu_hwnd, hicon, config.language);
        let media_ctl = MediaController::spawn(menu_hwnd, config.preferred_source.clone());
        let sc_ctl = SoundCloudController::spawn(menu_hwnd, config.sc_shuffle);
        let sc_snap = sc_ctl.snapshot();
        let vis_engine = AudioVisualizerEngine::spawn(config.visible && config.needs_audio_capture());
        let updater_ctl =
            UpdateController::spawn(menu_hwnd, config.github_repo.clone(), config.auto_update);
        let updater_snap = updater_ctl.snapshot();
        let msg_taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));

        let default_soda_mint = (0.0, 229.0 / 255.0, 153.0 / 255.0);
        let init_layout = BarLayout::compute(374, 42, 1.0);
        let init_slot = config.taskbar_slot;

        let mut app = AppState {
            hwnd,
            menu_hwnd,
            preview_hwnds,
            config,
            renderer,
            media_ctl,
            smtc_media: MediaSnapshot::default(),
            last_external_play_seq: 0,
            sc_ctl,
            sc_snap,
            flyout,
            auto_resume_sc_at: None,
            sc_user_started_at: None,
            held_external_media: None,
            last_displayed_media: None,
            vis_engine,
            vis_snap: AudioVisSnapshot::default(),
            updater_ctl,
            updater_snap,
            last_updater_toast_seq: 0,
            tray,
            msg_taskbar_created,
            menu_open: false,
            attached_tray_hwnd: HWND::default(),
            preview_attached_tray: HWND::default(),
            slots: TaskbarSlots::default(),
            win_pos: POINT { x: 0, y: 0 },
            layout: init_layout,
            scale: 1.0,
            light_taskbar: is_system_taskbar_light_theme(),
            auto_hidden_no_space: false,
            anim_timer_running: false,
            last_anim_tick: Instant::now(),
            last_z_check_tick: Instant::now(),
            disc_angle_rad: 0.0,
            disc_vel_rad_per_sec: 0.0,
            hover_t: 0.0,
            heart_pop: 0.0,
            tab_transition: None,
            last_title_key: String::new(),
            title_text_width: 0.0,
            title_scroll_px: 0.0,
            marquee_pause_rem: 1.8,
            current_accent: default_soda_mint,
            target_accent: default_soda_mint,
            tracking_mouse_leave: false,
            bar_hovered: false,
            hovered_zone: HitZone::None,
            pressed_zone: HitZone::None,
            pending_body_drag: false,
            press_screen_pt: POINT::default(),
            press_win_pos: POINT::default(),
            dragging_taskbar: false,
            drag_target_slot: init_slot,
            dragging_floating: false,
            drag_offset: POINT::default(),
            volume_toast: None,
            status_toast: None,
        };

        app.apply_placement_mode(true);
        app.redraw();
        app.sync_anim_and_audio();
        let _ = SetTimer(menu_hwnd, TIMER_HEARTBEAT_ID, HEARTBEAT_INTERVAL_MS, None);

        APP.with(|cell| {
            *cell.borrow_mut() = Some(app);
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        APP.with(|cell| {
            if let Some(mut app) = cell.borrow_mut().take() {
                app.vis_engine.stop();
                app.updater_ctl.send(UpdateCommand::Shutdown);
                app.sc_ctl.send(ScCommand::Shutdown);
                app.media_ctl.send(MediaCommand::Shutdown);
                app.tray.remove();
            }
        });

        CoUninitialize();
        if let Ok(h) = mutex_handle {
            let _ = CloseHandle(h);
        }
    }
}

impl AppState {
    /// Returns the unified MediaSnapshot currently controlling the Taskbar bar
    /// (either built-in SoundCloud player when active, or external Windows SMTC player)
    fn effective_media(&self) -> MediaSnapshot {
        if self.sc_snap.active_mode {
            if let Some(ref track) = self.sc_snap.current_track {
                return MediaSnapshot {
                    has_session: true,
                    is_soundcloud: true,
                    soundcloud_track_id: track.id,
                    source_id: "SodaTray.SoundCloud".to_string(),
                    source_name: "SoundCloud".to_string(),
                    title: track.title.clone(),
                    artist: track.artist.clone(),
                    is_playing: self.sc_snap.is_playing,
                    can_seek: true,
                    duration_secs: self.sc_snap.duration_secs,
                    base_position_secs: self.sc_snap.base_position_secs,
                    position_captured_at: self.sc_snap.position_captured_at,
                    album_art: self.sc_snap.current_cover.clone(),
                    sessions: self.smtc_media.sessions.clone(),
                    external_play_seq: self.smtc_media.external_play_seq,
                };
            }
        }
        if !self.smtc_media.has_session
            && self.sc_snap.suspended_for_external
            && self.auto_resume_sc_at.is_some()
        {
            if let Some(ref held) = self.held_external_media {
                return held.clone();
            }
        }
        self.smtc_media.clone()
    }

    fn is_current_track_liked(&self, media: &MediaSnapshot) -> bool {
        if !media.has_session {
            return false;
        }
        self.sc_snap
            .is_liked(media.soundcloud_track_id, &media.title, &media.artist)
    }

    fn toggle_like_current(&mut self) {
        let eff = self.effective_media();
        if !eff.has_session {
            return;
        }
        self.heart_pop = 1.0;
        if eff.is_soundcloud {
            if let Some(track) = self.sc_snap.current_track.clone() {
                self.sc_ctl.send(ScCommand::ToggleFavoriteTrack(track));
            }
        } else {
            self.sc_ctl.send(ScCommand::ToggleFavoriteExternal {
                title: eff.title,
                artist: eff.artist,
            });
        }
        self.sync_anim_and_audio();
        self.redraw();
    }

    fn toggle_soundcloud_flyout(&mut self) {
        let mut bar_rc = RECT::default();
        unsafe {
            if !self.config.visible || GetWindowRect(self.hwnd, &mut bar_rc).is_err() {
                let sw = GetSystemMetrics(SM_CXSCREEN);
                let sh = GetSystemMetrics(SM_CYSCREEN);
                bar_rc = RECT {
                    left: sw - 400,
                    top: sh - 48,
                    right: sw - 40,
                    bottom: sh,
                };
            }
        }
        self.flyout
            .toggle(bar_rc, self.scale, &self.sc_ctl, &self.sc_snap);
    }

    fn attach_preview_layered(preview_hwnd: HWND, parent: HWND) {
        if preview_hwnd.0.is_null() || parent.0.is_null() {
            return;
        }
        unsafe {
            let base_ex = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT).0;
            SetWindowLongPtrW(preview_hwnd, GWL_EXSTYLE, base_ex as isize);

            let style = (WS_CHILD | WS_CLIPSIBLINGS).0;
            SetWindowLongPtrW(preview_hwnd, GWL_STYLE, style as isize);

            let _ = SetParent(preview_hwnd, parent);
            SetWindowLongPtrW(
                preview_hwnd,
                GWL_EXSTYLE,
                (base_ex | WS_EX_LAYERED.0) as isize,
            );
            let _ = SetWindowPos(
                preview_hwnd,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    fn apply_placement_mode(&mut self, force_reattach: bool) {
        unsafe {
            self.hide_drop_previews();

            if !self.config.visible {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                return;
            }

            if self.config.embedded_taskbar {
                let shell_tray = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
                let mut tray_rc = RECT::default();
                let horizontal_tray_ok = !shell_tray.0.is_null()
                    && GetWindowRect(shell_tray, &mut tray_rc).is_ok()
                    && (tray_rc.right - tray_rc.left) > (tray_rc.bottom - tray_rc.top)
                    && (tray_rc.right - tray_rc.left) >= 240
                    && (tray_rc.bottom - tray_rc.top) >= 16;

                // Gracefully fall back to floating window if Shell_TrayWnd is vertical (Win10 left/right dock) or unavailable
                if !horizontal_tray_ok {
                    if !self.attached_tray_hwnd.0.is_null() {
                        let base_ex = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST).0;
                        SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, base_ex as isize);
                        let _ = SetParent(self.hwnd, None);
                        self.attached_tray_hwnd = HWND::default();
                        let new_style = (WS_POPUP | WS_CLIPSIBLINGS | WS_VISIBLE).0;
                        SetWindowLongPtrW(self.hwnd, GWL_STYLE, new_style as isize);
                        SetWindowLongPtrW(
                            self.hwnd,
                            GWL_EXSTYLE,
                            (base_ex | WS_EX_LAYERED.0) as isize,
                        );
                    }
                    self.position_floating(force_reattach);
                    return;
                }

                let need_attach = force_reattach || self.attached_tray_hwnd != shell_tray;
                if need_attach {
                    let base_ex = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0;
                    SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, base_ex as isize);

                    let new_style = (WS_CHILD | WS_CLIPSIBLINGS | WS_VISIBLE).0;
                    SetWindowLongPtrW(self.hwnd, GWL_STYLE, new_style as isize);

                    let _ = SetParent(self.hwnd, shell_tray);
                    SetWindowLongPtrW(
                        self.hwnd,
                        GWL_EXSTYLE,
                        (base_ex | WS_EX_LAYERED.0) as isize,
                    );
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                    self.attached_tray_hwnd = shell_tray;
                }

                if self.preview_attached_tray != shell_tray {
                    for &ph in &self.preview_hwnds {
                        Self::attach_preview_layered(ph, shell_tray);
                        let _ = ShowWindow(ph, SW_HIDE);
                    }
                    self.preview_attached_tray = shell_tray;
                }

                self.update_taskbar_geometry(shell_tray, need_attach);
            } else {
                if !self.attached_tray_hwnd.0.is_null() || force_reattach {
                    let base_ex = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST).0;
                    SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, base_ex as isize);

                    let _ = SetParent(self.hwnd, None);
                    self.attached_tray_hwnd = HWND::default();

                    let new_style = (WS_POPUP | WS_CLIPSIBLINGS | WS_VISIBLE).0;
                    SetWindowLongPtrW(self.hwnd, GWL_STYLE, new_style as isize);

                    SetWindowLongPtrW(
                        self.hwnd,
                        GWL_EXSTYLE,
                        (base_ex | WS_EX_LAYERED.0) as isize,
                    );

                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }
                self.position_floating(force_reattach);
            }
        }
    }

    unsafe fn compute_taskbar_slots(&self, shell_tray: HWND) -> Option<TaskbarSlots> {
        let mut tray_rc = RECT::default();
        if GetWindowRect(shell_tray, &mut tray_rc).is_err() {
            return None;
        }
        let tray_w = tray_rc.right - tray_rc.left;
        let tray_h = tray_rc.bottom - tray_rc.top;
        // Must be a horizontal taskbar (bottom or top)
        if tray_w <= 240 || tray_h <= 16 || tray_h > tray_w {
            return None;
        }

        let scale = safe_window_scale(shell_tray);

        let v_margin = (3.0 * scale).round() as i32;
        let bar_h = (tray_h - v_margin * 2).clamp((26.0 * scale) as i32, (44.0 * scale) as i32);
        let rel_y = (tray_h - bar_h) / 2;

        let min_w = (180.0 * scale).round() as i32;
        let desired_w = (self.config.bar_width_logical as f32 * scale).round() as i32;
        let gap = (8.0 * scale).round() as i32;

        // 1. Detect System Tray right-hand boundary (`TrayNotifyWnd`)
        let notify_wnd =
            FindWindowExW(shell_tray, None, w!("TrayNotifyWnd"), None).unwrap_or_default();
        let mut notify_rc = RECT::default();
        let notify_left_rel = if !notify_wnd.0.is_null()
            && GetWindowRect(notify_wnd, &mut notify_rc).is_ok()
            && notify_rc.left > tray_rc.left + (100.0 * scale) as i32
        {
            (notify_rc.left - tray_rc.left).min(tray_w)
        } else {
            (tray_w - (175.0 * scale).round() as i32).max(120)
        };

        // 2. Detect Windows 11 XAML Taskbar vs Windows 10 Classic Taskbar + Registry Alignment (`TaskbarAl` & `TaskbarDa`)
        let xaml_bridge = FindWindowExW(
            shell_tray,
            None,
            w!("Windows.UI.Composition.DesktopWindowContentBridge"),
            None,
        )
        .unwrap_or_default();
        let is_win11_xaml = !xaml_bridge.0.is_null();
        let tb_prefs = read_windows_taskbar_prefs();

        // 3. Measure actual occupied bounds of Start + Search + App Icons inside `Shell_TrayWnd`
        let mut cluster_left = i32::MAX;
        let mut cluster_right = 0i32;

        let mut fold_obstacle = |wnd: HWND| {
            if wnd.0.is_null() {
                return;
            }
            let mut r = RECT::default();
            if GetWindowRect(wnd, &mut r).is_ok() && (r.right - r.left) >= 6 && (r.bottom - r.top) >= 6
            {
                let rl = (r.left - tray_rc.left).clamp(0, notify_left_rel);
                let rr = (r.right - tray_rc.left).clamp(0, notify_left_rel);
                if rr > rl + 4 {
                    cluster_left = cluster_left.min(rl);
                    cluster_right = cluster_right.max(rr);
                }
            }
        };

        // Win11 Start (`Start`) & Win10 Start (`Button`)
        let start_w11 = FindWindowExW(shell_tray, None, w!("Start"), None).unwrap_or_default();
        let start_w10 = FindWindowExW(shell_tray, None, w!("Button"), None).unwrap_or_default();
        fold_obstacle(start_w11);
        fold_obstacle(start_w10);

        // Win10/11 Search box & Task View button
        let search_ctrl =
            FindWindowExW(shell_tray, None, w!("TrayDummySearchControl"), None).unwrap_or_default();
        let tray_btn = FindWindowExW(shell_tray, None, w!("TrayButton"), None).unwrap_or_default();
        fold_obstacle(search_ctrl);
        fold_obstacle(tray_btn);

        // Running & Pinned App Icons (`ReBarWindow32` -> `MSTaskSwWClass` -> `MSTaskListWClass`)
        let rebar_wnd =
            FindWindowExW(shell_tray, None, w!("ReBarWindow32"), None).unwrap_or_default();
        if !rebar_wnd.0.is_null() {
            let task_sw =
                FindWindowExW(rebar_wnd, None, w!("MSTaskSwWClass"), None).unwrap_or_default();
            let task_list = if !task_sw.0.is_null() {
                FindWindowExW(task_sw, None, w!("MSTaskListWClass"), None).unwrap_or_default()
            } else {
                HWND::default()
            };
            if !task_list.0.is_null() {
                fold_obstacle(task_list);
            } else if !task_sw.0.is_null() {
                fold_obstacle(task_sw);
            } else {
                fold_obstacle(rebar_wnd);
            }

            // Note: on Windows 10 Classic Taskbar, ReBarWindow32 spans the entire flexible empty region up to TrayNotifyWnd!
            // If `cluster_right` touches `notify_left_rel` on Win10, estimate actual icon strip width safely so right side remains usable.
            if !is_win11_xaml && cluster_right >= notify_left_rel - (24.0 * scale) as i32 {
                cluster_right = (notify_left_rel - desired_w - gap * 3)
                    .max((tray_w * 2 / 5).min(notify_left_rel - min_w - gap * 2));
            }
        }

        if cluster_left == i32::MAX {
            cluster_left = if is_win11_xaml && tb_prefs.alignment_centered != Some(false) {
                (tray_w / 3).max(160)
            } else {
                0
            };
            cluster_right = (tray_w * 3 / 5).min(notify_left_rel - gap);
        }

        // Determine whether Windows Taskbar icons are effectively Centered vs Left-aligned:
        // - Windows 11 with `TaskbarAl != 0` AND physical `cluster_left` leaving space on the left -> Centered!
        // - Windows 11 with `TaskbarAl == 0` OR Windows 10 -> Left-aligned!
        let icons_are_centered = if is_win11_xaml {
            tb_prefs.alignment_centered.unwrap_or(true)
                && cluster_left >= (170.0 * scale).round() as i32
        } else {
            tb_prefs.alignment_centered.unwrap_or(false)
                && cluster_left >= (170.0 * scale).round() as i32
        };

        let (far_left, near_start, near_tray) = if icons_are_centered {
            // === CENTERED TASKBAR ICONS (Windows 11 Center Mode) ===
            // Automatically reserve space for far-left Weather/Widgets button if `TaskbarDa == 1`!
            let left_safe_x = if is_win11_xaml && tb_prefs.widgets_enabled {
                (160.0 * scale).round() as i32
            } else {
                (6.0 * scale).round() as i32
            };
            let left_avail = (cluster_left - gap) - left_safe_x;

            let right_min = (cluster_right + gap).max(cluster_left + (48.0 * scale) as i32);
            let right_max = notify_left_rel - gap;
            let right_avail = right_max - right_min;

            let nt = if right_avail >= min_w {
                let rw = desired_w.min(right_avail);
                SlotRect {
                    valid: true,
                    x: right_max - rw,
                    y: rel_y,
                    w: rw,
                    h: bar_h,
                }
            } else {
                SlotRect::default()
            };

            if left_avail >= min_w {
                let lw = desired_w.min(left_avail);
                let fl = SlotRect {
                    valid: true,
                    x: left_safe_x,
                    y: rel_y,
                    w: lw,
                    h: bar_h,
                };
                let ns_x = (cluster_left - gap) - lw;
                let ns = if ns_x >= fl.x + fl.w + gap {
                    SlotRect {
                        valid: true,
                        x: ns_x,
                        y: rel_y,
                        w: lw,
                        h: bar_h,
                    }
                } else {
                    SlotRect::default()
                };
                (fl, ns, nt)
            } else if right_avail >= desired_w + min_w + gap * 2 {
                // Left side is full (many open apps or small screen + Widgets) -> dodge cleanly to right open zone!
                let lw = desired_w.min(right_avail - nt.w - gap);
                let fl = SlotRect {
                    valid: lw >= min_w,
                    x: right_min,
                    y: rel_y,
                    w: lw,
                    h: bar_h,
                };
                (fl, SlotRect::default(), nt)
            } else {
                // Only `near_tray` has room; `slots.get(FarLeft)` will automatically fallback to `nt`!
                (SlotRect::default(), SlotRect::default(), nt)
            }
        } else {
            // === LEFT-ALIGNED TASKBAR ICONS (`TaskbarAl == 0` on Win11, or Windows 10) ===
            // Automatically dodge ALL left-aligned Start/Search/App icons by starting right after `left_icons_end`!
            let cluster_span = (cluster_right - cluster_left).max((84.0 * scale) as i32);
            let left_icons_end = if cluster_left < (110.0 * scale) as i32 {
                cluster_right.max((60.0 * scale) as i32)
            } else {
                // Immediate fallback on the exact frame `TaskbarAl` flips Center -> Left before legacy HWNDs shift `.left`
                ((52.0 * scale) as i32 + cluster_span).min(notify_left_rel - gap)
            };

            let open_min = left_icons_end + gap;
            let open_max = notify_left_rel - gap;
            let open_avail = open_max - open_min;

            if open_avail < min_w {
                (
                    SlotRect::default(),
                    SlotRect::default(),
                    SlotRect::default(),
                )
            } else {
                let w_unit = desired_w.min(open_avail);
                // Leftmost safe slot sits cleanly right after the app icons!
                let fl = SlotRect {
                    valid: true,
                    x: open_min,
                    y: rel_y,
                    w: w_unit,
                    h: bar_h,
                };
                // Rightmost safe slot sits cleanly right before System Tray (`TrayNotifyWnd`)!
                let nt = if open_max - w_unit >= fl.x + fl.w + gap {
                    SlotRect {
                        valid: true,
                        x: open_max - w_unit,
                        y: rel_y,
                        w: w_unit,
                        h: bar_h,
                    }
                } else {
                    fl
                };
                // Optional middle slot on ultrawide monitors
                let mid_x = (fl.x + fl.w + nt.x - w_unit) / 2;
                let ns = if nt.x >= fl.x + fl.w * 2 + gap * 2 {
                    SlotRect {
                        valid: true,
                        x: mid_x,
                        y: rel_y,
                        w: w_unit,
                        h: bar_h,
                    }
                } else {
                    SlotRect::default()
                };
                (fl, ns, nt)
            }
        };

        Some(TaskbarSlots {
            tray_screen_rc: tray_rc,
            scale,
            far_left,
            near_start,
            near_tray,
        })
    }

    unsafe fn update_taskbar_geometry(&mut self, shell_tray: HWND, force_redraw: bool) {
        if self.dragging_taskbar {
            return;
        }
        let Some(slots) = self.compute_taskbar_slots(shell_tray) else {
            return;
        };
        self.slots = slots;

        let chosen = slots.get(self.config.taskbar_slot);
        if !chosen.valid {
            if !self.auto_hidden_no_space {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.auto_hidden_no_space = true;
                self.sync_anim_and_audio();
            }
            return;
        }

        if self.auto_hidden_no_space {
            self.auto_hidden_no_space = false;
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            self.sync_anim_and_audio();
        }

        let geom_changed = force_redraw
            || self.win_pos.x != chosen.x
            || self.win_pos.y != chosen.y
            || self.layout.width != chosen.w
            || self.layout.height != chosen.h
            || (self.scale - slots.scale).abs() > 0.01;

        let top_child = GetWindow(shell_tray, GW_CHILD).unwrap_or_default();
        let need_z_top = top_child != self.hwnd;

        if geom_changed {
            self.scale = slots.scale;
            self.win_pos = POINT {
                x: chosen.x,
                y: chosen.y,
            };
            self.layout = BarLayout::compute(chosen.w, chosen.h, slots.scale);
            self.recompute_title_metrics();

            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOP,
                chosen.x,
                chosen.y,
                chosen.w,
                chosen.h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            self.redraw();
        } else if need_z_top {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    unsafe fn begin_taskbar_drag(&mut self, screen_pt: POINT) {
        if !self.config.embedded_taskbar || self.attached_tray_hwnd.0.is_null() {
            return;
        }
        if let Some(slots) = self.compute_taskbar_slots(self.attached_tray_hwnd) {
            self.slots = slots;
        }
        self.flyout.hide();
        self.dragging_taskbar = true;
        self.pending_body_drag = false;
        self.press_screen_pt = screen_pt;
        self.press_win_pos = self.win_pos;
        self.drag_target_slot = self.config.taskbar_slot;
        SetCapture(self.hwnd);

        self.update_drop_previews();
        self.redraw();
    }

    unsafe fn update_taskbar_drag(&mut self, screen_pt: POINT) {
        if !self.dragging_taskbar {
            return;
        }
        let tray_w =
            (self.slots.tray_screen_rc.right - self.slots.tray_screen_rc.left).max(200);
        let dx = screen_pt.x - self.press_screen_pt.x;
        let new_x = (self.press_win_pos.x + dx).clamp(4, (tray_w - self.layout.width - 4).max(4));
        let new_y = self.win_pos.y;

        let center_x = new_x + self.layout.width / 2;
        let new_target = self.slots.nearest_slot(center_x);
        let target_changed = new_target != self.drag_target_slot;
        self.drag_target_slot = new_target;

        if new_x != self.win_pos.x || target_changed {
            self.win_pos.x = new_x;
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOP,
                new_x,
                new_y,
                self.layout.width,
                self.layout.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            self.update_drop_previews();
            self.redraw();
        }
    }

    unsafe fn end_taskbar_drag(&mut self, commit: bool) {
        if !self.dragging_taskbar {
            return;
        }
        self.dragging_taskbar = false;
        self.pending_body_drag = false;
        let _ = ReleaseCapture();
        self.hide_drop_previews();

        if commit {
            self.config.taskbar_slot = self.drag_target_slot;
            self.config.save();
        }

        if !self.attached_tray_hwnd.0.is_null() {
            self.update_taskbar_geometry(self.attached_tray_hwnd, true);
        }
        self.redraw();
    }

    unsafe fn update_drop_previews(&mut self) {
        let scale = self.slots.scale.max(1.0);
        let defs = [
            (0usize, self.slots.far_left, TaskbarSlot::FarLeft),
            (1usize, self.slots.near_start, TaskbarSlot::NearStart),
            (2usize, self.slots.near_tray, TaskbarSlot::NearTray),
        ];

        for (idx, rect, slot_kind) in defs {
            let ph = self.preview_hwnds[idx];
            if ph.0.is_null() {
                continue;
            }
            let bar_l = self.win_pos.x;
            let bar_r = self.win_pos.x + self.layout.width;
            let overlap = (bar_r.min(rect.x + rect.w) - bar_l.max(rect.x)).max(0);
            let covered_by_bar = overlap > (rect.w * 2 / 5);

            if rect.valid && !covered_by_bar {
                let _ = SetWindowPos(
                    ph,
                    self.hwnd,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                self.renderer.render_drop_zone_preview(
                    ph,
                    POINT {
                        x: rect.x,
                        y: rect.y,
                    },
                    rect.w,
                    rect.h,
                    scale,
                    self.drag_target_slot == slot_kind,
                    self.config.language,
                );
            } else {
                let _ = ShowWindow(ph, SW_HIDE);
            }
        }
    }

    unsafe fn hide_drop_previews(&self) {
        for &ph in &self.preview_hwnds {
            if !ph.0.is_null() {
                let _ = ShowWindow(ph, SW_HIDE);
            }
        }
    }

    unsafe fn position_floating(&mut self, force_redraw: bool) {
        let scale = safe_window_scale(self.hwnd);
        let bar_w = (self.config.bar_width_logical as f32 * scale).round() as i32;
        let bar_h = (42.0 * scale).round() as i32;

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);

        let (mut fx, mut fy) = (self.config.floating_x, self.config.floating_y);
        if fx < 0 || fy < 0 || fx > screen_w - 60 || fy > screen_h - 20 {
            fx = (screen_w - bar_w - (24.0 * scale) as i32).max(20);
            fy = (screen_h - bar_h - (58.0 * scale) as i32).max(20);
            self.config.floating_x = fx;
            self.config.floating_y = fy;
        }

        let changed = force_redraw
            || self.win_pos.x != fx
            || self.win_pos.y != fy
            || self.layout.width != bar_w
            || self.layout.height != bar_h
            || (self.scale - scale).abs() > 0.01;

        self.scale = scale;
        self.win_pos = POINT { x: fx, y: fy };
        self.layout = BarLayout::compute(bar_w, bar_h, scale);
        self.recompute_title_metrics();

        let _ = SetWindowPos(
            self.hwnd,
            HWND_TOPMOST,
            fx,
            fy,
            bar_w,
            bar_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );

        if changed {
            self.redraw();
        }
    }

    fn on_smtc_media_updated(&mut self) {
        let next_smtc = self.media_ctl.snapshot();

        // 1. If an external player (e.g. Facebook / YouTube in Edge) JUST started playing while
        //    SoundCloud was actively playing, push SoundCloud onto the background suspended tab!
        let ext_started_playing = next_smtc.is_playing
            && (next_smtc.external_play_seq != self.last_external_play_seq || !self.smtc_media.is_playing);
        self.last_external_play_seq = next_smtc.external_play_seq;

        let in_sc_start_grace = self
            .sc_user_started_at
            .map(|t| t.elapsed() < Duration::from_millis(900))
            .unwrap_or(false);

        if ext_started_playing && !in_sc_start_grace && self.sc_snap.active_mode && self.sc_snap.is_playing {
            self.auto_resume_sc_at = None;
            self.sc_ctl.send(ScCommand::SuspendForExternal);
            self.sc_snap.active_mode = false;
            self.sc_snap.suspended_for_external = true;
            self.sc_snap.is_playing = false;
        }

        if next_smtc.has_session {
            self.held_external_media = Some(next_smtc.clone());
        }
        self.smtc_media = next_smtc;

        // 2. Check if external audio stopped/closed while SoundCloud is waiting in background tab!
        self.evaluate_auto_resume_countdown();
        self.refresh_effective_presentation();
    }

    fn on_sc_updated(&mut self) {
        self.sc_snap = self.sc_ctl.snapshot();
        if self.sc_snap.active_mode {
            self.auto_resume_sc_at = None;
            self.held_external_media = None;
        }
        if self.flyout.is_visible {
            self.flyout.render(&self.sc_snap);
        }
        self.evaluate_auto_resume_countdown();
        self.refresh_effective_presentation();
    }

    /// Arms or cancels seamless auto-resume back to SoundCloud when Facebook/YouTube stops or closes
    fn evaluate_auto_resume_countdown(&mut self) {
        if !self.sc_snap.suspended_for_external {
            self.auto_resume_sc_at = None;
            return;
        }
        if self.smtc_media.has_session && self.smtc_media.is_playing {
            // External video/music is still actively playing -> keep waiting
            self.auto_resume_sc_at = None;
        } else {
            // If external tab completely closed (`!has_session`), pop back quickly (340ms);
            // if merely paused, wait 900ms to ignore brief YouTube track-skip transitions!
            let delay_ms = if !self.smtc_media.has_session { 340 } else { 900 };
            let desired = Instant::now() + Duration::from_millis(delay_ms);
            match self.auto_resume_sc_at {
                None => {
                    self.auto_resume_sc_at = Some(desired);
                    self.sync_anim_and_audio();
                }
                Some(existing) if desired < existing => {
                    self.auto_resume_sc_at = Some(desired);
                    self.sync_anim_and_audio();
                }
                _ => {}
            }
        }
    }

    fn check_fire_auto_resume(&mut self) {
        let Some(deadline) = self.auto_resume_sc_at else {
            return;
        };
        if Instant::now() < deadline {
            return;
        }
        self.auto_resume_sc_at = None;
        if self.sc_snap.suspended_for_external
            && (!self.smtc_media.has_session || !self.smtc_media.is_playing)
        {
            self.sc_snap.suspended_for_external = false;
            self.sc_snap.active_mode = true;
            self.sc_snap.is_playing = true;
            self.sc_ctl.send(ScCommand::ResumeFromSuspend);
            self.refresh_effective_presentation();
        }
    }

    fn format_top_subtitle(media: &MediaSnapshot, has_suspended_sc: bool) -> String {
        let base_artist = if media.has_session {
            if media.artist.is_empty() || media.artist == media.title {
                media.source_name.clone()
            } else {
                media.artist.clone()
            }
        } else {
            "SodaTray".to_string()
        };
        if has_suspended_sc {
            format!("{}  ⇄  ⏸ SoundCloud", base_artist)
        } else {
            base_artist
        }
    }

    fn refresh_effective_presentation(&mut self) {
        let eff = self.effective_media();
        self.tray.sync_media(&eff, self.config.language);

        // Trigger silky-smooth Left -> Right dual-tab transition whenever active audio tab/source switches!
        if let Some(ref prev) = self.last_displayed_media {
            let source_switched = prev.has_session
                && eff.has_session
                && !prev.source_id.is_empty()
                && !eff.source_id.is_empty()
                && !prev.source_id.eq_ignore_ascii_case(&eff.source_id);

            if source_switched {
                let prev_had_suspended = !prev.is_soundcloud
                    && (self.sc_snap.suspended_for_external || eff.is_soundcloud);
                self.tab_transition = Some(TabTransitionState {
                    prev_top_text: Self::format_top_subtitle(prev, prev_had_suspended),
                    prev_title: if prev.title.is_empty() {
                        prev.source_name.clone()
                    } else {
                        prev.title.clone()
                    },
                    prev_art: prev.album_art.clone(),
                    started_at: Instant::now(),
                    progress: 0.0,
                });
            }
        }
        if eff.has_session {
            self.last_displayed_media = Some(eff.clone());
        }

        if let Some(ref art) = eff.album_art {
            self.target_accent = (
                art.accent_rgb.0 as f32 / 255.0,
                art.accent_rgb.1 as f32 / 255.0,
                art.accent_rgb.2 as f32 / 255.0,
            );
        } else {
            self.target_accent = (0.0, 229.0 / 255.0, 153.0 / 255.0);
        }

        let title_key = format!("{}|{}", eff.source_id, eff.title);
        if self.last_title_key != title_key {
            self.last_title_key = title_key;
            self.title_scroll_px = 0.0;
            self.marquee_pause_rem = 1.8;
            self.recompute_title_metrics();
        }

        self.sync_anim_and_audio();
        self.redraw();
    }

    fn recompute_title_metrics(&mut self) {
        let eff = self.effective_media();
        let text = if eff.has_session {
            eff.title.as_str()
        } else {
            tr(self.config.language).idle_no_music
        };
        self.title_text_width = self.renderer.measure_title_width(text, self.scale);
        let clip_w = (self.layout.text_right - self.layout.text_left).max(12.0);
        if self.title_text_width <= clip_w + 2.0 {
            self.title_scroll_px = 0.0;
        }
    }

    fn needs_marquee(&self) -> bool {
        if !self.layout.show_text {
            return false;
        }
        let clip_w = (self.layout.text_right - self.layout.text_left).max(12.0);
        self.title_text_width > clip_w + 2.0
    }

    fn accent_converged(&self) -> bool {
        (self.current_accent.0 - self.target_accent.0).abs() < 0.004
            && (self.current_accent.1 - self.target_accent.1).abs() < 0.004
            && (self.current_accent.2 - self.target_accent.2).abs() < 0.004
    }

    fn hover_converged(&self) -> bool {
        let target = if self.bar_hovered { 1.0 } else { 0.0 };
        (self.hover_t - target).abs() < 0.01
    }

    fn should_capture_audio(&self) -> bool {
        self.config.visible && !self.auto_hidden_no_space && self.config.needs_audio_capture()
    }

    fn should_run_anim_timer(&self) -> bool {
        if !self.config.visible || self.auto_hidden_no_space {
            return false;
        }
        let is_playing = self.effective_media().is_playing;
        let audio_vis_active =
            self.config.needs_audio_capture() && (is_playing || self.vis_snap.has_signal);
        let spinning =
            (is_playing && self.config.vinyl_style) || self.disc_vel_rad_per_sec > 0.02;
        let scrolling = is_playing && self.needs_marquee();
        let color_fading = !self.accent_converged();
        let hover_fading = !self.hover_converged();
        let heart_bouncing = self.heart_pop > 0.01;
        let tab_sliding = self.tab_transition.is_some();
        let resume_pending = self.auto_resume_sc_at.is_some();
        let toast_active = self.volume_toast.is_some() || self.status_toast.is_some();

        audio_vis_active
            || spinning
            || scrolling
            || color_fading
            || hover_fading
            || heart_bouncing
            || tab_sliding
            || resume_pending
            || toast_active
    }

    fn sync_anim_and_audio(&mut self) {
        self.vis_engine.set_active(self.should_capture_audio());

        let want = self.should_run_anim_timer();
        unsafe {
            if want && !self.anim_timer_running {
                self.last_anim_tick = Instant::now();
                let _ = SetTimer(self.menu_hwnd, TIMER_ANIM_ID, ANIM_INTERVAL_MS, None);
                self.anim_timer_running = true;
            } else if !want && self.anim_timer_running {
                let _ = KillTimer(self.menu_hwnd, TIMER_ANIM_ID);
                self.anim_timer_running = false;
            }
        }
    }

    fn on_anim_tick(&mut self) {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_anim_tick)
            .as_secs_f32()
            .clamp(0.001, 0.12);
        self.last_anim_tick = now;

        let is_playing = self.effective_media().is_playing;

        if self.config.needs_audio_capture() {
            self.vis_snap = self.vis_engine.snapshot();
        }

        let hover_target = if self.bar_hovered { 1.0 } else { 0.0 };
        if (self.hover_t - hover_target).abs() >= 0.005 {
            self.hover_t += (hover_target - self.hover_t) * (15.0 * dt).min(1.0);
        } else {
            self.hover_t = hover_target;
        }

        if self.heart_pop > 0.0 {
            self.heart_pop = (self.heart_pop - 4.5 * dt).max(0.0);
        }

        if let Some(ref mut tr) = self.tab_transition {
            let p = tr.started_at.elapsed().as_secs_f32() / TAB_TRANSITION_DURATION_SECS;
            if p >= 1.0 {
                self.tab_transition = None;
            } else {
                tr.progress = p.clamp(0.0, 1.0);
            }
        }

        self.check_fire_auto_resume();

        let target_vel = if is_playing && self.config.vinyl_style {
            1.72
        } else {
            0.0
        };
        let accel = (6.5 * dt).min(1.0);
        self.disc_vel_rad_per_sec += (target_vel - self.disc_vel_rad_per_sec) * accel;
        if self.disc_vel_rad_per_sec < 0.015 && target_vel == 0.0 {
            self.disc_vel_rad_per_sec = 0.0;
        }
        if self.disc_vel_rad_per_sec > 0.0 {
            self.disc_angle_rad = (self.disc_angle_rad + self.disc_vel_rad_per_sec * dt) % TAU;
        }

        if is_playing && self.needs_marquee() {
            if self.marquee_pause_rem > 0.0 {
                self.marquee_pause_rem -= dt;
            } else {
                let speed = 26.0 * self.scale;
                let loop_span = self.title_text_width + 36.0 * self.scale;
                self.title_scroll_px += speed * dt;
                if self.title_scroll_px >= loop_span {
                    self.title_scroll_px = 0.0;
                    self.marquee_pause_rem = 1.8;
                }
            }
        }

        if !self.accent_converged() {
            let k = (6.0 * dt).min(1.0);
            self.current_accent.0 += (self.target_accent.0 - self.current_accent.0) * k;
            self.current_accent.1 += (self.target_accent.1 - self.current_accent.1) * k;
            self.current_accent.2 += (self.target_accent.2 - self.current_accent.2) * k;
        } else {
            self.current_accent = self.target_accent;
        }

        if let Some((_, _, shown_at)) = self.volume_toast {
            if shown_at.elapsed() >= Duration::from_millis(1300) {
                self.volume_toast = None;
            }
        }
        if let Some((_, shown_at)) = self.status_toast {
            if shown_at.elapsed() >= Duration::from_millis(3800) {
                self.status_toast = None;
            }
        }

        // Keep bar above Windows 11 DesktopWindowContentBridge even during continuous animations
        if self.config.embedded_taskbar
            && !self.dragging_taskbar
            && !self.menu_open
            && self.last_z_check_tick.elapsed() >= Duration::from_millis(220)
        {
            self.last_z_check_tick = now;
            unsafe {
                if !self.attached_tray_hwnd.0.is_null() {
                    let top_child = GetWindow(self.attached_tray_hwnd, GW_CHILD).unwrap_or_default();
                    if top_child != self.hwnd {
                        let _ = SetWindowPos(
                            self.hwnd,
                            HWND_TOP,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
            }
        }

        self.redraw();
        self.sync_anim_and_audio();
    }

    fn on_heartbeat_tick(&mut self) {
        self.check_fire_auto_resume();

        // Safety release if drag state was somehow held after physical mouse button went up
        if (self.dragging_taskbar || self.dragging_floating || self.pending_body_drag)
            && !is_any_mouse_button_down()
        {
            unsafe {
                if self.dragging_taskbar {
                    self.end_taskbar_drag(true);
                } else {
                    if self.dragging_floating {
                        self.dragging_floating = false;
                        let _ = ReleaseCapture();
                    }
                    self.pending_body_drag = false;
                }
            }
        }

        if !self.config.visible || self.dragging_taskbar {
            return;
        }
        if self.config.embedded_taskbar {
            unsafe {
                let shell_tray = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
                let attached_alive = !self.attached_tray_hwnd.0.is_null()
                    && IsWindow(self.attached_tray_hwnd).as_bool();
                if !shell_tray.0.is_null() {
                    if !attached_alive || self.attached_tray_hwnd != shell_tray {
                        self.attached_tray_hwnd = HWND::default();
                        self.preview_attached_tray = HWND::default();
                        self.apply_placement_mode(true);
                    } else {
                        self.update_taskbar_geometry(shell_tray, false);
                    }
                } else if attached_alive {
                    self.apply_placement_mode(true);
                }
            }
        }

        if self.config.needs_audio_capture() && !self.anim_timer_running {
            let snap = self.vis_engine.snapshot();
            if snap.has_signal {
                self.vis_snap = snap;
                self.sync_anim_and_audio();
            }
        }

        if self.effective_media().is_playing
            && !self.anim_timer_running
            && !self.auto_hidden_no_space
        {
            self.redraw();
        }
    }

    fn redraw(&mut self) {
        if !self.config.visible || self.auto_hidden_no_space {
            return;
        }
        let vol_toast_render = self.volume_toast.and_then(|(v, m, t)| {
            let el = t.elapsed().as_secs_f32();
            if el < 1.3 {
                let alpha = ((1.3 - el) / 0.3).clamp(0.0, 1.0);
                Some((v, m, alpha))
            } else {
                None
            }
        });

        let status_toast_str = self.status_toast.as_ref().and_then(|(s, t)| {
            if t.elapsed() < Duration::from_millis(3800) {
                Some(s.as_str())
            } else {
                None
            }
        });

        let eff = self.effective_media();
        let liked = self.is_current_track_liked(&eff);
        let tab_tr_view = self.tab_transition.as_ref().map(|tr| OutgoingTabView {
            top_text: tr.prev_top_text.as_str(),
            title: tr.prev_title.as_str(),
            album_art: tr.prev_art.as_ref(),
            progress: tr.progress,
        });

        let state = RenderState {
            media: &eff,
            vis: &self.vis_snap,
            visualizer_mode: self.config.visualizer,
            color_theme: self.config.color_theme,
            bass_cover_pulse: self.config.bass_cover_pulse,
            ambient_edge_glow: self.config.ambient_edge_glow,
            vinyl_style: self.config.vinyl_style,
            disc_angle_rad: self.disc_angle_rad,
            title_scroll_px: self.title_scroll_px,
            title_text_width: self.title_text_width,
            current_accent: self.current_accent,
            light_taskbar: self.light_taskbar,
            hovered: self.hovered_zone,
            pressed: self.pressed_zone,
            is_liked: liked,
            heart_pop: self.heart_pop,
            tab_transition: tab_tr_view,
            has_suspended_sc_tab: !eff.is_soundcloud && self.sc_snap.suspended_for_external,
            hover_t: self.hover_t,
            is_dragging: self.dragging_taskbar || self.dragging_floating,
            lang: self.config.language,
            volume_toast: vol_toast_render,
            status_toast: status_toast_str,
        };

        self.renderer
            .render_and_present(self.hwnd, self.win_pos, &self.layout, &state);
    }

    fn set_visualizer(&mut self, mode: VisualizerMode) {
        self.config.visualizer = mode;
        self.config.save();
        if !self.config.needs_audio_capture() {
            self.vis_snap = AudioVisSnapshot::default();
        }
        self.sync_anim_and_audio();
        self.redraw();
    }

    fn set_theme(&mut self, theme: ColorTheme) {
        self.config.color_theme = theme;
        self.config.save();
        self.redraw();
    }

    fn cmd_play_pause(&self) {
        if self.sc_snap.active_mode {
            self.sc_ctl.send(ScCommand::TogglePlayPause);
        } else {
            self.media_ctl.send(MediaCommand::PlayPause);
        }
    }

    fn cmd_prev(&self) {
        if self.sc_snap.active_mode {
            self.sc_ctl.send(ScCommand::Previous);
        } else {
            self.media_ctl.send(MediaCommand::Previous);
        }
    }

    fn cmd_next(&self) {
        if self.sc_snap.active_mode {
            self.sc_ctl.send(ScCommand::Next);
        } else {
            self.media_ctl.send(MediaCommand::Next);
        }
    }

    fn cmd_seek(&self, ratio: f64) {
        if self.sc_snap.active_mode {
            self.sc_ctl.send(ScCommand::SeekRatio(ratio));
        } else {
            self.media_ctl.send(MediaCommand::SeekRatio(ratio));
        }
    }

    fn handle_menu_command(&mut self, cmd: usize) {
        match cmd {
            0 => {}
            CMD_OPEN_SOUNDCLOUD => self.toggle_soundcloud_flyout(),
            CMD_TOGGLE_LIKE => self.toggle_like_current(),
            CMD_PLAY_PAUSE => self.cmd_play_pause(),
            CMD_PREV => self.cmd_prev(),
            CMD_NEXT => self.cmd_next(),
            CMD_OPEN_PLAYER => {
                if self.sc_snap.active_mode {
                    self.toggle_soundcloud_flyout();
                } else {
                    activate_player_window(&self.smtc_media.source_id, &self.smtc_media.title);
                }
            }
            CMD_VIS_OFF => self.set_visualizer(VisualizerMode::Off),
            CMD_VIS_BARS => self.set_visualizer(VisualizerMode::ClassicBars),
            CMD_VIS_MIRROR => self.set_visualizer(VisualizerMode::MirrorPulse),
            CMD_VIS_RIBBON => self.set_visualizer(VisualizerMode::SodaRibbon),
            CMD_VIS_SCOPE => self.set_visualizer(VisualizerMode::Oscilloscope),
            CMD_VIS_BUBBLES => self.set_visualizer(VisualizerMode::SodaBubbles),

            CMD_THEME_ALBUM => self.set_theme(ColorTheme::AlbumDynamic),
            CMD_THEME_MINT => self.set_theme(ColorTheme::SodaMint),
            CMD_THEME_AURORA => self.set_theme(ColorTheme::AuroraNeon),
            CMD_THEME_SUNSET => self.set_theme(ColorTheme::SunsetGold),
            CMD_THEME_FROST => self.set_theme(ColorTheme::FrostWhite),

            CMD_FX_BASS_PULSE => {
                self.config.bass_cover_pulse = !self.config.bass_cover_pulse;
                self.config.save();
                self.sync_anim_and_audio();
                self.redraw();
            }
            CMD_FX_EDGE_GLOW => {
                self.config.ambient_edge_glow = !self.config.ambient_edge_glow;
                self.config.save();
                self.sync_anim_and_audio();
                self.redraw();
            }
            CMD_FX_VINYL_SPIN => {
                self.config.vinyl_style = !self.config.vinyl_style;
                self.config.save();
                self.sync_anim_and_audio();
                self.redraw();
            }

            CMD_TOGGLE_VISIBLE => {
                self.config.visible = !self.config.visible;
                if !self.config.visible {
                    self.flyout.hide();
                }
                self.config.save();
                self.apply_placement_mode(true);
                self.redraw();
                self.sync_anim_and_audio();
            }
            CMD_SLOT_FAR_LEFT => {
                self.config.embedded_taskbar = true;
                self.config.taskbar_slot = TaskbarSlot::FarLeft;
                self.config.visible = true;
                self.config.save();
                self.apply_placement_mode(true);
                self.redraw();
                self.sync_anim_and_audio();
            }
            CMD_SLOT_NEAR_START => {
                self.config.embedded_taskbar = true;
                self.config.taskbar_slot = TaskbarSlot::NearStart;
                self.config.visible = true;
                self.config.save();
                self.apply_placement_mode(true);
                self.redraw();
                self.sync_anim_and_audio();
            }
            CMD_SLOT_NEAR_TRAY => {
                self.config.embedded_taskbar = true;
                self.config.taskbar_slot = TaskbarSlot::NearTray;
                self.config.visible = true;
                self.config.save();
                self.apply_placement_mode(true);
                self.redraw();
                self.sync_anim_and_audio();
            }
            CMD_MODE_FLOATING => {
                self.config.embedded_taskbar = false;
                self.config.visible = true;
                self.config.save();
                self.apply_placement_mode(true);
                self.redraw();
                self.sync_anim_and_audio();
            }
            CMD_LANG_VI => self.set_language(Language::Vietnamese),
            CMD_LANG_EN => self.set_language(Language::English),
            CMD_LANG_ZH => self.set_language(Language::Chinese),
            CMD_LANG_JA => self.set_language(Language::Japanese),
            CMD_LANG_KO => self.set_language(Language::Korean),
            CMD_TOGGLE_AUTOSTART => {
                let next = !is_autostart_enabled();
                let _ = set_autostart_enabled(next);
            }
            CMD_CHECK_UPDATE => {
                self.updater_ctl.send(UpdateCommand::ManualCheck {
                    repo: self.config.github_repo.clone(),
                    auto_install: self.config.auto_update,
                });
            }
            CMD_INSTALL_UPDATE => {
                if let UpdateState::UpdateAvailable {
                    ref version,
                    ref download_url,
                } = self.updater_snap.state
                {
                    self.updater_ctl.send(UpdateCommand::DownloadAndInstall {
                        version: version.clone(),
                        download_url: download_url.clone(),
                    });
                }
            }
            CMD_TOGGLE_AUTO_UPDATE => {
                self.config.auto_update = !self.config.auto_update;
                self.config.save();
                let t = tr(self.config.language);
                let msg = if self.config.auto_update {
                    t.toast_auto_upd_on.to_string()
                } else {
                    t.toast_auto_upd_off.to_string()
                };
                self.show_status_toast(msg);
            }
            CMD_SET_GITHUB_REPO_CLIPBOARD => {
                let t = tr(self.config.language);
                if let Some(clip) = read_clipboard_text() {
                    if let Some(repo) = normalize_github_repo(&clip) {
                        self.config.github_repo = repo.clone();
                        self.config.save();
                        self.show_status_toast(format!("{} {}", t.toast_repo_saved_prefix, repo));
                        self.updater_ctl.send(UpdateCommand::ManualCheck {
                            repo,
                            auto_install: self.config.auto_update,
                        });
                    } else {
                        self.show_status_toast(t.toast_repo_invalid.to_string());
                    }
                } else {
                    self.show_status_toast(t.toast_clipboard_empty.to_string());
                }
            }
            CMD_SOURCE_AUTO => {
                self.config.preferred_source.clear();
                self.config.save();
                self.auto_resume_sc_at = None;
                self.sc_ctl.send(ScCommand::StopAndYieldToExternal);
                self.media_ctl
                    .send(MediaCommand::SetPreferredSource(String::new()));
            }
            id if (CMD_SOURCE_BASE..CMD_SOURCE_BASE + 50).contains(&id) => {
                let idx = id - CMD_SOURCE_BASE;
                if let Some(sess) = self.smtc_media.sessions.get(idx) {
                    let src = sess.source_id.clone();
                    self.config.preferred_source = src.clone();
                    self.config.save();
                    self.auto_resume_sc_at = None;
                    self.sc_ctl.send(ScCommand::StopAndYieldToExternal);
                    self.media_ctl.send(MediaCommand::SetPreferredSource(src));
                }
            }
            CMD_EXIT => unsafe {
                let _ = DestroyWindow(self.menu_hwnd);
            },
            _ => {}
        }
    }
    fn set_language(&mut self, lang: Language) {
        self.config.language = lang;
        self.config.save();
        self.flyout.set_language(lang);
        let eff = self.effective_media();
        self.tray.sync_media(&eff, lang);
        self.recompute_title_metrics();
        if self.flyout.is_visible {
            self.flyout.render(&self.sc_snap);
        }
        self.show_status_toast(tr(lang).toast_lang_changed.to_string());
    }

    fn show_status_toast(&mut self, msg: String) {
        self.status_toast = Some((msg, Instant::now()));
        self.sync_anim_and_audio();
        self.redraw();
    }

    fn on_updater_event(&mut self) {
        let next = self.updater_ctl.snapshot();
        if next.toast_seq != self.last_updater_toast_seq {
            self.last_updater_toast_seq = next.toast_seq;
            if let Some(ref msg) = next.toast_message {
                self.status_toast = Some((msg.clone(), Instant::now()));
            }
        }
        self.updater_snap = next;
        self.sync_anim_and_audio();
        self.redraw();
    }
}

struct MenuOpenResetGuard;

impl Drop for MenuOpenResetGuard {
    fn drop(&mut self) {
        APP.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(app) = borrow.as_mut() {
                    app.menu_open = false;
                }
            }
        });
    }
}

#[inline]
fn is_any_mouse_button_down() -> bool {
    unsafe {
        ((GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0)
            || ((GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0)
    }
}

unsafe fn open_context_menu_reentrant_safe() {
    let snapshot_opt = APP.with(
        |cell| -> Option<(HWND, HWND, bool, AppConfig, MediaSnapshot, bool, usize, UpdateSnapshot)> {
            let Ok(mut borrow) = cell.try_borrow_mut() else {
                return None;
            };
            let app = borrow.as_mut()?;
            if app.menu_open {
                return None;
            }
            let flyout_hwnd = app.flyout.hwnd;
            let flyout_vis = app.flyout.is_visible;
            if flyout_vis {
                app.flyout.is_visible = false;
            }
            app.menu_open = true;
            let eff = app.effective_media();
            let liked = app.is_current_track_liked(&eff);
            let fav_count = app.sc_snap.favorites.len();
            let upd = app.updater_snap.clone();
            Some((
                app.menu_hwnd,
                flyout_hwnd,
                flyout_vis,
                app.config.clone(),
                eff,
                liked,
                fav_count,
                upd,
            ))
        },
    );

    let Some((menu_hwnd, flyout_hwnd, flyout_vis, cfg, media, liked, fav_count, upd)) =
        snapshot_opt
    else {
        return;
    };

    let _guard = MenuOpenResetGuard;

    if flyout_vis && !flyout_hwnd.0.is_null() {
        let _ = ShowWindow(flyout_hwnd, SW_HIDE);
    }

    let cmd = show_context_menu(menu_hwnd, &cfg, &media, liked, fav_count, &upd);
    drop(_guard);

    if cmd != 0 {
        APP.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(app) = borrow.as_mut() {
                    app.handle_menu_command(cmd);
                }
            }
        });
    }
}

unsafe extern "system" fn bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_RBUTTONUP || msg == WM_CONTEXTMENU {
        let helper = APP.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|b| b.as_ref().map(|a| a.menu_hwnd))
        });
        if let Some(h) = helper {
            // Acquire foreground permission synchronously during live mouse click so TrackPopupMenu never hangs!
            let _ = SetForegroundWindow(h);
            let _ = PostMessageW(h, WM_APP_OPEN_CONTEXT_MENU, WPARAM(0), LPARAM(0));
        }
        return LRESULT(0);
    }

    let handled = APP.with(|cell| -> Option<LRESULT> {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let app = borrow.as_mut()?;

        match msg {
            WM_MOUSEMOVE => {
                let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

                if !app.tracking_mouse_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    app.tracking_mouse_leave = true;
                }

                if app.dragging_taskbar {
                    if !is_any_mouse_button_down() {
                        app.end_taskbar_drag(true);
                        return Some(LRESULT(0));
                    }
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        app.update_taskbar_drag(pt);
                    }
                    return Some(LRESULT(0));
                }

                if app.pending_body_drag && app.config.embedded_taskbar {
                    if !is_any_mouse_button_down() {
                        app.pending_body_drag = false;
                    } else {
                        let mut pt = POINT::default();
                        if GetCursorPos(&mut pt).is_ok() && (pt.x - app.press_screen_pt.x).abs() >= 6
                        {
                            let start_pt = app.press_screen_pt;
                            app.begin_taskbar_drag(start_pt);
                            app.update_taskbar_drag(pt);
                            return Some(LRESULT(0));
                        }
                    }
                }

                if app.dragging_floating && !app.config.embedded_taskbar {
                    if !is_any_mouse_button_down() {
                        app.dragging_floating = false;
                        let _ = ReleaseCapture();
                        app.config.save();
                        return Some(LRESULT(0));
                    }
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        let nx = pt.x - app.drag_offset.x;
                        let ny = pt.y - app.drag_offset.y;
                        if nx != app.win_pos.x || ny != app.win_pos.y {
                            app.win_pos = POINT { x: nx, y: ny };
                            app.config.floating_x = nx;
                            app.config.floating_y = ny;
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                nx,
                                ny,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                            app.redraw();
                        }
                    }
                    return Some(LRESULT(0));
                }

                let can_seek = app.effective_media().can_seek;
                let zone = app.layout.hit_test(mx, my, can_seek, app.bar_hovered);
                let prev_hov = app.hovered_zone;
                let prev_bar = app.bar_hovered;
                app.bar_hovered = zone != HitZone::None;
                let zone = app.layout.hit_test(mx, my, can_seek, app.bar_hovered);
                app.hovered_zone = zone;

                if prev_bar != app.bar_hovered {
                    app.sync_anim_and_audio();
                }
                if !same_zone_kind(prev_hov, zone) || prev_bar != app.bar_hovered {
                    app.redraw();
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                app.tracking_mouse_leave = false;
                if !app.dragging_taskbar && !app.dragging_floating {
                    app.bar_hovered = false;
                    app.hovered_zone = HitZone::None;
                    app.pressed_zone = HitZone::None;
                    app.pending_body_drag = false;
                    app.sync_anim_and_audio();
                    app.redraw();
                }
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                let cursor_id = if app.dragging_taskbar
                    || app.dragging_floating
                    || app.hovered_zone == HitZone::DragGrip
                {
                    IDC_SIZEALL
                } else if matches!(
                    app.hovered_zone,
                    HitZone::Cover
                        | HitZone::Body
                        | HitZone::Prev
                        | HitZone::PlayPause
                        | HitZone::Next
                        | HitZone::Heart
                        | HitZone::SeekBar(_)
                ) {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                if let Ok(cur) = LoadCursorW(None, cursor_id) {
                    SetCursor(cur);
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONDOWN => {
                let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let can_seek = app.effective_media().can_seek;
                let zone = app.layout.hit_test(mx, my, can_seek, true);
                app.bar_hovered = true;
                app.pressed_zone = zone;
                app.sync_anim_and_audio();

                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);

                if app.config.embedded_taskbar {
                    if zone == HitZone::DragGrip {
                        app.begin_taskbar_drag(pt);
                    } else if zone == HitZone::Body {
                        app.pending_body_drag = true;
                        app.press_screen_pt = pt;
                        app.press_win_pos = app.win_pos;
                    } else {
                        app.redraw();
                    }
                } else if zone == HitZone::DragGrip {
                    app.dragging_floating = true;
                    app.drag_offset = POINT {
                        x: pt.x - app.win_pos.x,
                        y: pt.y - app.win_pos.y,
                    };
                    SetCapture(hwnd);
                    app.redraw();
                } else if zone == HitZone::Body {
                    app.pending_body_drag = true;
                    app.press_screen_pt = pt;
                    app.drag_offset = POINT {
                        x: pt.x - app.win_pos.x,
                        y: pt.y - app.win_pos.y,
                    };
                } else {
                    app.redraw();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let was_pending_body = app.pending_body_drag;
                app.pending_body_drag = false;

                if app.dragging_taskbar {
                    app.end_taskbar_drag(true);
                    app.pressed_zone = HitZone::None;
                    return Some(LRESULT(0));
                }

                if app.dragging_floating {
                    app.dragging_floating = false;
                    let _ = ReleaseCapture();
                    app.config.save();
                    app.pressed_zone = HitZone::None;
                    app.redraw();
                    return Some(LRESULT(0));
                }

                let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let can_seek = app.effective_media().can_seek;
                let release_zone = app.layout.hit_test(mx, my, can_seek, app.bar_hovered);
                let pressed = app.pressed_zone;
                app.pressed_zone = HitZone::None;

                if same_zone_kind(pressed, release_zone) {
                    match release_zone {
                        HitZone::Body if was_pending_body => {
                            // Clicking the middle text/body area pops up the SoundCloud Mini Flyout!
                            app.toggle_soundcloud_flyout();
                            return Some(LRESULT(0));
                        }
                        HitZone::Cover => {
                            if app.sc_snap.active_mode {
                                app.toggle_soundcloud_flyout();
                            } else {
                                activate_player_window(
                                    &app.smtc_media.source_id,
                                    &app.smtc_media.title,
                                );
                            }
                        }
                        HitZone::Prev => app.cmd_prev(),
                        HitZone::PlayPause => app.cmd_play_pause(),
                        HitZone::Next => app.cmd_next(),
                        HitZone::Heart => app.toggle_like_current(),
                        HitZone::SeekBar(ratio) => app.cmd_seek(ratio),
                        _ => {}
                    }
                }
                app.redraw();
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                if app.dragging_taskbar {
                    app.dragging_taskbar = false;
                    app.hide_drop_previews();
                    if !app.attached_tray_hwnd.0.is_null() {
                        app.update_taskbar_geometry(app.attached_tray_hwnd, true);
                    }
                }
                app.dragging_floating = false;
                app.pending_body_drag = false;
                Some(LRESULT(0))
            }
            WM_LBUTTONDBLCLK => {
                let mx = (lparam.0 & 0xFFFF) as i16 as f32;
                let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let can_seek = app.effective_media().can_seek;
                let zone = app.layout.hit_test(mx, my, can_seek, app.bar_hovered);
                if zone == HitZone::Cover && !app.sc_snap.active_mode {
                    activate_player_window(&app.smtc_media.source_id, &app.smtc_media.title);
                }
                Some(LRESULT(0))
            }
            WM_MBUTTONUP => {
                if let Some((vol, muted)) = audio::toggle_master_mute() {
                    app.volume_toast = Some((vol, muted, Instant::now()));
                    app.sync_anim_and_audio();
                    app.redraw();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta_raw = ((wparam.0 >> 16) & 0xFFFF) as i16;
                let steps = (delta_raw as f32) / (WHEEL_DELTA as f32);
                if steps.abs() > 0.01 {
                    if let Some((vol, muted)) = audio::adjust_master_volume(steps * 0.03) {
                        app.volume_toast = Some((vol, muted, Instant::now()));
                        app.sync_anim_and_audio();
                        app.redraw();
                    }
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    if let Some(res) = handled {
        res
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn helper_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_APP_OPEN_CONTEXT_MENU {
        open_context_menu_reentrant_safe();
        return LRESULT(0);
    }

    if msg == WM_TRAYICON {
        let event = (lparam.0 & 0xFFFF) as u32;
        if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
            let _ = SetForegroundWindow(hwnd);
            let _ = PostMessageW(hwnd, WM_APP_OPEN_CONTEXT_MENU, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        } else if event == WM_LBUTTONUP {
            APP.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut() {
                    if let Some(app) = borrow.as_mut() {
                        if !app.config.visible {
                            app.config.visible = true;
                            app.config.save();
                            app.apply_placement_mode(true);
                            app.redraw();
                            app.sync_anim_and_audio();
                        } else {
                            app.toggle_soundcloud_flyout();
                        }
                    }
                }
            });
            return LRESULT(0);
        }
    }

    let handled = APP.with(|cell| -> Option<LRESULT> {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let app = borrow.as_mut()?;

        if app.msg_taskbar_created != 0 && msg == app.msg_taskbar_created {
            app.tray.re_add(app.config.language);
            app.attached_tray_hwnd = HWND::default();
            app.preview_attached_tray = HWND::default();
            app.apply_placement_mode(true);
            app.redraw();
            return Some(LRESULT(0));
        }

        match msg {
            WM_APP_MEDIA_UPDATED => {
                app.on_smtc_media_updated();
                Some(LRESULT(0))
            }
            WM_APP_SC_UPDATED => {
                app.on_sc_updated();
                Some(LRESULT(0))
            }
            WM_APP_UPDATER_EVENT => {
                app.on_updater_event();
                Some(LRESULT(0))
            }
            WM_APP_UPDATER_RESTART => {
                let _ = DestroyWindow(hwnd);
                Some(LRESULT(0))
            }
            WM_APP_SHOW_EXISTING => {
                if !app.config.visible {
                    app.config.visible = true;
                    app.config.save();
                }
                app.apply_placement_mode(true);
                app.redraw();
                app.sync_anim_and_audio();
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_ANIM_ID => app.on_anim_tick(),
                    TIMER_HEARTBEAT_ID => app.on_heartbeat_tick(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_DPICHANGED | WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
                app.light_taskbar = is_system_taskbar_light_theme();
                app.apply_placement_mode(false);
                app.redraw();
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                if app.anim_timer_running {
                    let _ = KillTimer(hwnd, TIMER_ANIM_ID);
                    app.anim_timer_running = false;
                }
                let _ = KillTimer(hwnd, TIMER_HEARTBEAT_ID);
                if !app.flyout.hwnd.0.is_null() {
                    let _ = DestroyWindow(app.flyout.hwnd);
                }
                for &ph in &app.preview_hwnds {
                    if !ph.0.is_null() {
                        let _ = DestroyWindow(ph);
                    }
                }
                if !app.hwnd.0.is_null() {
                    let _ = DestroyWindow(app.hwnd);
                }
                PostQuitMessage(0);
                Some(LRESULT(0))
            }
            _ => None,
        }
    });

    if let Some(res) = handled {
        res
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn flyout_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = APP.with(|cell| -> Option<LRESULT> {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        let app = borrow.as_mut()?;
        let media_ctl = &app.media_ctl;
        let sc_ctl = &app.sc_ctl;
        let sc_snap = &app.sc_snap;
        let mut new_shuffle: Option<bool> = None;
        let mut started_sc = false;
        let res = {
            let mut pause_ext = || {
                started_sc = true;
                media_ctl.send(MediaCommand::PauseIfPlaying);
            };
            let mut save_shuf = |shuf: bool| {
                new_shuffle = Some(shuf);
            };
            app.flyout.handle_wnd_msg(
                msg,
                wparam,
                lparam,
                sc_ctl,
                sc_snap,
                &mut pause_ext,
                &mut save_shuf,
            )
        };
        if started_sc {
            app.auto_resume_sc_at = None;
            app.sc_user_started_at = Some(Instant::now());
        }
        if let Some(shuf) = new_shuffle {
            app.config.sc_shuffle = shuf;
            app.config.save();
        }
        res
    });

    if let Some(res) = handled {
        res
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn preview_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn same_zone_kind(a: HitZone, b: HitZone) -> bool {
    matches!(
        (a, b),
        (HitZone::None, HitZone::None)
            | (HitZone::DragGrip, HitZone::DragGrip)
            | (HitZone::Cover, HitZone::Cover)
            | (HitZone::Prev, HitZone::Prev)
            | (HitZone::PlayPause, HitZone::PlayPause)
            | (HitZone::Next, HitZone::Next)
            | (HitZone::Heart, HitZone::Heart)
            | (HitZone::SeekBar(_), HitZone::SeekBar(_))
            | (HitZone::Body, HitZone::Body)
    )
}

/// Cross-Windows 10/11 DPI scale query with GDI `LOGPIXELSX` fallback for older Win10 builds
unsafe fn safe_window_scale(hwnd: HWND) -> f32 {
    let dpi = if !hwnd.0.is_null() {
        GetDpiForWindow(hwnd)
    } else {
        0
    };
    if dpi >= 72 {
        return (dpi as f32 / 96.0).clamp(1.0, 3.5);
    }
    let hdc = GetDC(None);
    if !hdc.is_invalid() {
        let log_dpi = GetDeviceCaps(hdc, LOGPIXELSX);
        let _ = ReleaseDC(None, hdc);
        if log_dpi >= 72 {
            return (log_dpi as f32 / 96.0).clamp(1.0, 3.5);
        }
    }
    1.0
}
