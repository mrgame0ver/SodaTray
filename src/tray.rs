use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetAncestor, GetCursorPos, PostMessageW,
    SetForegroundWindow, TrackPopupMenu, GA_ROOT, HICON, HMENU, MF_CHECKED, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

use crate::config::{is_autostart_enabled, AppConfig, ColorTheme, TaskbarSlot, VisualizerMode};
use crate::i18n::{tr, Language};
use crate::media::MediaSnapshot;
use crate::updater::{
    resolve_effective_github_repo, UpdateSnapshot, UpdateState, CURRENT_VERSION,
};

pub const WM_TRAYICON: u32 = WM_APP + 1;
const TRAY_UID: u32 = 2026;

pub const CMD_PLAY_PAUSE: usize = 1001;
pub const CMD_PREV: usize = 1002;
pub const CMD_NEXT: usize = 1003;
pub const CMD_OPEN_PLAYER: usize = 1004;
pub const CMD_OPEN_SOUNDCLOUD: usize = 1005;
pub const CMD_TOGGLE_LIKE: usize = 1006;

pub const CMD_TOGGLE_VISIBLE: usize = 1010;
pub const CMD_SLOT_FAR_LEFT: usize = 1011;
pub const CMD_SLOT_NEAR_START: usize = 1012;
pub const CMD_SLOT_NEAR_TRAY: usize = 1013;
pub const CMD_MODE_FLOATING: usize = 1014;
pub const CMD_TOGGLE_AUTOSTART: usize = 1017;
pub const CMD_CHECK_UPDATE: usize = 1020;
pub const CMD_INSTALL_UPDATE: usize = 1021;
pub const CMD_TOGGLE_AUTO_UPDATE: usize = 1022;
pub const CMD_SET_GITHUB_REPO_CLIPBOARD: usize = 1023;
pub const CMD_EXIT: usize = 1099;

// Visualizer modes
pub const CMD_VIS_OFF: usize = 1100;
pub const CMD_VIS_BARS: usize = 1101;
pub const CMD_VIS_MIRROR: usize = 1102;
pub const CMD_VIS_RIBBON: usize = 1103;
pub const CMD_VIS_SCOPE: usize = 1104;
pub const CMD_VIS_BUBBLES: usize = 1105;

// Color themes
pub const CMD_THEME_ALBUM: usize = 1200;
pub const CMD_THEME_MINT: usize = 1201;
pub const CMD_THEME_AURORA: usize = 1202;
pub const CMD_THEME_SUNSET: usize = 1203;
pub const CMD_THEME_FROST: usize = 1204;

// Extra Taskbar Effects
pub const CMD_FX_BASS_PULSE: usize = 1301;
pub const CMD_FX_EDGE_GLOW: usize = 1302;
pub const CMD_FX_VINYL_SPIN: usize = 1303;

// Language selector
pub const CMD_LANG_VI: usize = 1400;
pub const CMD_LANG_EN: usize = 1401;
pub const CMD_LANG_ZH: usize = 1402;
pub const CMD_LANG_JA: usize = 1403;
pub const CMD_LANG_KO: usize = 1404;

// Audio source selector
pub const CMD_SOURCE_AUTO: usize = 2000;
pub const CMD_SOURCE_BASE: usize = 2001; // 2001..2050

pub struct TrayIcon {
    hwnd: HWND,
    hicon: HICON,
    added: bool,
    last_tip: String,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, hicon: HICON, lang: Language) -> Self {
        let mut t = Self {
            hwnd,
            hicon,
            added: false,
            last_tip: String::new(),
        };
        t.update_tooltip(tr(lang).tray_default_tip);
        t
    }

    pub fn re_add(&mut self, lang: Language) {
        self.added = false;
        let tip = if self.last_tip.is_empty() {
            tr(lang).tray_default_tip.to_string()
        } else {
            self.last_tip.clone()
        };
        self.last_tip.clear();
        self.update_tooltip(&tip);
    }

    pub fn sync_media(&mut self, media: &MediaSnapshot, lang: Language) {
        let tip = if media.has_session {
            let state_icon = if media.is_playing { "▶" } else { "⏸" };
            format!("SodaTray {} {} - {}", state_icon, media.title, media.artist)
        } else {
            tr(lang).tray_idle_tip.to_string()
        };
        self.update_tooltip(&tip);
    }

    pub fn update_tooltip(&mut self, tooltip: &str) {
        if self.added && self.last_tip == tooltip {
            return;
        }
        self.last_tip = tooltip.to_string();

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: self.hicon,
            ..Default::default()
        };

        let mut wide: Vec<u16> = tooltip.encode_utf16().collect();
        let max_len = nid.szTip.len() - 1;
        if wide.len() > max_len {
            wide.truncate(max_len);
        }
        for (i, c) in wide.into_iter().enumerate() {
            nid.szTip[i] = c;
        }

        unsafe {
            if !self.added {
                self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            } else if !Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() {
                self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            }
        }
    }

    pub fn remove(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}

