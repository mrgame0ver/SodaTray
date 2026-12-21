use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::core::PWSTR;
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs, SessionsChangedEventArgs, TimelinePropertiesChangedEventArgs,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICFormatConverter,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW,
    SetForegroundWindow, ShowWindow, GWL_EXSTYLE, SW_RESTORE, WM_APP, WS_EX_TOOLWINDOW,
};

pub const WM_APP_MEDIA_UPDATED: u32 = WM_APP + 10;
pub const ALBUM_ART_SIZE: u32 = 128;

#[derive(Debug, Clone)]
pub struct SessionEntry {
    pub source_id: String,
    pub display_name: String,
    pub is_playing: bool,
}

#[derive(Clone)]
pub struct AlbumArtData {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA32 pixels (ALBUM_ART_SIZE x ALBUM_ART_SIZE x 4)
    pub pbgra: Arc<Vec<u8>>,
    /// Vibrant accent RGB extracted from the cover
    pub accent_rgb: (u8, u8, u8),
}

#[derive(Clone)]
pub struct MediaSnapshot {
    pub has_session: bool,
    pub is_soundcloud: bool,
    pub soundcloud_track_id: u64,
    pub source_id: String,
    pub source_name: String,
    pub title: String,
    pub artist: String,
    pub is_playing: bool,
    pub can_seek: bool,
    pub duration_secs: f64,
    pub base_position_secs: f64,
    pub position_captured_at: Instant,
    pub album_art: Option<AlbumArtData>,
    pub sessions: Vec<SessionEntry>,
    /// Increments whenever an external SMTC session newly transitions into `Playing`
    pub external_play_seq: u64,
}

impl Default for MediaSnapshot {
    fn default() -> Self {
        Self {
            has_session: false,
            is_soundcloud: false,
            soundcloud_track_id: 0,
            source_id: String::new(),
            source_name: String::new(),
            title: String::new(),
            artist: String::new(),
            is_playing: false,
            can_seek: false,
            duration_secs: 0.0,
            base_position_secs: 0.0,
            position_captured_at: Instant::now(),
            album_art: None,
            sessions: Vec::new(),
            external_play_seq: 0,
        }
    }
}

impl MediaSnapshot {
    pub fn live_progress(&self) -> (f64, f64, f32) {
        if !self.has_session || self.duration_secs <= 0.5 {
            return (0.0, 0.0, 0.0);
        }
        let mut pos = self.base_position_secs;
        if self.is_playing {
            pos += self.position_captured_at.elapsed().as_secs_f64();
        }
        pos = pos.clamp(0.0, self.duration_secs);
        let ratio = (pos / self.duration_secs).clamp(0.0, 1.0) as f32;
        (pos, self.duration_secs, ratio)
    }
}

pub enum MediaCommand {
    Refresh { force_art: bool },
    PlayPause,
    PauseIfPlaying,
    Next,
    Previous,
    SeekRatio(f64),
    SetPreferredSource(String),
    Shutdown,
}

pub struct MediaController {
    pub shared: Arc<Mutex<MediaSnapshot>>,
    notify_pending: Arc<AtomicBool>,
    tx: Sender<MediaCommand>,
}

impl MediaController {
    pub fn spawn(notify_hwnd: HWND, initial_preferred_source: String) -> Self {
        let shared = Arc::new(Mutex::new(MediaSnapshot::default()));
        let notify_pending = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<MediaCommand>();
        let shared_clone = Arc::clone(&shared);
        let pending_clone = Arc::clone(&notify_pending);
        let tx_events = tx.clone();
        let hwnd_raw = notify_hwnd.0 as isize;

        thread::spawn(move || {
            media_worker_loop(
                HWND(hwnd_raw as *mut _),
                shared_clone,
                pending_clone,
                rx,
                tx_events,
                initial_preferred_source,
            );
        });

        Self {
            shared,
            notify_pending,
            tx,
        }
    }

