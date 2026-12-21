use std::fs;
use std::path::PathBuf;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};

use crate::i18n::Language;

const RUN_REG_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_REG_VALUE_NAME: PCWSTR = w!("SodaTray");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarSlot {
    FarLeft,
    NearStart,
    NearTray,
}

impl TaskbarSlot {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskbarSlot::FarLeft => "far_left",
            TaskbarSlot::NearStart => "near_start",
            TaskbarSlot::NearTray => "right",
        }
    }

    pub fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("right") || s.eq_ignore_ascii_case("near_tray") {
            TaskbarSlot::NearTray
        } else if s.eq_ignore_ascii_case("near_start") {
            TaskbarSlot::NearStart
        } else {
            TaskbarSlot::FarLeft
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualizerMode {
    Off,
    ClassicBars,
    MirrorPulse,
    SodaRibbon,
    Oscilloscope,
    SodaBubbles,
}

impl VisualizerMode {
    pub fn as_str(self) -> &'static str {
        match self {
            VisualizerMode::Off => "off",
            VisualizerMode::ClassicBars => "bars",
            VisualizerMode::MirrorPulse => "mirror",
            VisualizerMode::SodaRibbon => "ribbon",
            VisualizerMode::Oscilloscope => "scope",
            VisualizerMode::SodaBubbles => "bubbles",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "off" | "none" => VisualizerMode::Off,
            "bars" | "spectrum" => VisualizerMode::ClassicBars,
            "mirror" | "pulse" => VisualizerMode::MirrorPulse,
            "ribbon" | "silk" | "wave" => VisualizerMode::SodaRibbon,
            "scope" | "oscilloscope" => VisualizerMode::Oscilloscope,
            "bubbles" | "particles" => VisualizerMode::SodaBubbles,
            _ => VisualizerMode::ClassicBars,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorTheme {
    AlbumDynamic,
    SodaMint,
    AuroraNeon,
    SunsetGold,
    FrostWhite,
}

impl ColorTheme {
    pub fn as_str(self) -> &'static str {
        match self {
            ColorTheme::AlbumDynamic => "album",
            ColorTheme::SodaMint => "mint",
            ColorTheme::AuroraNeon => "aurora",
            ColorTheme::SunsetGold => "sunset",
            ColorTheme::FrostWhite => "frost",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "album" | "dynamic" => ColorTheme::AlbumDynamic,
            "mint" | "soda" => ColorTheme::SodaMint,
            "aurora" | "neon" => ColorTheme::AuroraNeon,
            "sunset" | "gold" => ColorTheme::SunsetGold,
            "frost" | "white" => ColorTheme::FrostWhite,
            _ => ColorTheme::AlbumDynamic,
        }
    }

    /// Returns primary and secondary RGB colors (0.0 ..= 1.0) for gradients & visualizers
    pub fn palette_pair(self, album_accent: (f32, f32, f32)) -> ((f32, f32, f32), (f32, f32, f32)) {
        match self {
            ColorTheme::AlbumDynamic => {
                let (r, g, b) = album_accent;
                // Generate a harmonious shifted secondary gradient stop
                let sec = (
                    (r * 0.65 + b * 0.35 + 0.12).clamp(0.0, 1.0),
                    (g * 0.80 + r * 0.20 + 0.10).clamp(0.0, 1.0),
                    (b * 0.75 + g * 0.25 + 0.15).clamp(0.0, 1.0),
                );
                ((r, g, b), sec)
            }
            ColorTheme::SodaMint => ((0.00, 0.94, 0.62), (0.00, 0.78, 1.00)),
            ColorTheme::AuroraNeon => ((0.68, 0.36, 0.98), (0.22, 0.82, 0.98)),
            ColorTheme::SunsetGold => ((1.00, 0.40, 0.44), (1.00, 0.84, 0.24)),
            ColorTheme::FrostWhite => ((0.94, 0.96, 1.00), (0.72, 0.80, 0.92)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub visible: bool,
    pub embedded_taskbar: bool,
    pub taskbar_slot: TaskbarSlot,
    pub visualizer: VisualizerMode,
    pub color_theme: ColorTheme,
    pub bass_cover_pulse: bool,
    pub ambient_edge_glow: bool,
    pub vinyl_style: bool,
    pub sc_shuffle: bool,
    pub auto_update: bool,
    pub github_repo: String,
    pub language: Language,
    pub preferred_source: String,
    pub floating_x: i32,
    pub floating_y: i32,
    pub bar_width_logical: i32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            visible: true,
            embedded_taskbar: true,
            taskbar_slot: TaskbarSlot::FarLeft,
            visualizer: VisualizerMode::ClassicBars,
            color_theme: ColorTheme::AlbumDynamic,
            bass_cover_pulse: true,
            ambient_edge_glow: true,
            vinyl_style: false,
            sc_shuffle: false,
            auto_update: true,
            github_repo: String::new(),
            language: Language::Vietnamese,
            preferred_source: String::new(),
            floating_x: -1,
            floating_y: -1,
            bar_width_logical: 374,
        }
    }
}

impl AppConfig {
    pub fn needs_audio_capture(&self) -> bool {
        self.visualizer != VisualizerMode::Off || self.bass_cover_pulse || self.ambient_edge_glow
    }

    pub fn config_path() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let dir = PathBuf::from(appdata).join("SodaTray");
            let _ = fs::create_dir_all(&dir);
            return dir.join("config.json");
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                return parent.join("sodatray_config.json");
            }
        }
        PathBuf::from("sodatray_config.json")
    }

    pub fn load() -> Self {
        let mut cfg = Self::default();
        let path = Self::config_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return cfg;
        };

        for line in raw.lines() {
            let trimmed = line.trim().trim_end_matches(',');
            let Some((k, v)) = trimmed.split_once(':') else {
                continue;
            };
            let key = k.trim().trim_matches('"');
            let val = v.trim();
            match key {
                "visible" => cfg.visible = val == "true",
                "embedded_taskbar" => cfg.embedded_taskbar = val == "true",
                "taskbar_slot" => {
                    cfg.taskbar_slot = TaskbarSlot::from_str(&unescape_json_str(val));
                }
                "visualizer" => {
                    cfg.visualizer = VisualizerMode::from_str(&unescape_json_str(val));
                }
                "color_theme" => {
                    cfg.color_theme = ColorTheme::from_str(&unescape_json_str(val));
                }
                "bass_cover_pulse" => cfg.bass_cover_pulse = val == "true",
                "ambient_edge_glow" => cfg.ambient_edge_glow = val == "true",
                "vinyl_style" => cfg.vinyl_style = val == "true",
                "sc_shuffle" => cfg.sc_shuffle = val == "true",
                "auto_update" => cfg.auto_update = val == "true",
                "github_repo" => {
                    cfg.github_repo = unescape_json_str(val);
                }
                "language" => {
                    cfg.language = Language::from_code(&unescape_json_str(val));
                }
                "preferred_source" => {
                    cfg.preferred_source = unescape_json_str(val);
                }
                "floating_x" => {
                    if let Ok(n) = val.parse::<i32>() {
                        cfg.floating_x = n;
                    }
                }
                "floating_y" => {
                    if let Ok(n) = val.parse::<i32>() {
                        cfg.floating_y = n;
                    }
                }
                "bar_width_logical" => {
                    if let Ok(n) = val.parse::<i32>() {
                        cfg.bar_width_logical = n.clamp(240, 440);
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    pub fn save(&self) {
        let json = format!(
            "{{\n  \"visible\": {},\n  \"embedded_taskbar\": {},\n  \"taskbar_slot\": \"{}\",\n  \"visualizer\": \"{}\",\n  \"color_theme\": \"{}\",\n  \"bass_cover_pulse\": {},\n  \"ambient_edge_glow\": {},\n  \"vinyl_style\": {},\n  \"sc_shuffle\": {},\n  \"auto_update\": {},\n  \"github_repo\": \"{}\",\n  \"language\": \"{}\",\n  \"preferred_source\": \"{}\",\n  \"floating_x\": {},\n  \"floating_y\": {},\n  \"bar_width_logical\": {}\n}}\n",
            self.visible,
            self.embedded_taskbar,
            self.taskbar_slot.as_str(),
            self.visualizer.as_str(),
            self.color_theme.as_str(),
            self.bass_cover_pulse,
            self.ambient_edge_glow,
            self.vinyl_style,
            self.sc_shuffle,
            self.auto_update,
            escape_json_str(&self.github_repo),
            self.language.as_code(),
            escape_json_str(&self.preferred_source),
            self.floating_x,
            self.floating_y,
            self.bar_width_logical
        );
        let _ = fs::write(Self::config_path(), json);
    }
}

fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn unescape_json_str(raw: &str) -> String {
    let inner = raw.trim().trim_matches('"');
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn is_system_taskbar_light_theme() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_READ, &mut hkey) != ERROR_SUCCESS {
            return false;
        }
        let mut val: u32 = 0;
        let mut len: u32 = std::mem::size_of::<u32>() as u32;
        let status = RegQueryValueExW(
            hkey,
            w!("SystemUsesLightTheme"),
            None,
            None,
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut len),
        );
        let _ = RegCloseKey(hkey);
        status == ERROR_SUCCESS && val != 0
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsTaskbarPrefs {
    /// `Some(true)` = Windows 11 Center alignment, `Some(false)` = Left alignment, `None` = key absent (Win10 Left or Win11 default Center)
    pub alignment_centered: Option<bool>,
    /// True if Windows 11 far-left Weather/Widgets button (`TaskbarDa`) is enabled
    pub widgets_enabled: bool,
}

pub fn read_windows_taskbar_prefs() -> WindowsTaskbarPrefs {
    unsafe {
        let mut hkey = HKEY::default();
        let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_READ, &mut hkey) != ERROR_SUCCESS {
            return WindowsTaskbarPrefs::default();
        }

        let read_dword = |name: PCWSTR| -> Option<u32> {
            let mut val: u32 = 0;
            let mut len: u32 = std::mem::size_of::<u32>() as u32;
            let st = RegQueryValueExW(
                hkey,
                name,
                None,
                None,
                Some(&mut val as *mut u32 as *mut u8),
                Some(&mut len),
            );
            if st == ERROR_SUCCESS {
                Some(val)
            } else {
                None
            }
        };

        let alignment_centered = read_dword(w!("TaskbarAl")).map(|v| v != 0);
        let widgets_enabled = read_dword(w!("TaskbarDa")).map(|v| v != 0).unwrap_or(false);

        let _ = RegCloseKey(hkey);
        WindowsTaskbarPrefs {
            alignment_centered,
            widgets_enabled,
        }
    }
}

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_REG_SUBKEY, 0, KEY_READ, &mut hkey) != ERROR_SUCCESS
        {
            return false;
        }
        let mut data_len: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            RUN_REG_VALUE_NAME,
            None,
            None,
            None,
            Some(&mut data_len),
        );
        let _ = RegCloseKey(hkey);
        status == ERROR_SUCCESS && data_len > 2
    }
}

pub fn set_autostart_enabled(enable: bool) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_REG_SUBKEY,
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        ) != ERROR_SUCCESS
        {
            return false;
        }

        let ok = if enable {
            if let Ok(exe) = std::env::current_exe() {
                let quoted = format!("\"{}\"", exe.display());
                let mut wide: Vec<u16> = quoted.encode_utf16().collect();
                wide.push(0);
                let bytes =
                    std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                RegSetValueExW(hkey, RUN_REG_VALUE_NAME, 0, REG_SZ, Some(bytes)) == ERROR_SUCCESS
            } else {
                false
            }
        } else {
            let res = RegDeleteValueW(hkey, RUN_REG_VALUE_NAME);
            res == ERROR_SUCCESS || !is_autostart_enabled()
        };

        let _ = RegCloseKey(hkey);
        ok
    }
}