unsafe fn add_item(menu: HMENU, id: usize, label: &str, checked: bool, enabled: bool) {
    let mut flags = MF_STRING;
    flags |= if checked { MF_CHECKED } else { MF_UNCHECKED };
    if !enabled {
        flags |= MF_GRAYED;
    }
    let escaped = escape_win32_amp(label);
    let w = to_wide(&escaped);
    let _ = AppendMenuW(menu, flags, id, PCWSTR(w.as_ptr()));
}

unsafe fn add_submenu(parent: HMENU, sub: HMENU, label: &str) {
    let escaped = escape_win32_amp(label);
    let w = to_wide(&escaped);
    let _ = AppendMenuW(parent, MF_POPUP, sub.0 as usize, PCWSTR(w.as_ptr()));
}

fn escape_win32_amp(s: &str) -> String {
    if s.contains('&') {
        s.replace('&', "&&")
    } else {
        s.to_string()
    }
}

/// IMPORTANT: Must be called WITHOUT holding `APP` RefCell borrow!
pub fn show_context_menu(
    menu_owner_hwnd: HWND,
    cfg: &AppConfig,
    media: &MediaSnapshot,
    current_liked: bool,
    fav_count: usize,
    upd: &UpdateSnapshot,
) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return 0;
        };
        let t = tr(cfg.language);

        // 1. Header / Transport Quick Controls
        let header = if media.has_session {
            let short_title = truncate_chars(&media.title, 30);
            format!("♪ {} ({})", short_title, media.source_name)
        } else {
            t.menu_no_player.to_string()
        };
        add_item(menu, CMD_OPEN_PLAYER, &header, false, media.has_session);

        let sc_label = format!("{} (♥ {})", t.menu_soundcloud_prefix, fav_count);
        add_item(menu, CMD_OPEN_SOUNDCLOUD, &sc_label, false, true);

        if media.has_session {
            let pp_label = if media.is_playing {
                t.menu_pause
            } else {
                t.menu_resume
            };
            add_item(menu, CMD_PLAY_PAUSE, pp_label, false, true);
            add_item(menu, CMD_PREV, t.menu_prev, false, true);
            add_item(menu, CMD_NEXT, t.menu_next, false, true);
            let like_label = if current_liked {
                t.menu_unlike
            } else {
                t.menu_like
            };
            add_item(menu, CMD_TOGGLE_LIKE, like_label, current_liked, true);
            if !media.is_soundcloud {
                add_item(menu, CMD_OPEN_PLAYER, t.menu_open_player_wnd, false, true);
            }
        }

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        // 2. Real-time Audio Visualizer Submenu (100% pure single-language labels!)
        if let Ok(vis_menu) = CreatePopupMenu() {
            add_item(
                vis_menu,
                CMD_VIS_OFF,
                t.vis_off,
                cfg.visualizer == VisualizerMode::Off,
                true,
            );
            let _ = AppendMenuW(vis_menu, MF_SEPARATOR, 0, None);
            add_item(
                vis_menu,
                CMD_VIS_BARS,
                t.vis_bars,
                cfg.visualizer == VisualizerMode::ClassicBars,
                true,
            );
            add_item(
                vis_menu,
                CMD_VIS_MIRROR,
                t.vis_mirror,
                cfg.visualizer == VisualizerMode::MirrorPulse,
                true,
            );
            add_item(
                vis_menu,
                CMD_VIS_RIBBON,
                t.vis_ribbon,
                cfg.visualizer == VisualizerMode::SodaRibbon,
                true,
            );
            add_item(
                vis_menu,
                CMD_VIS_SCOPE,
                t.vis_scope,
                cfg.visualizer == VisualizerMode::Oscilloscope,
                true,
            );
            add_item(
                vis_menu,
                CMD_VIS_BUBBLES,
                t.vis_bubbles,
                cfg.visualizer == VisualizerMode::SodaBubbles,
                true,
            );
            add_submenu(menu, vis_menu, t.sub_visualizer);
        }

        // 3. Color Palette Submenu (100% pure single-language labels!)
        if let Ok(col_menu) = CreatePopupMenu() {
            add_item(
                col_menu,
                CMD_THEME_ALBUM,
                t.col_album,
                cfg.color_theme == ColorTheme::AlbumDynamic,
                true,
            );
            add_item(
                col_menu,
                CMD_THEME_MINT,
                t.col_mint,
                cfg.color_theme == ColorTheme::SodaMint,
                true,
            );
            add_item(
                col_menu,
                CMD_THEME_AURORA,
                t.col_aurora,
                cfg.color_theme == ColorTheme::AuroraNeon,
                true,
            );
            add_item(
                col_menu,
                CMD_THEME_SUNSET,
                t.col_sunset,
                cfg.color_theme == ColorTheme::SunsetGold,
                true,
            );
            add_item(
                col_menu,
                CMD_THEME_FROST,
                t.col_frost,
                cfg.color_theme == ColorTheme::FrostWhite,
                true,
            );
            add_submenu(menu, col_menu, t.sub_colors);
        }

        // 4. Taskbar Dynamic Effects Submenu
        if let Ok(fx_menu) = CreatePopupMenu() {
            add_item(
                fx_menu,
                CMD_FX_BASS_PULSE,
                t.fx_bass_pulse,
                cfg.bass_cover_pulse,
                true,
            );
            add_item(
                fx_menu,
                CMD_FX_EDGE_GLOW,
                t.fx_edge_glow,
                cfg.ambient_edge_glow,
                true,
            );
            let _ = AppendMenuW(fx_menu, MF_SEPARATOR, 0, None);
            add_item(
                fx_menu,
                CMD_FX_VINYL_SPIN,
                t.fx_vinyl,
                cfg.vinyl_style,
                true,
            );
            add_submenu(menu, fx_menu, t.sub_effects);
        }

        // 5. Media Source Selector Submenu
        if let Ok(src_menu) = CreatePopupMenu() {
            add_item(
                src_menu,
                CMD_SOURCE_AUTO,
                t.src_auto,
                cfg.preferred_source.is_empty(),
                true,
            );

            if !media.sessions.is_empty() {
                let _ = AppendMenuW(src_menu, MF_SEPARATOR, 0, None);
                for (idx, sess) in media.sessions.iter().take(40).enumerate() {
                    let checked = cfg
                        .preferred_source
                        .eq_ignore_ascii_case(&sess.source_id);
                    let tag = if sess.is_playing {
                        t.src_playing_tag
                    } else {
                        ""
                    };
                    let item_text = format!("{}{}", sess.display_name, tag);
                    add_item(src_menu, CMD_SOURCE_BASE + idx, &item_text, checked, true);
                }
            }
            add_submenu(menu, src_menu, t.sub_sources);
        }

        // 6. Position & Visibility Submenu
        if let Ok(pos_menu) = CreatePopupMenu() {
            add_item(pos_menu, CMD_TOGGLE_VISIBLE, t.pos_show_bar, cfg.visible, true);
            let _ = AppendMenuW(pos_menu, MF_SEPARATOR, 0, None);
            add_item(
                pos_menu,
                CMD_SLOT_FAR_LEFT,
                t.pos_far_left,
                cfg.embedded_taskbar && cfg.taskbar_slot == TaskbarSlot::FarLeft,
                true,
            );
            add_item(
                pos_menu,
                CMD_SLOT_NEAR_START,
                t.pos_near_start,
                cfg.embedded_taskbar && cfg.taskbar_slot == TaskbarSlot::NearStart,
                true,
            );
            add_item(
                pos_menu,
                CMD_SLOT_NEAR_TRAY,
                t.pos_near_tray,
                cfg.embedded_taskbar && cfg.taskbar_slot == TaskbarSlot::NearTray,
                true,
            );
            add_item(
                pos_menu,
                CMD_MODE_FLOATING,
                t.pos_floating,
                !cfg.embedded_taskbar,
                true,
            );
            add_submenu(menu, pos_menu, t.sub_position);
        }

        // 7. Language Selector Submenu (Default = Tiếng Việt)
        if let Ok(lang_menu) = CreatePopupMenu() {
            add_item(
                lang_menu,
                CMD_LANG_VI,
                "Tiếng Việt",
                cfg.language == Language::Vietnamese,
                true,
            );
            add_item(
                lang_menu,
                CMD_LANG_EN,
                "English",
                cfg.language == Language::English,
                true,
            );
            add_item(
                lang_menu,
                CMD_LANG_ZH,
                "中文 (简体)",
                cfg.language == Language::Chinese,
                true,
            );
            add_item(
                lang_menu,
                CMD_LANG_JA,
                "日本語",
                cfg.language == Language::Japanese,
                true,
            );
            add_item(
                lang_menu,
                CMD_LANG_KO,
                "한국어",
                cfg.language == Language::Korean,
                true,
            );
            add_submenu(menu, lang_menu, t.sub_language);
        }

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        // 8. GitHub Auto-Updater Submenu + Quick Install Banner
        if let UpdateState::UpdateAvailable { ref version, .. } = upd.state {
            let banner = format!("{} v{}", t.upd_install_now_prefix, version);
            add_item(menu, CMD_INSTALL_UPDATE, &banner, false, true);
        }

        if let Ok(upd_menu) = CreatePopupMenu() {
            let busy = matches!(
                upd.state,
                UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Applying { .. }
            );
            if let UpdateState::UpdateAvailable { ref version, .. } = upd.state {
                let install_lbl = format!("{} v{}", t.upd_install_now_prefix, version);
                add_item(upd_menu, CMD_INSTALL_UPDATE, &install_lbl, false, true);
                let _ = AppendMenuW(upd_menu, MF_SEPARATOR, 0, None);
            }

            let check_lbl = match upd.state {
                UpdateState::Checking => t.upd_checking.to_string(),
                UpdateState::Downloading { ref version } => {
                    format!("{} v{}...", t.upd_downloading_prefix, version)
                }
                UpdateState::Applying { ref version } => {
                    format!("{} v{}...", t.upd_applying_prefix, version)
                }
                _ => format!("{} (v{})", t.upd_check_now_prefix, CURRENT_VERSION),
            };
            add_item(upd_menu, CMD_CHECK_UPDATE, &check_lbl, false, !busy);

            add_item(
                upd_menu,
                CMD_TOGGLE_AUTO_UPDATE,
                t.upd_auto_toggle,
                cfg.auto_update,
                true,
            );

            let _ = AppendMenuW(upd_menu, MF_SEPARATOR, 0, None);
            let eff_repo = resolve_effective_github_repo(&cfg.github_repo);
            let repo_lbl = if eff_repo.is_empty() {
                t.upd_set_repo_empty.to_string()
            } else {
                format!("{} ({})", t.upd_set_repo_cur_prefix, eff_repo)
            };
            add_item(upd_menu, CMD_SET_GITHUB_REPO_CLIPBOARD, &repo_lbl, false, true);

            let sub_title = match upd.state {
                UpdateState::UpdateAvailable { .. } => t.upd_new_badge_fmt.to_string(),
                _ => format!("{} (v{})", t.sub_update_prefix, CURRENT_VERSION),
            };
            add_submenu(menu, upd_menu, &sub_title);
        }

        add_item(
            menu,
            CMD_TOGGLE_AUTOSTART,
            t.menu_autostart,
            is_autostart_enabled(),
            true,
        );
        add_item(menu, CMD_EXIT, t.menu_exit, false, true);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);

        let fg_hwnd = {
            let root = GetAncestor(menu_owner_hwnd, GA_ROOT);
            if root.0.is_null() {
                menu_owner_hwnd
            } else {
                root
            }
        };
        let _ = SetForegroundWindow(fg_hwnd);

        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            menu_owner_hwnd,
            None,
        );

        let _ = PostMessageW(menu_owner_hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        if selected.0 > 0 {
            selected.0 as usize
        } else {
            0
        }
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