    pub fn send(&self, cmd: MediaCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn snapshot(&self) -> MediaSnapshot {
        self.notify_pending.store(false, Ordering::Release);
        self.shared.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

struct SessionWatcher {
    source_id: String,
    session: GlobalSystemMediaTransportControlsSession,
    t_media: EventRegistrationToken,
    t_playback: EventRegistrationToken,
    t_timeline: EventRegistrationToken,
}

impl Drop for SessionWatcher {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.t_media);
        let _ = self.session.RemovePlaybackInfoChanged(self.t_playback);
        let _ = self.session.RemoveTimelinePropertiesChanged(self.t_timeline);
    }
}

fn media_worker_loop(
    notify_hwnd: HWND,
    shared: Arc<Mutex<MediaSnapshot>>,
    notify_pending: Arc<AtomicBool>,
    rx: Receiver<MediaCommand>,
    tx_self: Sender<MediaCommand>,
    mut preferred_source: String,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let wic_factory: Option<IWICImagingFactory> = unsafe {
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()
    };

    let mut manager_opt: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
    let mut _mgr_tokens: Option<(EventRegistrationToken, EventRegistrationToken)> = None;
    let mut watched_sessions: Vec<SessionWatcher> = Vec::new();

    // Tracks which external app most recently entered `Playing` state!
    let last_playing_source = Arc::new(Mutex::new(String::new()));
    // Tracks the exact session ID currently displayed on the taskbar so Next/Prev/Play always hits IT!
    let mut displayed_source_id = String::new();
    let mut was_any_playing = false;
    let mut prev_playing_id = String::new();
    let mut external_play_seq: u64 = 0;

    let mut cached_art_key = String::new();
    let mut cached_art: Option<AlbumArtData> = None;
    let mut next_art_id: u64 = 1;

    let init_manager = || -> Option<GlobalSystemMediaTransportControlsSessionManager> {
        GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .ok()?
            .get()
            .ok()
    };

    let attach_manager_events =
        |mgr: &GlobalSystemMediaTransportControlsSessionManager,
         tx: &Sender<MediaCommand>|
         -> Option<(EventRegistrationToken, EventRegistrationToken)> {
            let tx1 = tx.clone();
            let t1 = mgr
                .SessionsChanged(&TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSessionManager,
                    SessionsChangedEventArgs,
                >::new(move |_, _| {
                    let _ = tx1.send(MediaCommand::Refresh { force_art: true });
                    Ok(())
                }))
                .ok()?;

            let tx2 = tx.clone();
            let t2 = mgr
                .CurrentSessionChanged(&TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSessionManager,
                    CurrentSessionChangedEventArgs,
                >::new(move |_, _| {
                    let _ = tx2.send(MediaCommand::Refresh { force_art: true });
                    Ok(())
                }))
                .ok()?;
            Some((t1, t2))
        };

    if let Some(mgr) = init_manager() {
        _mgr_tokens = attach_manager_events(&mgr, &tx_self);
        manager_opt = Some(mgr);
    }

    let mut force_art_next = true;

    loop {
        if manager_opt.is_none() {
            if let Some(mgr) = init_manager() {
                _mgr_tokens = attach_manager_events(&mgr, &tx_self);
                manager_opt = Some(mgr);
            }
        }

        if let Some(ref mgr) = manager_opt {
            sync_media_state(
                mgr,
                wic_factory.as_ref(),
                &preferred_source,
                &last_playing_source,
                &mut displayed_source_id,
                &mut was_any_playing,
                &mut prev_playing_id,
                &mut external_play_seq,
                force_art_next,
                &tx_self,
                &mut watched_sessions,
                &mut cached_art_key,
                &mut cached_art,
                &mut next_art_id,
                &shared,
                &notify_pending,
                notify_hwnd,
            );
            force_art_next = false;
        }

        match rx.recv_timeout(Duration::from_millis(1500)) {
            Ok(cmd) => {
                let mut latest_force_art = false;
                let mut pending_cmds = vec![cmd];
                while let Ok(more) = rx.try_recv() {
                    pending_cmds.push(more);
                }

                for c in pending_cmds {
                    match c {
                        MediaCommand::Shutdown => return,
                        MediaCommand::Refresh { force_art } => {
                            if force_art {
                                latest_force_art = true;
                            }
                        }
                        MediaCommand::SetPreferredSource(src) => {
                            preferred_source = src;
                            latest_force_art = true;
                        }
                        MediaCommand::PlayPause => {
                            if let Some(ref mgr) = manager_opt {
                                let last_p = last_playing_source
                                    .lock()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                if let Some(sess) = resolve_command_target_session(
                                    mgr,
                                    &displayed_source_id,
                                    &preferred_source,
                                    &last_p,
                                ) {
                                    let _ = sess.TryTogglePlayPauseAsync().and_then(|op| op.get());
                                }
                            }
                        }
                        MediaCommand::PauseIfPlaying => {
                            if let Some(ref mgr) = manager_opt {
                                if let Ok(list) = mgr.GetSessions() {
                                    let count = list.Size().unwrap_or(0);
                                    for i in 0..count {
                                        if let Ok(s) = list.GetAt(i) {
                                            let src = s
                                                .SourceAppUserModelId()
                                                .map(|h| h.to_string())
                                                .unwrap_or_default();
                                            if is_own_process_session(&src) {
                                                continue;
                                            }
                                            let playing = s
                                                .GetPlaybackInfo()
                                                .and_then(|p| p.PlaybackStatus())
                                                .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                                                .unwrap_or(false);
                                            if playing {
                                                let _ = s.TryPauseAsync().and_then(|op| op.get());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        MediaCommand::Next => {
                            if let Some(ref mgr) = manager_opt {
                                let last_p = last_playing_source
                                    .lock()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                if let Some(sess) = resolve_command_target_session(
                                    mgr,
                                    &displayed_source_id,
                                    &preferred_source,
                                    &last_p,
                                ) {
                                    let _ = sess.TrySkipNextAsync().and_then(|op| op.get());
                                    latest_force_art = true;
                                }
                            }
                        }
                        MediaCommand::Previous => {
                            if let Some(ref mgr) = manager_opt {
                                let last_p = last_playing_source
                                    .lock()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                if let Some(sess) = resolve_command_target_session(
                                    mgr,
                                    &displayed_source_id,
                                    &preferred_source,
                                    &last_p,
                                ) {
                                    let _ = sess.TrySkipPreviousAsync().and_then(|op| op.get());
                                    latest_force_art = true;
                                }
                            }
                        }
                        MediaCommand::SeekRatio(ratio) => {
                            if let Some(ref mgr) = manager_opt {
                                let last_p = last_playing_source
                                    .lock()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                if let Some(sess) = resolve_command_target_session(
                                    mgr,
                                    &displayed_source_id,
                                    &preferred_source,
                                    &last_p,
                                ) {
                                    if let Ok(tl) = sess.GetTimelineProperties() {
                                        let start = tl.StartTime().map(|t| t.Duration).unwrap_or(0);
                                        let end = tl.EndTime().map(|t| t.Duration).unwrap_or(0);
                                        if end > start {
                                            let target = start
                                                + ((end - start) as f64 * ratio.clamp(0.0, 1.0))
                                                    as i64;
                                            let _ = sess
                                                .TryChangePlaybackPositionAsync(target)
                                                .and_then(|op| op.get());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                force_art_next = latest_force_art;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn is_own_process_session(source_id: &str) -> bool {
    source_id.to_ascii_lowercase().contains("sodatray")
}

/// Ensures transport commands (Next/Prev/PlayPause/Seek) ALWAYS target the exact app
/// currently displayed on the bar!
fn resolve_command_target_session(
    mgr: &GlobalSystemMediaTransportControlsSessionManager,
    displayed_source_id: &str,
    preferred_source: &str,
    last_playing_source: &str,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    if !displayed_source_id.is_empty() {
        if let Ok(sessions) = mgr.GetSessions() {
            let count = sessions.Size().unwrap_or(0);
            for i in 0..count {
                if let Ok(s) = sessions.GetAt(i) {
                    let id = s
                        .SourceAppUserModelId()
                        .map(|h| h.to_string())
                        .unwrap_or_default();
                    if id.eq_ignore_ascii_case(displayed_source_id) {
                        return Some(s);
                    }
                }
            }
        }
    }
    pick_active_session(mgr, preferred_source, last_playing_source)
}

#[allow(clippy::too_many_arguments)]
fn sync_media_state(
    mgr: &GlobalSystemMediaTransportControlsSessionManager,
    wic: Option<&IWICImagingFactory>,
    preferred_source: &str,
    last_playing_source: &Arc<Mutex<String>>,
    displayed_source_id: &mut String,
    was_any_playing: &mut bool,
    prev_playing_id: &mut String,
    external_play_seq: &mut u64,
    force_art: bool,
    tx_self: &Sender<MediaCommand>,
    watched_sessions: &mut Vec<SessionWatcher>,
    cached_art_key: &mut String,
    cached_art: &mut Option<AlbumArtData>,
    next_art_id: &mut u64,
    shared: &Arc<Mutex<MediaSnapshot>>,
    notify_pending: &Arc<AtomicBool>,
    notify_hwnd: HWND,
) {
    let mut entries = Vec::new();
    let mut raw_sessions = Vec::new();

    if let Ok(list) = mgr.GetSessions() {
        let count = list.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(s) = list.GetAt(i) {
                let src = s
                    .SourceAppUserModelId()
                    .map(|h| h.to_string())
                    .unwrap_or_default();
                if is_own_process_session(&src) {
                    continue;
                }
                let playing = s
                    .GetPlaybackInfo()
                    .and_then(|p| p.PlaybackStatus())
                    .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                    .unwrap_or(false);
                entries.push(SessionEntry {
                    display_name: friendly_source_name(&src),
                    source_id: src.clone(),
                    is_playing: playing,
                });
                raw_sessions.push((src, playing, s));
            }
        }
    }

    // Compare actual ordered session IDs (not just length!) so swapped apps always rebind events!
    let need_rebind = watched_sessions.len() != raw_sessions.len()
        || watched_sessions
            .iter()
            .zip(raw_sessions.iter())
            .any(|(w, (id, _, _))| w.source_id != *id);

    if need_rebind {
        watched_sessions.clear();
        for (src_id, _, s) in &raw_sessions {
            let tx_m = tx_self.clone();
            let tm = s.MediaPropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                MediaPropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_m.send(MediaCommand::Refresh { force_art: true });
                Ok(())
            }));

            let tx_p = tx_self.clone();
            let lps_clone = Arc::clone(last_playing_source);
            let sid_for_cb = src_id.clone();
            let tp = s.PlaybackInfoChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                PlaybackInfoChangedEventArgs,
            >::new(move |sender, _| {
                if let Some(sess) = sender.as_ref() {
                    let now_playing = sess
                        .GetPlaybackInfo()
                        .and_then(|p| p.PlaybackStatus())
                        .map(|st| {
                            st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing
                        })
                        .unwrap_or(false);
                    if now_playing {
                        if let Ok(mut g) = lps_clone.lock() {
                            *g = sid_for_cb.clone();
                        }
                    }
                }
                let _ = tx_p.send(MediaCommand::Refresh { force_art: false });
                Ok(())
            }));

            let tx_t = tx_self.clone();
            let tt = s.TimelinePropertiesChanged(&TypedEventHandler::<
                GlobalSystemMediaTransportControlsSession,
                TimelinePropertiesChangedEventArgs,
            >::new(move |_, _| {
                let _ = tx_t.send(MediaCommand::Refresh { force_art: false });
                Ok(())
            }));

            if let (Ok(t_media), Ok(t_playback), Ok(t_timeline)) = (tm, tp, tt) {
                watched_sessions.push(SessionWatcher {
                    source_id: src_id.clone(),
                    session: s.clone(),
                    t_media,
                    t_playback,
                    t_timeline,
                });
            }
        }
    }

    // Update `last_playing_source` if exactly one external session is currently playing,
    // or if `last_playing_source` is empty while someone is playing
    let playing_ids: Vec<&String> = raw_sessions
        .iter()
        .filter(|(_, pl, _)| *pl)
        .map(|(id, _, _)| id)
        .collect();

    if let Ok(mut lps) = last_playing_source.lock() {
        if playing_ids.len() == 1 {
            *lps = playing_ids[0].clone();
        } else if playing_ids.len() > 1 && !playing_ids.iter().any(|id| id.eq_ignore_ascii_case(&lps))
        {
            *lps = playing_ids[0].clone();
        }
    }

    let last_p_snapshot = last_playing_source
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    let Some(active) = pick_active_session(mgr, preferred_source, &last_p_snapshot) else {
        displayed_source_id.clear();
        *was_any_playing = false;
        let snap = MediaSnapshot {
            sessions: entries,
            external_play_seq: *external_play_seq,
            ..Default::default()
        };
        if let Ok(mut g) = shared.lock() {
            *g = snap;
        }
        if !notify_pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(notify_hwnd, WM_APP_MEDIA_UPDATED, WPARAM(0), LPARAM(0));
            }
        }
        return;
    };

    let source_id = active
        .SourceAppUserModelId()
        .map(|h| h.to_string())
        .unwrap_or_default();
    *displayed_source_id = source_id.clone();
    let source_name = friendly_source_name(&source_id);

    let (is_playing, can_seek) = active
        .GetPlaybackInfo()
        .map(|info| {
            let playing = info
                .PlaybackStatus()
                .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                .unwrap_or(false);
            let seek = info
                .Controls()
                .and_then(|c| c.IsPlaybackPositionEnabled())
                .unwrap_or(false);
            (playing, seek)
        })
        .unwrap_or((false, false));

    // Detect fresh transition into `Playing` by an external player
    if is_playing && (!*was_any_playing || !prev_playing_id.eq_ignore_ascii_case(&source_id)) {
        *external_play_seq = external_play_seq.wrapping_add(1);
        *prev_playing_id = source_id.clone();
    }
    *was_any_playing = is_playing;

    let (mut title, mut artist, thumb_ref) = active
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.get())
        .map(|props| {
            let t = props.Title().map(|h| h.to_string()).unwrap_or_default();
            let a = props.Artist().map(|h| h.to_string()).unwrap_or_default();
            let th = props.Thumbnail().ok();
            (t, a, th)
        })
        .unwrap_or_else(|_| (String::new(), String::new(), None));

    title = clean_media_text(&title);
    artist = clean_media_text(&artist);
    if title.is_empty() {
        title = source_name.clone();
    }
    if artist.is_empty() {
        artist = source_name.clone();
    }

    let (duration_secs, base_position_secs) = extract_timeline_seconds(&active, is_playing);

    let art_key = format!("{}|{}|{}", source_id, title, artist);
    let need_decode = force_art || *cached_art_key != art_key || cached_art.is_none();

    if need_decode {
        if *cached_art_key != art_key {
            *cached_art = None;
            *cached_art_key = art_key;
        }
        if let (Some(factory), Some(tref)) = (wic, thumb_ref.as_ref()) {
            if let Some(mut decoded) = decode_thumbnail_wic(factory, tref) {
                decoded.id = *next_art_id;
                *next_art_id = next_art_id.wrapping_add(1).max(1);
                *cached_art = Some(decoded);
            }
        }
    }

    let snap = MediaSnapshot {
        has_session: true,
        is_soundcloud: false,
        soundcloud_track_id: 0,
        source_id,
        source_name,
        title,
        artist,
        is_playing,
        can_seek,
        duration_secs,
        base_position_secs,
        position_captured_at: Instant::now(),
        album_art: cached_art.clone(),
        sessions: entries,
        external_play_seq: *external_play_seq,
    };

    if let Ok(mut g) = shared.lock() {
        *g = snap;
    }
    if !notify_pending.swap(true, Ordering::AcqRel) {
        unsafe {
            let _ = PostMessageW(notify_hwnd, WM_APP_MEDIA_UPDATED, WPARAM(0), LPARAM(0));
        }
    }
}

fn pick_active_session(
    mgr: &GlobalSystemMediaTransportControlsSessionManager,
    preferred_source: &str,
    last_playing_source: &str,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let sessions = mgr.GetSessions().ok()?;
    let count = sessions.Size().unwrap_or(0);
    if count == 0 {
        return None;
    }

    let mut non_self = Vec::new();
    for i in 0..count {
        if let Ok(s) = sessions.GetAt(i) {
            let id = s
                .SourceAppUserModelId()
                .map(|h| h.to_string())
                .unwrap_or_default();
            if !is_own_process_session(&id) {
                let playing = s
                    .GetPlaybackInfo()
                    .and_then(|p| p.PlaybackStatus())
                    .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                    .unwrap_or(false);
                non_self.push((id, playing, s));
            }
        }
    }

    if non_self.is_empty() {
        return None;
    }

    // 1. Honor pinned preferred source if it is currently open
    if !preferred_source.is_empty() {
        if let Some((_, _, s)) = non_self
            .iter()
            .find(|(id, _, _)| id.eq_ignore_ascii_case(preferred_source))
        {
            return Some(s.clone());
        }
    }

    // 2. If the most recently started playing app (`last_playing_source`) is actively Playing, ALWAYS prefer it!
    if !last_playing_source.is_empty() {
        if let Some((_, _, s)) = non_self
            .iter()
            .find(|(id, pl, _)| *pl && id.eq_ignore_ascii_case(last_playing_source))
        {
            return Some(s.clone());
        }
    }

    // 3. Any external session actively Playing
    if let Some((_, _, s)) = non_self.iter().find(|(_, pl, _)| *pl) {
        return Some(s.clone());
    }

    // 4. Nobody is currently Playing (paused / buffering between tracks):
    //    Stick to `last_playing_source` (e.g. Edge YouTube Music!) rather than letting
    //    Windows `GetCurrentSession()` snap back to an older paused app A!
    if !last_playing_source.is_empty() {
        if let Some((_, _, s)) = non_self
            .iter()
            .find(|(id, _, _)| id.eq_ignore_ascii_case(last_playing_source))
        {
            return Some(s.clone());
        }
    }

    // 5. Fallback to Windows CurrentSession (if not own process) or first session
    if let Ok(cur) = mgr.GetCurrentSession() {
        let id = cur
            .SourceAppUserModelId()
            .map(|h| h.to_string())
            .unwrap_or_default();
        if !is_own_process_session(&id) {
            return Some(cur);
        }
    }

    Some(non_self[0].2.clone())
}

fn extract_timeline_seconds(
    session: &GlobalSystemMediaTransportControlsSession,
    is_playing: bool,
) -> (f64, f64) {
    let Ok(tl) = session.GetTimelineProperties() else {
        return (0.0, 0.0);
    };
    let start_ticks = tl.StartTime().map(|t| t.Duration).unwrap_or(0);
    let end_ticks = tl.EndTime().map(|t| t.Duration).unwrap_or(0);
    let pos_ticks = tl.Position().map(|t| t.Duration).unwrap_or(0);

    if end_ticks <= start_ticks {
        return (0.0, 0.0);
    }

    let dur_secs = ((end_ticks - start_ticks) as f64) / 10_000_000.0;
    let mut rel_pos_ticks = (pos_ticks - start_ticks).max(0);

    if is_playing {
        if let Ok(updated) = tl.LastUpdatedTime() {
            if updated.UniversalTime > 0 {
                let now_ft = current_filetime_ticks();
                let delta = now_ft - updated.UniversalTime;
                if (0..144_000_000_000).contains(&delta) {
                    rel_pos_ticks = (rel_pos_ticks + delta).min(end_ticks - start_ticks);
                }
            }
        }
    }

    let pos_secs = ((rel_pos_ticks as f64) / 10_000_000.0).clamp(0.0, dur_secs);
    (dur_secs, pos_secs)
}

fn current_filetime_ticks() -> i64 {
    const EPOCH_DIFF_SECS: u64 = 11_644_473_600;
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => {
            ((d.as_secs() + EPOCH_DIFF_SECS) as i64) * 10_000_000
                + (d.subsec_nanos() as i64 / 100)
        }
        Err(_) => 0,
    }
}

fn decode_thumbnail_wic(
    factory: &IWICImagingFactory,
    thumb_ref: &windows::Storage::Streams::IRandomAccessStreamReference,
) -> Option<AlbumArtData> {
    let stream = thumb_ref.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()? as usize;
    if size == 0 || size > 16 * 1024 * 1024 {
        return None;
    }

    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size as u32).ok()?.get().ok()?;
    let mut raw_bytes = vec![0u8; size];
    reader.ReadBytes(&mut raw_bytes).ok()?;
    let _ = reader.Close();

    decode_image_bytes_wic(factory, &raw_bytes, ALBUM_ART_SIZE)
}

/// Reusable WIC image decoder (JPEG/PNG/WEBP/BMP -> square center-cropped PBGRA32 + vibrant HSV accent)
pub fn decode_image_bytes_wic(
    factory: &IWICImagingFactory,
    raw_bytes: &[u8],
    target_size: u32,
) -> Option<AlbumArtData> {
    if raw_bytes.is_empty() {
        return None;
    }
    unsafe {
        let mem_stream = SHCreateMemStream(Some(raw_bytes))?;
        let decoder = factory
            .CreateDecoderFromStream(
                &mem_stream,
                std::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;

        let converter: IWICFormatConverter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let mut src_w: u32 = 0;
        let mut src_h: u32 = 0;
        converter.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w < 4 || src_h < 4 {
            return None;
        }

        let stride = src_w * 4;
        let mut src_buf = vec![0u8; (stride * src_h) as usize];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut src_buf)
            .ok()?;

        let mut crop_side = src_w.min(src_h) as f32;
        if src_w > src_h && has_top_bottom_black_bars(&src_buf, src_w as usize, src_h as usize) {
            crop_side = (src_h as f32 * 0.74).max(16.0);
        }
        let crop_x0 = ((src_w as f32 - crop_side) * 0.5).max(0.0);
        let crop_y0 = ((src_h as f32 - crop_side) * 0.5).max(0.0);

        let dst_sz = target_size.max(16) as usize;
        let mut pbgra = vec![0u8; dst_sz * dst_sz * 4];

        for dy in 0..dst_sz {
            let sy_f = crop_y0 + ((dy as f32 + 0.5) / dst_sz as f32) * crop_side - 0.5;
            let sy0 = (sy_f.floor() as isize).clamp(0, src_h as isize - 1) as usize;
            let sy1 = (sy0 + 1).min(src_h as usize - 1);
            let fy = (sy_f - sy_f.floor()).clamp(0.0, 1.0);

            for dx in 0..dst_sz {
                let sx_f = crop_x0 + ((dx as f32 + 0.5) / dst_sz as f32) * crop_side - 0.5;
                let sx0 = (sx_f.floor() as isize).clamp(0, src_w as isize - 1) as usize;
                let sx1 = (sx0 + 1).min(src_w as usize - 1);
                let fx = (sx_f - sx_f.floor()).clamp(0.0, 1.0);

                let sample = |x: usize, y: usize| -> [f32; 4] {
                    let idx = (y * src_w as usize + x) * 4;
                    [
                        src_buf[idx] as f32,
                        src_buf[idx + 1] as f32,
                        src_buf[idx + 2] as f32,
                        src_buf[idx + 3] as f32,
                    ]
                };

                let c00 = sample(sx0, sy0);
                let c10 = sample(sx1, sy0);
                let c01 = sample(sx0, sy1);
                let c11 = sample(sx1, sy1);

                let mut out = [0.0f32; 4];
                for k in 0..4 {
                    let top = c00[k] * (1.0 - fx) + c10[k] * fx;
                    let bot = c01[k] * (1.0 - fx) + c11[k] * fx;
                    out[k] = top * (1.0 - fy) + bot * fy;
                }

                let a = (out[3] / 255.0).clamp(0.0, 1.0);
                let out_idx = (dy * dst_sz + dx) * 4;
                pbgra[out_idx] = (out[0] * a).round().clamp(0.0, 255.0) as u8;
                pbgra[out_idx + 1] = (out[1] * a).round().clamp(0.0, 255.0) as u8;
                pbgra[out_idx + 2] = (out[2] * a).round().clamp(0.0, 255.0) as u8;
                pbgra[out_idx + 3] = out[3].round().clamp(0.0, 255.0) as u8;
            }
        }

        let accent_rgb = extract_vibrant_accent(&pbgra, dst_sz);

        Some(AlbumArtData {
            id: 1,
            width: dst_sz as u32,
            height: dst_sz as u32,
            pbgra: Arc::new(pbgra),
            accent_rgb,
        })
    }
}

fn has_top_bottom_black_bars(bgra: &[u8], w: usize, h: usize) -> bool {
    let band = (h / 9).max(2);
    let mut dark_count = 0usize;
    let mut total = 0usize;

    for y in (0..band).chain((h - band)..h) {
        for x in (w / 4)..(w * 3 / 4) {
            if (x + y) % 3 != 0 {
                continue;
            }
            let idx = (y * w + x) * 4;
            let lum = (bgra[idx] as u32 + bgra[idx + 1] as u32 * 2 + bgra[idx + 2] as u32) / 4;
            if lum < 18 {
                dark_count += 1;
            }
            total += 1;
        }
    }
    total > 10 && dark_count * 100 / total > 88
}

fn extract_vibrant_accent(pbgra: &[u8], size: usize) -> (u8, u8, u8) {
    const BINS: usize = 24;
    let mut bin_weight = [0.0f32; BINS];
    let mut bin_r = [0.0f32; BINS];
    let mut bin_g = [0.0f32; BINS];
    let mut bin_b = [0.0f32; BINS];

    let margin = size / 8;
    for y in (margin..(size - margin)).step_by(2) {
        for x in (margin..(size - margin)).step_by(2) {
            let idx = (y * size + x) * 4;
            let a = pbgra[idx + 3] as f32 / 255.0;
            if a < 0.5 {
                continue;
            }
            let b = (pbgra[idx] as f32 / a).clamp(0.0, 255.0) / 255.0;
            let g = (pbgra[idx + 1] as f32 / a).clamp(0.0, 255.0) / 255.0;
            let r = (pbgra[idx + 2] as f32 / a).clamp(0.0, 255.0) / 255.0;

            let (h, s, v) = rgb_to_hsv(r, g, b);
            if v < 0.16 || s < 0.16 || (v > 0.95 && s < 0.22) {
                continue;
            }

            let weight = s.powf(1.35) * (0.35 + 0.65 * v);
            let bin = (((h / 360.0) * BINS as f32).floor() as usize) % BINS;
            bin_weight[bin] += weight;
            bin_r[bin] += r * weight;
            bin_g[bin] += g * weight;
            bin_b[bin] += b * weight;
        }
    }

    let mut best_bin = 0;
    let mut best_w = 0.0f32;
    for i in 0..BINS {
        if bin_weight[i] > best_w {
            best_w = bin_weight[i];
            best_bin = i;
        }
    }

    if best_w < 0.05 {
        return (0, 229, 153);
    }

    let avg_r = bin_r[best_bin] / best_w;
    let avg_g = bin_g[best_bin] / best_w;
    let avg_b = bin_b[best_bin] / best_w;

    let (h, s, v) = rgb_to_hsv(avg_r, avg_g, avg_b);
    let boosted_s = s.clamp(0.48, 0.88);
    let boosted_v = v.clamp(0.76, 0.96);
    let (fr, fg, fb) = hsv_to_rgb(h, boosted_s, boosted_v);

    (
        (fr * 255.0).round().clamp(0.0, 255.0) as u8,
        (fg * 255.0).round().clamp(0.0, 255.0) as u8,
        (fb * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let v = max;
    let s = if max <= 0.0001 { 0.0 } else { d / max };

    let mut h = if d <= 0.0001 {
        0.0
    } else if (max - r).abs() < 0.0001 {
        60.0 * (((g - b) / d) % 6.0)
    } else if (max - g).abs() < 0.0001 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    if h < 0.0 {
        h += 360.0;
    }
    (h, s, v)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (r1 + m, g1 + m, b1 + m)
}

pub fn friendly_source_name(source_id: &str) -> String {
    if source_id.is_empty() {
        return "Trình phát nhạc".to_string();
    }
    let lower = source_id.to_lowercase();
    if lower.contains("soundcloud") {
        return "SoundCloud".to_string();
    }
    if lower.contains("spotify") {
        return "Spotify".to_string();
    }
    if lower.contains("qishui")
        || lower.contains("sodamusic")
        || lower.contains("luna.music")
        || source_id.contains("汽水")
    {
        return "汽水音乐".to_string();
    }
    if lower.contains("cloudmusic") || lower.contains("netease") {
        return "网易云音乐".to_string();
    }
    if lower.contains("qqmusic") {
        return "QQ音乐".to_string();
    }
    if lower.contains("kugou") {
        return "酷狗音乐".to_string();
    }
    if lower.contains("msedge") || lower.contains("microsoftedge") {
        return "Microsoft Edge".to_string();
    }
    if lower.contains("chrome") {
        return "Google Chrome".to_string();
    }
    if lower.contains("firefox") || lower.contains("308046b0af4a39cb") {
        return "Mozilla Firefox".to_string();
    }
    if lower.contains("brave") {
        return "Brave".to_string();
    }
    if lower.contains("applemusic") {
        return "Apple Music".to_string();
    }
    if lower.contains("zunemusic") {
        return "Windows Media Player".to_string();
    }
    if lower.contains("foobar2000") {
        return "foobar2000".to_string();
    }
    if lower.contains("aimp") {
        return "AIMP".to_string();
    }
    if lower.contains("musicbee") {
        return "MusicBee".to_string();
    }
    if lower.contains("vlc") {
        return "VLC Media Player".to_string();
    }
    if lower.contains("potplayer") {
        return "PotPlayer".to_string();
    }

    let base = source_id
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(source_id)
        .split('!')
        .next()
        .unwrap_or(source_id)
        .split('_')
        .next()
        .unwrap_or(source_id);
    let stripped = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base);
    if stripped.is_empty() {
        "Trình phát nhạc".to_string()
    } else {
        stripped.to_string()
    }
}

pub fn activate_player_window(source_id: &str, song_title: &str) {
    if source_id.is_empty() {
        return;
    }

    struct SearchCtx {
        tokens: Vec<String>,
        song_title_lower: String,
        best_hwnd: HWND,
        best_score: i32,
    }

    let lower = source_id.to_lowercase();
    let mut tokens = Vec::new();
    if lower.contains("spotify") {
        tokens.push("spotify".to_string());
    } else if lower.contains("msedge") || lower.contains("microsoftedge") {
        tokens.push("msedge".to_string());
    } else if lower.contains("chrome") {
        tokens.push("chrome".to_string());
    } else if lower.contains("firefox") || lower.contains("308046b0af4a39cb") {
        tokens.push("firefox".to_string());
    } else if lower.contains("brave") {
        tokens.push("brave".to_string());
    } else if lower.contains("qishui")
        || lower.contains("sodamusic")
        || lower.contains("luna")
        || source_id.contains("汽水")
    {
        tokens.push("汽水音乐".to_string());
        tokens.push("sodamusic".to_string());
        tokens.push("qishui".to_string());
    } else if lower.contains("zunemusic") {
        tokens.push("music.ui".to_string());
        tokens.push("media player".to_string());
    } else if lower.contains("applemusic") {
        tokens.push("applemusic".to_string());
        tokens.push("apple music".to_string());
    } else {
        let base = lower
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&lower)
            .split('!')
            .next()
            .unwrap_or(&lower)
            .split('_')
            .next()
            .unwrap_or(&lower)
            .trim_end_matches(".exe")
            .to_string();
        if !base.is_empty() {
            tokens.push(base);
        }
    }

    let mut ctx = SearchCtx {
        tokens,
        song_title_lower: song_title.to_lowercase(),
        best_hwnd: HWND::default(),
        best_score: 0,
    };

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut SearchCtx);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rect);
        if !IsIconic(hwnd).as_bool() && ((rect.right - rect.left) < 120 || (rect.bottom - rect.top) < 80)
        {
            return BOOL(1);
        }

        let mut buf = vec![0u16; (title_len as usize) + 1];
        let read = GetWindowTextW(hwnd, &mut buf);
        let win_title = String::from_utf16_lossy(&buf[..read.max(0) as usize]).to_lowercase();

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut exe_lower = String::new();
        if pid != 0 {
            if let Ok(hproc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut path_buf = [0u16; 512];
                let mut sz = path_buf.len() as u32;
                if QueryFullProcessImageNameW(
                    hproc,
                    PROCESS_NAME_WIN32,
                    PWSTR(path_buf.as_mut_ptr()),
                    &mut sz,
                )
                .is_ok()
                {
                    let full = String::from_utf16_lossy(&path_buf[..sz as usize]).to_lowercase();
                    exe_lower = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
                }
                let _ = CloseHandle(hproc);
            }
        }

        let mut score = 0;
        for tok in &ctx.tokens {
            if !exe_lower.is_empty() && exe_lower.contains(tok) {
                score += 100;
            }
            if win_title.contains(tok) {
                score += 60;
            }
        }

        if score > 0 && !ctx.song_title_lower.is_empty() && win_title.contains(&ctx.song_title_lower)
        {
            score += 80;
        }

        if score > ctx.best_score {
            ctx.best_score = score;
            ctx.best_hwnd = hwnd;
        }

        BOOL(1)
    }

    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut SearchCtx as isize));
        if !ctx.best_hwnd.0.is_null() {
            if IsIconic(ctx.best_hwnd).as_bool() {
                let _ = ShowWindow(ctx.best_hwnd, SW_RESTORE);
            }
            let _ = BringWindowToTop(ctx.best_hwnd);
            let _ = SetForegroundWindow(ctx.best_hwnd);
        }
    }
}

pub fn clean_media_text(raw: &str) -> String {
    let trimmed = raw.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}' | '\u{200E}' | '\u{200F}'
            )
    });
    trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
}
