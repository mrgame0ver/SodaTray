use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::core::{HSTRING, PCWSTR};
use windows::Foundation::{TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{MediaPlaybackSession, MediaPlaybackState, MediaPlayer};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::media::{clean_media_text, decode_image_bytes_wic, AlbumArtData, ALBUM_ART_SIZE};

pub const WM_APP_SC_UPDATED: u32 = WM_APP + 15;
pub const THUMB_SMALL_SIZE: u32 = 48;

const SEED_CLIENT_ID: &str = "7TU25ksePHAUljYcNwlDpH2HcSuW6ILQ";

/// Curated diverse query pools grouped by Discover mood tab:
/// 0 = Mix/All, 1 = V-Pop/Ballad, 2 = Chill/Lofi, 3 = Remix/EDM, 4 = Rap/Hip-Hop, 5 = Global/Pop
const DISCOVER_VPOP: &[&str] = &[
    "nhac tre viet hot",
    "vpop hits 2025",
    "ballad viet nam buon",
    "indie viet hay nhat",
    "acoustic cover viet",
    "son tung mtp den vau",
    "nhac hoa loi viet hay",
    "tinh ca viet nam",
    "nhac viet thu gian",
    "nhac tre remix nhe",
];

const DISCOVER_CHILL: &[&str] = &[
    "lofi chill viet",
    "cafe sang chill",
    "acoustic chill relaxing",
    "lofi hip hop beats",
    "piano thu gian dem khuya",
    "nhac khong loi tap trung",
    "bedroom pop chill",
    "midnight ambient chill",
    "guitar acoustic chill",
    "rainy day lofi",
];

const DISCOVER_REMIX: &[&str] = &[
    "viet remix hot tiktok",
    "vinahouse mixset hay",
    "deep house chill mix",
    "edm festival hits",
    "slap house remix",
    "future bass melodic",
    "nonstop viet mix",
    "tropical house summer",
    "bass boosted remix",
    "lofi remix viet",
];

const DISCOVER_RAP: &[&str] = &[
    "rap viet hay nhat",
    "vietnamese hip hop underground",
    "melodic rap viet",
    "us uk hip hop chill",
    "trap beats instrumental",
    "r&b viet nam",
    "rnb soul chill",
    "boom bap hip hop",
    "rap tinh yeu viet",
    "old school hip hop",
];

const DISCOVER_GLOBAL: &[&str] = &[
    "douyin hot songs 2025",
    "cpop ballad chill",
    "english pop hits",
    "kpop hits trending",
    "jpop city pop",
    "synthwave night drive",
    "indie pop english",
    "korean r&b chill",
    "summer pop vibes",
    "electronic chillwave",
];

fn mood_query_pool(mood_idx: usize) -> Vec<&'static str> {
    match mood_idx {
        1 => DISCOVER_VPOP.to_vec(),
        2 => DISCOVER_CHILL.to_vec(),
        3 => DISCOVER_REMIX.to_vec(),
        4 => DISCOVER_RAP.to_vec(),
        5 => DISCOVER_GLOBAL.to_vec(),
        _ => {
            let mut all = Vec::with_capacity(
                DISCOVER_VPOP.len()
                    + DISCOVER_CHILL.len()
                    + DISCOVER_REMIX.len()
                    + DISCOVER_RAP.len()
                    + DISCOVER_GLOBAL.len(),
            );
            all.extend_from_slice(DISCOVER_VPOP);
            all.extend_from_slice(DISCOVER_CHILL);
            all.extend_from_slice(DISCOVER_REMIX);
            all.extend_from_slice(DISCOVER_RAP);
            all.extend_from_slice(DISCOVER_GLOBAL);
            all
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScTrack {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub duration_ms: u64,
    pub artwork_url: String,
    pub permalink_url: String,
    pub playback_count: u64,
}

#[derive(Debug, Clone)]
pub struct UserPlaylist {
    pub name: String,
    pub tracks: Vec<ScTrack>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScQueueSource {
    Search,
    Favorites,
    Playlist(usize),
}

#[derive(Clone)]
pub struct ScSnapshot {
    /// True when SoundCloud owns the foreground Taskbar bar
    pub active_mode: bool,
    /// True when SoundCloud was playing, got temporarily interrupted by an external app (e.g. Facebook/YouTube),
    /// and is waiting in the background tab stack to auto-resume seamlessly when external audio stops!
    pub suspended_for_external: bool,
    pub suspended_at_pos_secs: f64,

    pub is_playing: bool,
    pub is_buffering: bool,
    pub shuffle_enabled: bool,
    pub current_track: Option<ScTrack>,
    pub current_cover: Option<AlbumArtData>,
    pub duration_secs: f64,
    pub base_position_secs: f64,
    pub position_captured_at: Instant,

    pub search_query: String,
    pub discover_mood_idx: usize,
    pub is_searching: bool,
    pub status_msg: String,
    pub search_results: Vec<ScTrack>,
    pub favorites: Vec<ScTrack>,
    pub playlists: Vec<UserPlaylist>,
    pub active_playlist_idx: usize,
    pub thumbs: HashMap<u64, AlbumArtData>,
    pub queue_source: ScQueueSource,
}

impl Default for ScSnapshot {
    fn default() -> Self {
        let favs = load_favorites_disk();
        let mut playlists = load_playlists_disk();
        if playlists.is_empty() {
            playlists.push(UserPlaylist {
                name: "Danh sách của tôi".to_string(),
                tracks: favs.clone(),
            });
            playlists.push(UserPlaylist {
                name: "Nhạc Chill & Tập trung".to_string(),
                tracks: Vec::new(),
            });
        }
        Self {
            active_mode: false,
            suspended_for_external: false,
            suspended_at_pos_secs: 0.0,
            is_playing: false,
            is_buffering: false,
            shuffle_enabled: false,
            current_track: None,
            current_cover: None,
            duration_secs: 0.0,
            base_position_secs: 0.0,
            position_captured_at: Instant::now(),
            search_query: String::new(),
            discover_mood_idx: 0,
            is_searching: false,
            status_msg: "Sẵn sàng khám phá SoundCloud".to_string(),
            search_results: Vec::new(),
            favorites: favs,
            playlists,
            active_playlist_idx: 0,
            thumbs: HashMap::new(),
            queue_source: ScQueueSource::Search,
        }
    }
}

impl ScSnapshot {
    pub fn is_liked(&self, sc_id: u64, title: &str, artist: &str) -> bool {
        if sc_id != 0 && self.favorites.iter().any(|t| t.id == sc_id) {
            return true;
        }
        if title.is_empty() {
            return false;
        }
        let tl = title.to_lowercase();
        let al = artist.to_lowercase();
        self.favorites.iter().any(|t| {
            t.title.to_lowercase() == tl
                && (al.is_empty() || t.artist.to_lowercase() == al || tl.len() > 10)
        })
    }

    pub fn is_in_active_playlist(&self, sc_id: u64) -> bool {
        if sc_id == 0 {
            return false;
        }
        self.playlists
            .get(self.active_playlist_idx)
            .map(|pl| pl.tracks.iter().any(|t| t.id == sc_id))
            .unwrap_or(false)
    }

    pub fn active_playlist(&self) -> Option<&UserPlaylist> {
        self.playlists.get(self.active_playlist_idx)
    }
}

pub enum ScCommand {
    EnsureInitialFeed,
    RefreshDiscover {
        mood_idx: usize,
    },
    Search(String),
    PlayTrack {
        track: ScTrack,
        source: ScQueueSource,
    },
    PlayAllFromSource(ScQueueSource),
    TogglePlayPause,
    /// Temporarily suspends SoundCloud into background tab (preserving exact timestamp!) while external app plays
    SuspendForExternal,
    /// Automatically or manually resumes SoundCloud from suspended background tab without losing progress!
    ResumeFromSuspend,
    /// Hard stop & yield (e.g. when user manually selects an external source from menu)
    StopAndYieldToExternal,
    Next,
    Previous,
    SeekRatio(f64),
    ToggleShuffle,
    ToggleFavoriteTrack(ScTrack),
    ToggleFavoriteExternal {
        title: String,
        artist: String,
    },
    // Personal Playlist management
    SelectPlaylist(usize),
    CreateNewPlaylist,
    AddTrackToActivePlaylist(ScTrack),
    RemoveTrackFromActivePlaylist(usize),
    MovePlaylistTrack {
        from_idx: usize,
        to_idx: usize,
    },
    ImportFavoritesToActivePlaylist,
    CheckPositionTick,
    TrackEndedInternal,
    StreamFailedInternal,
    Shutdown,
}

pub struct SoundCloudController {
    pub shared: Arc<Mutex<ScSnapshot>>,
    notify_pending: Arc<AtomicBool>,
    tx: Sender<ScCommand>,
}

impl SoundCloudController {
    pub fn spawn(notify_hwnd: HWND, initial_shuffle: bool) -> Self {
        let mut init_snap = ScSnapshot::default();
        init_snap.shuffle_enabled = initial_shuffle;
        let shared = Arc::new(Mutex::new(init_snap));
        let notify_pending = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<ScCommand>();
        let shared_c = Arc::clone(&shared);
        let pending_c = Arc::clone(&notify_pending);
        let tx_c = tx.clone();
        let hwnd_raw = notify_hwnd.0 as isize;

        thread::spawn(move || {
            sc_worker_loop(HWND(hwnd_raw as *mut _), shared_c, pending_c, rx, tx_c);
        });

        Self {
            shared,
            notify_pending,
            tx,
        }
    }

    pub fn send(&self, cmd: ScCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn snapshot(&self) -> ScSnapshot {
        self.notify_pending.store(false, Ordering::Release);
        self.shared.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[derive(Clone)]
struct HlsStreamJob {
    stream_id: u64,
    mime: &'static str,
    init_url: Option<String>,
    segments: Vec<String>,
}

fn start_local_hls_proxy(
    active_job: Arc<Mutex<Option<HlsStreamJob>>>,
    active_stream_id: Arc<AtomicU64>,
) -> Option<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();

    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let job_opt = active_job.lock().ok().and_then(|g| g.clone());
            let sid_ref = Arc::clone(&active_stream_id);
            if let Some(job) = job_opt {
                thread::spawn(move || {
                    serve_hls_connection(stream, job, sid_ref);
                });
            }
        }
    });

    Some(port)
}

fn serve_hls_connection(
    mut sock: TcpStream,
    job: HlsStreamJob,
    active_stream_id: Arc<AtomicU64>,
) {
    let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
    // CRITICAL: Do NOT set a short write_timeout here! When MediaPlayer is paused while user checks
    // Facebook/YouTube, TCP backpressure pauses writes until MediaPlayer resumes reading!
    let _ = sock.set_write_timeout(None);

    let mut req_buf = [0u8; 2048];
    let n = sock.read(&mut req_buf).unwrap_or(0);
    if n == 0 {
        return;
    }
    let req_str = String::from_utf8_lossy(&req_buf[..n]);
    let first_line = req_str.lines().next().unwrap_or("");
    let expected_tag = format!("/stream/{}", job.stream_id);
    if !first_line.contains(&expected_tag) {
        let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n");
        return;
    }

    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nAccept-Ranges: none\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        job.mime
    );
    if sock.write_all(header.as_bytes()).is_err() {
        return;
    }

    if let Some(ref init_u) = job.init_url {
        if active_stream_id.load(Ordering::Relaxed) != job.stream_id {
            return;
        }
        let Ok((code, bytes)) = http_get_bytes(init_u) else {
            return;
        };
        if code != 200 || sock.write_all(&bytes).is_err() {
            return;
        }
        let _ = sock.flush();
    }

    for seg_url in &job.segments {
        if active_stream_id.load(Ordering::Relaxed) != job.stream_id {
            return;
        }
        match http_get_bytes(seg_url) {
            Ok((200, bytes)) => {
                if sock.write_all(&bytes).is_err() {
                    return;
                }
                let _ = sock.flush();
            }
            _ => return,
        }
    }
}

struct StreamState {
    seek_time_offset_secs: f64,
    last_good_pos_secs: f64,
    stream_resolved_at: Instant,
    paused_since: Option<Instant>,
    fade_in_start: Option<Instant>,
    seg_durations: Vec<f64>,
    full_init: Option<String>,
    full_segs: Vec<String>,
    mime: &'static str,
    shuffle_history: Vec<u64>,
    seen_discover_ids: Vec<u64>,
    last_discover_query: String,
    last_discover_at: Option<Instant>,
    rng_state: u64,
}

impl Default for StreamState {
    fn default() -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            ^ 0xA5A5_5A5A_1234_5678;
        Self {
            seek_time_offset_secs: 0.0,
            last_good_pos_secs: 0.0,
            stream_resolved_at: Instant::now(),
            paused_since: None,
            fade_in_start: None,
            seg_durations: Vec::new(),
            full_init: None,
            full_segs: Vec::new(),
            mime: "audio/mp4",
            shuffle_history: Vec::new(),
            seen_discover_ids: Vec::new(),
            last_discover_query: String::new(),
            last_discover_at: None,
            rng_state: seed.max(1),
        }
    }
}

impl StreamState {
    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x.max(1);
        x
    }

    fn shuffle_tracks(&mut self, tracks: &mut [ScTrack]) {
        if tracks.len() <= 1 {
            return;
        }
        for i in (1..tracks.len()).rev() {
            let j = (self.next_rand() as usize) % (i + 1);
            tracks.swap(i, j);
        }
    }
}

fn sc_worker_loop(
    notify_hwnd: HWND,
    shared: Arc<Mutex<ScSnapshot>>,
    notify_pending: Arc<AtomicBool>,
    rx: Receiver<ScCommand>,
    tx_self: Sender<ScCommand>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let wic_factory: Option<IWICImagingFactory> = unsafe {
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()
    };

    let active_job: Arc<Mutex<Option<HlsStreamJob>>> = Arc::new(Mutex::new(None));
    let active_stream_id = Arc::new(AtomicU64::new(1));
    let proxy_port =
        start_local_hls_proxy(Arc::clone(&active_job), Arc::clone(&active_stream_id)).unwrap_or(0);

    let player_opt = MediaPlayer::new().ok();
    if let Some(ref player) = player_opt {
        if let Ok(cm) = player.CommandManager() {
            let _ = cm.SetIsEnabled(false);
        }
        let tx_end = tx_self.clone();
        let _ = player.MediaEnded(&TypedEventHandler::<MediaPlayer, _>::new(move |_, _| {
            let _ = tx_end.send(ScCommand::TrackEndedInternal);
            Ok(())
        }));
        let tx_fail = tx_self.clone();
        let _ = player.MediaFailed(&TypedEventHandler::<MediaPlayer, _>::new(move |_, _| {
            let _ = tx_fail.send(ScCommand::StreamFailedInternal);
            Ok(())
        }));
        if let Ok(sess) = player.PlaybackSession() {
            let tx_state = tx_self.clone();
            let _ = sess.PlaybackStateChanged(&TypedEventHandler::<MediaPlaybackSession, _>::new(
                move |_, _| {
                    let _ = tx_state.send(ScCommand::CheckPositionTick);
                    Ok(())
                },
            ));
        }
    }

    // Background thumbnail fetcher with instant cancellation when a newer search/discover arrives
    let feed_gen = Arc::new(AtomicU64::new(1));
    let mut client_id = load_cached_client_id();
    let mut initial_loaded = false;
    let mut next_art_id: u64 = 10_000;
    let mut st = StreamState::default();

    // Pre-fetch thumbnails for saved favorites & playlists
    {
        let preload_tracks: Vec<(u64, String)> = shared
            .lock()
            .map(|g| {
                let mut urls = Vec::new();
                for t in g
                    .favorites
                    .iter()
                    .chain(g.playlists.iter().flat_map(|p| p.tracks.iter()))
                {
                    if !t.artwork_url.is_empty() && !urls.iter().any(|(id, _)| *id == t.id) {
                        urls.push((t.id, t.artwork_url.clone()));
                    }
                    if urls.len() >= 20 {
                        break;
                    }
                }
                urls
            })
            .unwrap_or_default();

        if let Some(ref wic) = wic_factory {
            let mut new_thumbs = HashMap::new();
            for (tid, url) in preload_tracks {
                if let Some(art) = fetch_artwork_wic(wic, &url, THUMB_SMALL_SIZE, &mut next_art_id) {
                    new_thumbs.insert(tid, art);
                }
            }
            if !new_thumbs.is_empty() {
                if let Ok(mut g) = shared.lock() {
                    g.thumbs.extend(new_thumbs);
                }
            }
        }
    }

    let notify_ui = || {
        if !notify_pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(notify_hwnd, WM_APP_SC_UPDATED, WPARAM(0), LPARAM(0));
            }
        }
    };

    loop {
        let wait_ms = if st.fade_in_start.is_some() { 45 } else { 700 };
        let cmd = match rx.recv_timeout(Duration::from_millis(wait_ms)) {
            Ok(c) => c,
            Err(mpsc::RecvTimeoutError::Timeout) => ScCommand::CheckPositionTick,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        // Smooth audio fade-in envelope on auto-resume!
        if let (Some(t0), Some(ref p)) = (st.fade_in_start, player_opt.as_ref()) {
            let el = t0.elapsed().as_secs_f64();
            if el >= 0.48 {
                let _ = p.SetVolume(1.0);
                st.fade_in_start = None;
            } else {
                let vol = (0.18 + (el / 0.48) * 0.82).clamp(0.18, 1.0);
                let _ = p.SetVolume(vol);
            }
        }

        match cmd {
            ScCommand::Shutdown => {
                active_stream_id.fetch_add(1, Ordering::Relaxed);
                if let Some(ref p) = player_opt {
                    let _ = p.Pause();
                }
                break;
            }
            ScCommand::EnsureInitialFeed => {
                let (mood_idx, is_playing, query_empty) = shared
                    .lock()
                    .map(|g| {
                        (
                            g.discover_mood_idx,
                            g.active_mode && g.is_playing,
                            g.search_query.trim().is_empty(),
                        )
                    })
                    .unwrap_or((0, false, true));

                // Refresh on first open, OR automatically refresh after > 2 minutes if idle so users
                // always discover fresh songs instead of seeing the exact same list repeatedly!
                let stale = st
                    .last_discover_at
                    .map(|t| t.elapsed() >= Duration::from_secs(120))
                    .unwrap_or(true);

                if !initial_loaded || (stale && !is_playing && query_empty) {
                    initial_loaded = true;
                    perform_discover(
                        mood_idx,
                        &mut st,
                        &mut client_id,
                        &feed_gen,
                        &shared,
                        notify_hwnd,
                        &notify_pending,
                        &notify_ui,
                    );
                }
            }
            ScCommand::RefreshDiscover { mood_idx } => {
                // Coalesce rapid mood clicks
                let mut latest_mood = mood_idx;
                while let Ok(ScCommand::RefreshDiscover { mood_idx: newer }) = rx.try_recv() {
                    latest_mood = newer;
                }
                initial_loaded = true;
                let clamped = latest_mood.min(5);
                if let Ok(mut g) = shared.lock() {
                    g.discover_mood_idx = clamped;
                    g.search_query.clear();
                }
                perform_discover(
                    clamped,
                    &mut st,
                    &mut client_id,
                    &feed_gen,
                    &shared,
                    notify_hwnd,
                    &notify_pending,
                    &notify_ui,
                );
            }
            ScCommand::Search(q) => {
                let mut latest_q = q;
                while let Ok(ScCommand::Search(newer)) = rx.try_recv() {
                    latest_q = newer;
                }
                initial_loaded = true;
                if latest_q.trim().is_empty() {
                    let mood_idx = shared
                        .lock()
                        .map(|g| g.discover_mood_idx)
                        .unwrap_or(0);
                    if let Ok(mut g) = shared.lock() {
                        g.search_query.clear();
                    }
                    perform_discover(
                        mood_idx,
                        &mut st,
                        &mut client_id,
                        &feed_gen,
                        &shared,
                        notify_hwnd,
                        &notify_pending,
                        &notify_ui,
                    );
                } else {
                    if let Ok(mut g) = shared.lock() {
                        g.search_query = latest_q.clone();
                    }
                    perform_search(
                        &latest_q,
                        0,
                        true,
                        &mut client_id,
                        &feed_gen,
                        &shared,
                        notify_hwnd,
                        &notify_pending,
                        &notify_ui,
                    );
                }
            }
            ScCommand::PlayTrack { track, source } => {
                st.fade_in_start = None;
                if let Some(ref p) = player_opt {
                    let _ = p.SetVolume(1.0);
                }
                play_sc_track(
                    &track,
                    source,
                    0.0,
                    &player_opt,
                    proxy_port,
                    &active_job,
                    &active_stream_id,
                    &mut client_id,
                    wic_factory.as_ref(),
                    &mut next_art_id,
                    &mut st,
                    &shared,
                    &notify_ui,
                );
            }
            ScCommand::PlayAllFromSource(source) => {
                let pick = {
                    let g = shared.lock().ok();
                    g.and_then(|snap| {
                        let list = tracks_for_source(&snap, source);
                        if list.is_empty() {
                            return None;
                        }
                        let idx = if snap.shuffle_enabled && list.len() > 1 {
                            pseudo_random_index(list.len(), None)
                        } else {
                            0
                        };
                        Some(list[idx].clone())
                    })
                };
                if let Some(first) = pick {
                    st.fade_in_start = None;
                    if let Some(ref p) = player_opt {
                        let _ = p.SetVolume(1.0);
                    }
                    play_sc_track(
                        &first,
                        source,
                        0.0,
                        &player_opt,
                        proxy_port,
                        &active_job,
                        &active_stream_id,
                        &mut client_id,
                        wic_factory.as_ref(),
                        &mut next_art_id,
                        &mut st,
                        &shared,
                        &notify_ui,
                    );
                }
            }
            ScCommand::TogglePlayPause => {
                let is_suspended = shared
                    .lock()
                    .map(|g| g.suspended_for_external)
                    .unwrap_or(false);
                if is_suspended {
                    resume_suspended_track(
                        &player_opt,
                        proxy_port,
                        &active_job,
                        &active_stream_id,
                        &mut client_id,
                        wic_factory.as_ref(),
                        &mut next_art_id,
                        &mut st,
                        &shared,
                        &notify_ui,
                    );
                } else if let Some(ref p) = player_opt {
                    if let Ok(sess) = p.PlaybackSession() {
                        let state = sess.PlaybackState().unwrap_or(MediaPlaybackState::None);
                        if state == MediaPlaybackState::Playing {
                            sync_player_timeline(&player_opt, &mut st, &shared);
                            let _ = p.Pause();
                            st.paused_since = Some(Instant::now());
                            if let Ok(mut g) = shared.lock() {
                                g.is_playing = false;
                            }
                        } else {
                            resume_or_reopen_current(
                                false,
                                &player_opt,
                                proxy_port,
                                &active_job,
                                &active_stream_id,
                                &mut client_id,
                                wic_factory.as_ref(),
                                &mut next_art_id,
                                &mut st,
                                &shared,
                            );
                        }
                    }
                    sync_player_timeline(&player_opt, &mut st, &shared);
                    notify_ui();
                }
            }
            ScCommand::SuspendForExternal => {
                // Push ongoing SoundCloud playback onto background tab WITHOUT killing its stream or position!
                let should_suspend = shared
                    .lock()
                    .map(|g| g.active_mode && g.is_playing && g.current_track.is_some())
                    .unwrap_or(false);

                if should_suspend {
                    sync_player_timeline(&player_opt, &mut st, &shared);
                    if let Some(ref p) = player_opt {
                        let _ = p.Pause();
                    }
                    st.paused_since = Some(Instant::now());
                    if let Ok(mut g) = shared.lock() {
                        let pos = g.base_position_secs;
                        st.last_good_pos_secs = pos;
                        g.suspended_for_external = true;
                        g.suspended_at_pos_secs = pos;
                        g.active_mode = false;
                        g.is_playing = false;
                        g.is_buffering = false;
                        if let Some(ref t) = g.current_track {
                            g.status_msg = format!("⏸ Đang tạm giữ: {} ({})", t.title, format_sec(pos));
                        }
                    }
                    notify_ui();
                }
            }
            ScCommand::ResumeFromSuspend => {
                let can_resume = shared
                    .lock()
                    .map(|g| g.suspended_for_external && g.current_track.is_some())
                    .unwrap_or(false);
                if can_resume {
                    resume_suspended_track(
                        &player_opt,
                        proxy_port,
                        &active_job,
                        &active_stream_id,
                        &mut client_id,
                        wic_factory.as_ref(),
                        &mut next_art_id,
                        &mut st,
                        &shared,
                        &notify_ui,
                    );
                }
            }
            ScCommand::StopAndYieldToExternal => {
                let had_any = shared
                    .lock()
                    .map(|g| g.active_mode || g.suspended_for_external)
                    .unwrap_or(false);
                if had_any {
                    active_stream_id.fetch_add(1, Ordering::Relaxed);
                    if let Some(ref p) = player_opt {
                        let _ = p.Pause();
                    }
                    if let Ok(mut g) = shared.lock() {
                        g.active_mode = false;
                        g.suspended_for_external = false;
                        g.is_playing = false;
                        g.is_buffering = false;
                    }
                    notify_ui();
                }
            }
            ScCommand::StreamFailedInternal => {
                // Automatic self-healing recovery if stream socket dropped after a long pause!
                let is_active = shared
                    .lock()
                    .map(|g| g.active_mode && g.current_track.is_some())
                    .unwrap_or(false);
                if is_active {
                    let resume_at = st.last_good_pos_secs;
                    let track_and_src = shared
                        .lock()
                        .ok()
                        .and_then(|g| g.current_track.clone().map(|t| (t, g.queue_source)));
                    if let Some((track, src)) = track_and_src {
                        play_sc_track(
                            &track,
                            src,
                            resume_at,
                            &player_opt,
                            proxy_port,
                            &active_job,
                            &active_stream_id,
                            &mut client_id,
                            wic_factory.as_ref(),
                            &mut next_art_id,
                            &mut st,
                            &shared,
                            &notify_ui,
                        );
                    }
                }
            }
            ScCommand::Next | ScCommand::TrackEndedInternal => {
                let next_pick = {
                    let g = shared.lock().ok();
                    g.and_then(|snap| pick_adjacent_track(&snap, 1, &mut st.shuffle_history))
                };
                if let Some((next_track, src)) = next_pick {
                    play_sc_track(
                        &next_track,
                        src,
                        0.0,
                        &player_opt,
                        proxy_port,
                        &active_job,
                        &active_stream_id,
                        &mut client_id,
                        wic_factory.as_ref(),
                        &mut next_art_id,
                        &mut st,
                        &shared,
                        &notify_ui,
                    );
                }
            }
            ScCommand::Previous => {
                let prev_pick = {
                    let g = shared.lock().ok();
                    g.and_then(|snap| pick_adjacent_track(&snap, -1, &mut st.shuffle_history))
                };
                if let Some((prev_track, src)) = prev_pick {
                    play_sc_track(
                        &prev_track,
                        src,
                        0.0,
                        &player_opt,
                        proxy_port,
                        &active_job,
                        &active_stream_id,
                        &mut client_id,
                        wic_factory.as_ref(),
                        &mut next_art_id,
                        &mut st,
                        &shared,
                        &notify_ui,
                    );
                }
            }
            ScCommand::SeekRatio(ratio) => {
                let dur = shared.lock().map(|g| g.duration_secs).unwrap_or(0.0);
                if dur > 1.0 {
                    let target_sec = (dur * ratio.clamp(0.0, 0.99)).max(0.0);
                    seek_to_seconds(
                        target_sec,
                        &player_opt,
                        proxy_port,
                        &active_job,
                        &active_stream_id,
                        &mut st,
                        &shared,
                    );
                    notify_ui();
                }
            }
            ScCommand::ToggleShuffle => {
                if let Ok(mut g) = shared.lock() {
                    g.shuffle_enabled = !g.shuffle_enabled;
                    g.status_msg = if g.shuffle_enabled {
                        "⇄ Đã bật chế độ Phát ngẫu nhiên".to_string()
                    } else {
                        "↻ Đã chuyển về Phát theo thứ tự".to_string()
                    };
                }
                notify_ui();
            }
            ScCommand::ToggleFavoriteTrack(track) => {
                toggle_favorite_internal(
                    track,
                    wic_factory.as_ref(),
                    &mut next_art_id,
                    &shared,
                    &notify_ui,
                );
            }
            ScCommand::ToggleFavoriteExternal { title, artist } => {
                let existing_idx = {
                    let g = shared.lock().ok();
                    g.and_then(|snap| {
                        let tl = title.to_lowercase();
                        let al = artist.to_lowercase();
                        snap.favorites.iter().position(|t| {
                            t.title.to_lowercase() == tl
                                && (al.is_empty() || t.artist.to_lowercase() == al || tl.len() > 10)
                        })
                    })
                };

                if let Some(idx) = existing_idx {
                    if let Ok(mut g) = shared.lock() {
                        g.favorites.remove(idx);
                        save_favorites_disk(&g.favorites);
                        g.status_msg = "Đã bỏ khỏi danh sách Yêu thích".to_string();
                    }
                    notify_ui();
                } else {
                    let q = if artist.is_empty() || artist == title {
                        title.clone()
                    } else {
                        format!("{} {}", title, artist)
                    };
                    let matched = search_soundcloud_tracks(&q, 1, &mut client_id)
                        .ok()
                        .and_then(|mut v| v.pop());

                    let track_to_save = matched.unwrap_or_else(|| ScTrack {
                        id: hash_title_id(&title, &artist),
                        title,
                        artist,
                        duration_ms: 0,
                        artwork_url: String::new(),
                        permalink_url: String::new(),
                        playback_count: 0,
                    });

                    toggle_favorite_internal(
                        track_to_save,
                        wic_factory.as_ref(),
                        &mut next_art_id,
                        &shared,
                        &notify_ui,
                    );
                }
            }
            // ---- Personal Playlist Operations ----
            ScCommand::SelectPlaylist(idx) => {
                if let Ok(mut g) = shared.lock() {
                    if idx < g.playlists.len() {
                        g.active_playlist_idx = idx;
                        g.status_msg = format!("Playlist: {}", g.playlists[idx].name);
                    }
                }
                notify_ui();
            }
            ScCommand::CreateNewPlaylist => {
                if let Ok(mut g) = shared.lock() {
                    let num = g.playlists.len() + 1;
                    let name = format!("Playlist #{}", num);
                    g.playlists.push(UserPlaylist {
                        name: name.clone(),
                        tracks: Vec::new(),
                    });
                    g.active_playlist_idx = g.playlists.len() - 1;
                    save_playlists_disk(&g.playlists);
                    g.status_msg = format!("Đã tạo {}", name);
                }
                notify_ui();
            }
            ScCommand::AddTrackToActivePlaylist(track) => {
                let mut need_thumb_url = None;
                let tid = track.id;
                if let Ok(mut g) = shared.lock() {
                    if g.playlists.is_empty() {
                        g.playlists.push(UserPlaylist {
                            name: "Danh sách của tôi".to_string(),
                            tracks: Vec::new(),
                        });
                        g.active_playlist_idx = 0;
                    }
                    let pidx = g.active_playlist_idx.min(g.playlists.len() - 1);
                    if !track.artwork_url.is_empty() && !g.thumbs.contains_key(&tid) {
                        need_thumb_url = Some(track.artwork_url.clone());
                    }
                    let pl = &mut g.playlists[pidx];
                    if let Some(existing) = pl.tracks.iter().position(|t| t.id == track.id) {
                        pl.tracks.remove(existing);
                        let pl_name = pl.name.clone();
                        save_playlists_disk(&g.playlists);
                        g.status_msg = format!("Đã gỡ khỏi \"{}\"", pl_name);
                    } else {
                        pl.tracks.push(track);
                        let pl_name = pl.name.clone();
                        save_playlists_disk(&g.playlists);
                        g.status_msg = format!("+ Đã thêm vào \"{}\"", pl_name);
                    }
                }
                notify_ui();

                if let (Some(w), Some(u)) = (wic_factory.as_ref(), need_thumb_url) {
                    if let Some(art) = fetch_artwork_wic(w, &u, THUMB_SMALL_SIZE, &mut next_art_id) {
                        if let Ok(mut g) = shared.lock() {
                            g.thumbs.insert(tid, art);
                        }
                        notify_ui();
                    }
                }
            }
            ScCommand::RemoveTrackFromActivePlaylist(row_idx) => {
                if let Ok(mut g) = shared.lock() {
                    let pidx = g.active_playlist_idx;
                    if let Some(pl) = g.playlists.get_mut(pidx) {
                        if row_idx < pl.tracks.len() {
                            let removed = pl.tracks.remove(row_idx);
                            save_playlists_disk(&g.playlists);
                            g.status_msg = format!("Đã xóa \"{}\" khỏi playlist", removed.title);
                        }
                    }
                }
                notify_ui();
            }
            ScCommand::MovePlaylistTrack { from_idx, to_idx } => {
                if let Ok(mut g) = shared.lock() {
                    let pidx = g.active_playlist_idx;
                    if let Some(pl) = g.playlists.get_mut(pidx) {
                        let len = pl.tracks.len();
                        if from_idx < len && to_idx < len && from_idx != to_idx {
                            let item = pl.tracks.remove(from_idx);
                            pl.tracks.insert(to_idx, item);
                            save_playlists_disk(&g.playlists);
                            g.status_msg = format!("Đã chuyển bài tới vị trí #{}", to_idx + 1);
                        }
                    }
                }
                notify_ui();
            }
            ScCommand::ImportFavoritesToActivePlaylist => {
                if let Ok(mut g) = shared.lock() {
                    let fav_clone = g.favorites.clone();
                    if g.playlists.is_empty() {
                        g.playlists.push(UserPlaylist {
                            name: "Danh sách của tôi".to_string(),
                            tracks: Vec::new(),
                        });
                        g.active_playlist_idx = 0;
                    }
                    let pidx = g.active_playlist_idx.min(g.playlists.len() - 1);
                    let mut added = 0usize;
                    {
                        let pl = &mut g.playlists[pidx];
                        for f in fav_clone {
                            if !pl.tracks.iter().any(|t| t.id == f.id) {
                                pl.tracks.push(f);
                                added += 1;
                            }
                        }
                    }
                    save_playlists_disk(&g.playlists);
                    g.status_msg = if added > 0 {
                        format!("+ Đã đồng bộ {} bài từ Yêu thích vào Playlist", added)
                    } else {
                        "Tất cả bài Yêu thích đã có trong Playlist này".to_string()
                    };
                }
                notify_ui();
            }
            ScCommand::CheckPositionTick => {
                let active = shared.lock().map(|g| g.active_mode).unwrap_or(false);
                if active {
                    sync_player_timeline(&player_opt, &mut st, &shared);
                    notify_ui();
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn resume_suspended_track(
    player_opt: &Option<MediaPlayer>,
    proxy_port: u16,
    active_job: &Arc<Mutex<Option<HlsStreamJob>>>,
    active_stream_id: &Arc<AtomicU64>,
    client_id: &mut String,
    wic: Option<&IWICImagingFactory>,
    next_art_id: &mut u64,
    st: &mut StreamState,
    shared: &Arc<Mutex<ScSnapshot>>,
    notify_ui: &dyn Fn(),
) {
    if let Ok(mut g) = shared.lock() {
        g.suspended_for_external = false;
        g.active_mode = true;
        g.is_playing = true;
        if let Some(ref t) = g.current_track {
            g.status_msg = format!("♪ Tiếp tục SoundCloud • {}", t.title);
        }
    }
    resume_or_reopen_current(
        true,
        player_opt,
        proxy_port,
        active_job,
        active_stream_id,
        client_id,
        wic,
        next_art_id,
        st,
        shared,
    );
    sync_player_timeline(player_opt, st, shared);
    notify_ui();
}

/// Smoothly resumes `MediaPlayer` if its stream is still healthy & fresh, OR transparently
/// re-opens the HLS stream right at `last_good_pos_secs` if the pause was long / CloudFront expired!
#[allow(clippy::too_many_arguments)]
fn resume_or_reopen_current(
    soft_fade_in: bool,
    player_opt: &Option<MediaPlayer>,
    proxy_port: u16,
    active_job: &Arc<Mutex<Option<HlsStreamJob>>>,
    active_stream_id: &Arc<AtomicU64>,
    client_id: &mut String,
    wic: Option<&IWICImagingFactory>,
    next_art_id: &mut u64,
    st: &mut StreamState,
    shared: &Arc<Mutex<ScSnapshot>>,
) {
    let cdn_stale = st.stream_resolved_at.elapsed() > Duration::from_secs(12 * 60);
    let mut player_healthy = false;

    if !cdn_stale {
        if let Some(ref p) = player_opt {
            if let Ok(sess) = p.PlaybackSession() {
                let state = sess.PlaybackState().unwrap_or(MediaPlaybackState::None);
                if matches!(
                    state,
                    MediaPlaybackState::Paused
                        | MediaPlaybackState::Playing
                        | MediaPlaybackState::Buffering
                ) {
                    if soft_fade_in {
                        let _ = p.SetVolume(0.18);
                        st.fade_in_start = Some(Instant::now());
                    } else {
                        let _ = p.SetVolume(1.0);
                        st.fade_in_start = None;
                    }
                    if p.Play().is_ok() {
                        player_healthy = true;
                        st.paused_since = None;
                        if let Ok(mut g) = shared.lock() {
                            g.is_playing = true;
                            g.position_captured_at = Instant::now();
                        }
                    }
                }
            }
        }
    }

    if !player_healthy {
        // Transparently re-establish stream at exact saved timestamp!
        let resume_sec = st.last_good_pos_secs;
        let track_and_src = shared
            .lock()
            .ok()
            .and_then(|g| g.current_track.clone().map(|t| (t, g.queue_source)));
        if let Some((track, src)) = track_and_src {
            if soft_fade_in {
                if let Some(ref p) = player_opt {
                    let _ = p.SetVolume(0.18);
                }
                st.fade_in_start = Some(Instant::now());
            }
            let noop = || {};
            play_sc_track(
                &track,
                src,
                resume_sec,
                player_opt,
                proxy_port,
                active_job,
                active_stream_id,
                client_id,
                wic,
                next_art_id,
                st,
                shared,
                &noop,
            );
        }
    }
}

fn seek_to_seconds(
    target_sec: f64,
    player_opt: &Option<MediaPlayer>,
    proxy_port: u16,
    active_job: &Arc<Mutex<Option<HlsStreamJob>>>,
    active_stream_id: &Arc<AtomicU64>,
    st: &mut StreamState,
    shared: &Arc<Mutex<ScSnapshot>>,
) {
    if !st.full_segs.is_empty() && proxy_port != 0 {
        let mut acc = 0.0f64;
        let mut start_idx = 0usize;
        for (idx, &sd) in st.seg_durations.iter().enumerate() {
            if acc + sd > target_sec {
                start_idx = idx;
                break;
            }
            acc += sd;
            start_idx = idx + 1;
        }
        start_idx = start_idx.min(st.full_segs.len() - 1);
        st.seek_time_offset_secs = acc;
        st.last_good_pos_secs = acc;

        let sid = active_stream_id.fetch_add(1, Ordering::Relaxed) + 1;
        active_stream_id.store(sid, Ordering::Relaxed);
        let job = HlsStreamJob {
            stream_id: sid,
            mime: st.mime,
            init_url: st.full_init.clone(),
            segments: st.full_segs[start_idx..].to_vec(),
        };
        if let Ok(mut jg) = active_job.lock() {
            *jg = Some(job);
        }
        if let Some(ref p) = player_opt {
            let ext = if st.mime == "audio/mp4" { "m4a" } else { "mp3" };
            let url = format!("http://127.0.0.1:{}/stream/{}.{}", proxy_port, sid, ext);
            if let Ok(uri) = Uri::CreateUri(&HSTRING::from(url)) {
                if let Ok(src) = MediaSource::CreateFromUri(&uri) {
                    let _ = p.SetSource(&src);
                    let _ = p.Play();
                }
            }
        }
        if let Ok(mut g) = shared.lock() {
            g.base_position_secs = st.seek_time_offset_secs;
            g.position_captured_at = Instant::now();
            g.is_playing = true;
        }
    } else if let Some(ref p) = player_opt {
        if let Ok(sess) = p.PlaybackSession() {
            let ticks = (target_sec * 10_000_000.0) as i64;
            let _ = sess.SetPosition(windows::Foundation::TimeSpan { Duration: ticks });
        }
        sync_player_timeline(player_opt, st, shared);
    }
}

fn toggle_favorite_internal(
    track: ScTrack,
    wic: Option<&IWICImagingFactory>,
    next_art_id: &mut u64,
    shared: &Arc<Mutex<ScSnapshot>>,
    notify_ui: &dyn Fn(),
) {
    let mut added_art_url = None;
    let track_id = track.id;

    if let Ok(mut g) = shared.lock() {
        if let Some(pos) = g.favorites.iter().position(|t| t.id == track.id) {
            g.favorites.remove(pos);
            g.status_msg = "Đã xóa khỏi Yêu thích".to_string();
        } else {
            if !track.artwork_url.is_empty() && !g.thumbs.contains_key(&track.id) {
                added_art_url = Some(track.artwork_url.clone());
            }
            g.favorites.insert(0, track);
            g.status_msg = "♥ Đã lưu vào Yêu thích cá nhân".to_string();
        }
        save_favorites_disk(&g.favorites);
    }
    notify_ui();

    if let (Some(w), Some(url)) = (wic, added_art_url) {
        if let Some(art) = fetch_artwork_wic(w, &url, THUMB_SMALL_SIZE, next_art_id) {
            if let Ok(mut g) = shared.lock() {
                g.thumbs.insert(track_id, art);
            }
            notify_ui();
        }
    }
}

fn tracks_for_source(snap: &ScSnapshot, src: ScQueueSource) -> &[ScTrack] {
    match src {
        ScQueueSource::Playlist(idx) => snap
            .playlists
            .get(idx)
            .map(|p| p.tracks.as_slice())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if !snap.favorites.is_empty() {
                    &snap.favorites
                } else {
                    &snap.search_results
                }
            }),
        ScQueueSource::Favorites if !snap.favorites.is_empty() => &snap.favorites,
        _ if !snap.search_results.is_empty() => &snap.search_results,
        _ if !snap.favorites.is_empty() => &snap.favorites,
        _ => &[],
    }
}

fn pseudo_random_index(len: usize, exclude: Option<usize>) -> usize {
    if len <= 1 {
        return 0;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as usize)
        .unwrap_or(17);
    let mut pick = (nanos.wrapping_mul(1103515245).wrapping_add(12345) >> 16) % len;
    if Some(pick) == exclude {
        pick = (pick + 1) % len;
    }
    pick
}

fn pick_adjacent_track(
    snap: &ScSnapshot,
    step: isize,
    shuffle_history: &mut Vec<u64>,
) -> Option<(ScTrack, ScQueueSource)> {
    let cur = snap.current_track.as_ref()?;
    let list = tracks_for_source(snap, snap.queue_source);
    if list.is_empty() {
        return None;
    }

    let cur_idx = list.iter().position(|t| t.id == cur.id);

    if snap.shuffle_enabled && list.len() > 1 {
        if step < 0 {
            while let Some(prev_id) = shuffle_history.pop() {
                if prev_id != cur.id {
                    if let Some(found) = list.iter().find(|t| t.id == prev_id) {
                        return Some((found.clone(), snap.queue_source));
                    }
                }
            }
        } else {
            shuffle_history.push(cur.id);
            if shuffle_history.len() > 40 {
                shuffle_history.remove(0);
            }
        }
        let next_idx = pseudo_random_index(list.len(), cur_idx);
        return Some((list[next_idx].clone(), snap.queue_source));
    }

    let base_idx = cur_idx.unwrap_or(0) as isize;
    let len = list.len() as isize;
    let next_idx = ((base_idx + step) % len + len) % len;
    Some((list[next_idx as usize].clone(), snap.queue_source))
}

#[allow(clippy::too_many_arguments)]
fn play_sc_track(
    track: &ScTrack,
    source: ScQueueSource,
    start_at_secs: f64,
    player_opt: &Option<MediaPlayer>,
    proxy_port: u16,
    active_job: &Arc<Mutex<Option<HlsStreamJob>>>,
    active_stream_id: &Arc<AtomicU64>,
    client_id: &mut String,
    wic: Option<&IWICImagingFactory>,
    next_art_id: &mut u64,
    st: &mut StreamState,
    shared: &Arc<Mutex<ScSnapshot>>,
    notify_ui: &dyn Fn(),
) {
    let mut resolved_track = track.clone();
    if resolved_track.permalink_url.is_empty() {
        let q = format!("{} {}", resolved_track.title, resolved_track.artist);
        if let Ok(mut found) = search_soundcloud_tracks(&q, 1, client_id) {
            if let Some(first) = found.pop() {
                resolved_track = first;
            }
        }
    }

    if let Ok(mut g) = shared.lock() {
        g.active_mode = true;
        g.suspended_for_external = false;
        g.is_buffering = true;
        g.is_playing = true;
        g.queue_source = source;
        g.current_track = Some(resolved_track.clone());
        g.duration_secs = (resolved_track.duration_ms as f64) / 1000.0;
        g.base_position_secs = start_at_secs;
        g.position_captured_at = Instant::now();
        g.status_msg = format!("Đang kết nối: {}...", resolved_track.title);
    }
    notify_ui();

    if let Some(w) = wic {
        if !resolved_track.artwork_url.is_empty() {
            let hi_url = resolved_track.artwork_url.replace("-large.", "-t300x300.");
            if let Some(cover) = fetch_artwork_wic(w, &hi_url, ALBUM_ART_SIZE, next_art_id)
                .or_else(|| {
                    fetch_artwork_wic(w, &resolved_track.artwork_url, ALBUM_ART_SIZE, next_art_id)
                })
            {
                if let Ok(mut g) = shared.lock() {
                    g.current_cover = Some(cover);
                }
                notify_ui();
            }
        } else if let Ok(mut g) = shared.lock() {
            g.current_cover = None;
        }
    }

    st.seek_time_offset_secs = 0.0;
    st.last_good_pos_secs = start_at_secs;
    st.paused_since = None;
    st.seg_durations.clear();
    st.full_init = None;
    st.full_segs.clear();

    match resolve_track_stream(resolved_track.id, client_id) {
        Ok(ResolvedStream::Progressive(mp3_url)) => {
            st.stream_resolved_at = Instant::now();
            let sid = active_stream_id.fetch_add(1, Ordering::Relaxed) + 1;
            active_stream_id.store(sid, Ordering::Relaxed);
            if let Some(ref p) = player_opt {
                if let Ok(uri) = Uri::CreateUri(&HSTRING::from(mp3_url)) {
                    if let Ok(src) = MediaSource::CreateFromUri(&uri) {
                        let _ = p.SetSource(&src);
                        if start_at_secs > 1.0 {
                            if let Ok(sess) = p.PlaybackSession() {
                                let ticks = (start_at_secs * 10_000_000.0) as i64;
                                let _ = sess.SetPosition(windows::Foundation::TimeSpan {
                                    Duration: ticks,
                                });
                            }
                        }
                        let _ = p.Play();
                    }
                }
            }
            if let Ok(mut g) = shared.lock() {
                g.is_buffering = false;
                g.is_playing = true;
                g.base_position_secs = start_at_secs;
                g.position_captured_at = Instant::now();
                g.status_msg = format!("♪ SoundCloud • {}", resolved_track.artist);
            }
            notify_ui();
        }
        Ok(ResolvedStream::Hls {
            mime,
            init_url,
            segments,
            seg_durations,
        }) => {
            if proxy_port == 0 || segments.is_empty() {
                if let Ok(mut g) = shared.lock() {
                    g.is_buffering = false;
                    g.is_playing = false;
                    g.status_msg = "Không thể khởi tạo luồng phát HLS".to_string();
                }
                notify_ui();
                return;
            }

            st.stream_resolved_at = Instant::now();
            st.mime = mime;
            st.full_init = init_url.clone();
            st.full_segs = segments;
            st.seg_durations = seg_durations;

            // Start directly at `start_at_secs` segment (0 if fresh track, or saved offset if resuming!)
            let mut acc = 0.0f64;
            let mut start_idx = 0usize;
            if start_at_secs > 2.0 {
                for (idx, &sd) in st.seg_durations.iter().enumerate() {
                    if acc + sd > start_at_secs {
                        start_idx = idx;
                        break;
                    }
                    acc += sd;
                    start_idx = idx + 1;
                }
                start_idx = start_idx.min(st.full_segs.len() - 1);
            }
            st.seek_time_offset_secs = acc;
            st.last_good_pos_secs = acc;

            let sid = active_stream_id.fetch_add(1, Ordering::Relaxed) + 1;
            active_stream_id.store(sid, Ordering::Relaxed);

            let job = HlsStreamJob {
                stream_id: sid,
                mime,
                init_url,
                segments: st.full_segs[start_idx..].to_vec(),
            };
            if let Ok(mut jg) = active_job.lock() {
                *jg = Some(job);
            }

            if let Some(ref p) = player_opt {
                let ext = if mime == "audio/mp4" { "m4a" } else { "mp3" };
                let local_url = format!("http://127.0.0.1:{}/stream/{}.{}", proxy_port, sid, ext);
                if let Ok(uri) = Uri::CreateUri(&HSTRING::from(local_url)) {
                    if let Ok(src) = MediaSource::CreateFromUri(&uri) {
                        let _ = p.SetSource(&src);
                        let _ = p.Play();
                    }
                }
            }

            if let Ok(mut g) = shared.lock() {
                g.is_buffering = false;
                g.is_playing = true;
                g.base_position_secs = acc;
                g.position_captured_at = Instant::now();
                g.status_msg = format!("♪ SoundCloud • {}", resolved_track.artist);
            }
            notify_ui();
        }
        Err(err_msg) => {
            if let Ok(mut g) = shared.lock() {
                g.is_buffering = false;
                g.is_playing = false;
                g.status_msg = format!("Lỗi luồng nhạc: {}", err_msg);
            }
            notify_ui();
        }
    }
}

fn sync_player_timeline(
    player_opt: &Option<MediaPlayer>,
    st: &mut StreamState,
    shared: &Arc<Mutex<ScSnapshot>>,
) {
    let Some(ref p) = player_opt else {
        return;
    };
    let Ok(sess) = p.PlaybackSession() else {
        return;
    };
    let state = sess.PlaybackState().unwrap_or(MediaPlaybackState::None);
    let playing = state == MediaPlaybackState::Playing;
    let buffering = state == MediaPlaybackState::Opening || state == MediaPlaybackState::Buffering;
    let pos_ticks = sess.Position().map(|t| t.Duration).unwrap_or(0).max(0);
    let raw_pos_secs = (pos_ticks as f64) / 10_000_000.0;

    if let Ok(mut g) = shared.lock() {
        g.is_playing = playing;
        g.is_buffering = buffering;
        let actual_pos =
            if st.seek_time_offset_secs > 1.0 && raw_pos_secs < st.seek_time_offset_secs * 0.8 {
                st.seek_time_offset_secs + raw_pos_secs
            } else {
                raw_pos_secs
            };
        let clamped = if g.duration_secs > 0.5 {
            actual_pos.clamp(0.0, g.duration_secs)
        } else {
            actual_pos
        };
        if playing || clamped > 0.5 {
            st.last_good_pos_secs = clamped;
        }
        g.base_position_secs = clamped;
        g.position_captured_at = Instant::now();
    }
}

fn format_sec(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// Spawns a cancellable background thread to download thumbnails so Discover/Refresh stays instant!
fn spawn_thumb_batch(
    to_thumb: Vec<(u64, String)>,
    my_gen: u64,
    feed_gen: &Arc<AtomicU64>,
    shared: &Arc<Mutex<ScSnapshot>>,
    notify_hwnd: HWND,
    notify_pending: &Arc<AtomicBool>,
) {
    let fg = Arc::clone(feed_gen);
    let sh = Arc::clone(shared);
    let np = Arc::clone(notify_pending);
    let hwnd_raw = notify_hwnd.0 as isize;
    thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let Ok(wic): Result<IWICImagingFactory, _> =
            (unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) })
        else {
            return;
        };
        let mut art_id = (my_gen.wrapping_mul(1000)).max(50_000);
        for (tid, url) in to_thumb.into_iter().take(18) {
            if fg.load(Ordering::Relaxed) != my_gen {
                return;
            }
            let already = sh
                .lock()
                .map(|g| g.thumbs.contains_key(&tid))
                .unwrap_or(false);
            if already {
                continue;
            }
            if let Some(art) = fetch_artwork_wic(&wic, &url, THUMB_SMALL_SIZE, &mut art_id) {
                if fg.load(Ordering::Relaxed) != my_gen {
                    return;
                }
                if let Ok(mut g) = sh.lock() {
                    g.thumbs.insert(tid, art);
                }
                if !np.swap(true, Ordering::AcqRel) {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_SC_UPDATED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        }
    });
}

/// Picks randomized queries, offsets, filters out recently seen tracks, and shuffles results
/// so every open or refresh of Discover brings genuinely fresh tracks!
#[allow(clippy::too_many_arguments)]
fn perform_discover(
    mood_idx: usize,
    st: &mut StreamState,
    client_id: &mut String,
    feed_gen: &Arc<AtomicU64>,
    shared: &Arc<Mutex<ScSnapshot>>,
    notify_hwnd: HWND,
    notify_pending: &Arc<AtomicBool>,
    notify_ui: &dyn Fn(),
) {
    let my_gen = feed_gen.fetch_add(1, Ordering::Relaxed) + 1;
    let pool = mood_query_pool(mood_idx);
    let mut pick_idx = (st.next_rand() as usize) % pool.len();
    if pool.len() > 1 && pool[pick_idx] == st.last_discover_query {
        pick_idx = (pick_idx + 1 + ((st.next_rand() as usize) % (pool.len() - 1))) % pool.len();
    }
    let query_a = pool[pick_idx];

    // Pick a second distinct query to blend two vibes together (especially rich in Mix mode!)
    let mut pick_b = (st.next_rand() as usize) % pool.len();
    if pool.len() > 1 && pick_b == pick_idx {
        pick_b = (pick_b + 1) % pool.len();
    }
    let query_b = pool[pick_b];

    let offsets = [0usize, 10, 20, 32, 45, 60];
    let offset_a = offsets[(st.next_rand() as usize) % offsets.len()];
    let offset_b = offsets[(st.next_rand() as usize) % offsets.len()];

    st.last_discover_query = query_a.to_string();
    st.last_discover_at = Some(Instant::now());

    if let Ok(mut g) = shared.lock() {
        g.is_searching = true;
        g.status_msg = format!("Đang làm mới gợi ý ({})...", query_a);
    }
    notify_ui();

    let mut combined: Vec<ScTrack> = Vec::new();
    let mut last_err: Option<String> = None;

    for (q, off) in [(query_a, offset_a), (query_b, offset_b)] {
        match search_soundcloud_tracks_offset(q, 20, off, client_id) {
            Ok(mut batch) => {
                if batch.len() < 5 && off > 0 {
                    if let Ok(fallback) = search_soundcloud_tracks_offset(q, 20, 0, client_id) {
                        batch = fallback;
                    }
                }
                for t in batch {
                    if !combined.iter().any(|x| x.id == t.id) {
                        combined.push(t);
                    }
                }
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }

    if combined.is_empty() {
        if let Ok(mut g) = shared.lock() {
            g.is_searching = false;
            g.status_msg = match last_err {
                Some(e) => format!("Lỗi kết nối SoundCloud: {}", e),
                None => "Không tải được gợi ý mới, hãy thử nhấn Đổi".to_string(),
            };
        }
        notify_ui();
        return;
    }

    // Prioritize unseen tracks so consecutive refreshes don't repeat the same songs!
    let mut unseen: Vec<ScTrack> = Vec::new();
    let mut seen: Vec<ScTrack> = Vec::new();
    for t in combined {
        if st.seen_discover_ids.contains(&t.id) {
            seen.push(t);
        } else {
            unseen.push(t);
        }
    }

    st.shuffle_tracks(&mut unseen);
    st.shuffle_tracks(&mut seen);

    let mut final_tracks: Vec<ScTrack> = Vec::with_capacity(18);
    for t in unseen.into_iter().chain(seen.into_iter()) {
        // Skip duplicate titles from different re-uploaders
        let tl = t.title.to_lowercase();
        if final_tracks.iter().any(|x| x.title.to_lowercase() == tl) {
            continue;
        }
        final_tracks.push(t);
        if final_tracks.len() >= 18 {
            break;
        }
    }

    // Record shown track IDs (rolling window of 120 tracks)
    for t in &final_tracks {
        if !st.seen_discover_ids.contains(&t.id) {
            st.seen_discover_ids.push(t.id);
        }
    }
    if st.seen_discover_ids.len() > 120 {
        let excess = st.seen_discover_ids.len() - 120;
        st.seen_discover_ids.drain(0..excess);
    }

    let to_thumb: Vec<(u64, String)> = final_tracks
        .iter()
        .filter(|t| !t.artwork_url.is_empty())
        .map(|t| (t.id, t.artwork_url.clone()))
        .collect();
    let count = final_tracks.len();

    if let Ok(mut g) = shared.lock() {
        g.is_searching = false;
        g.search_results = final_tracks;
        g.status_msg = format!("♪ {} gợi ý mới • {} & {}", count, query_a, query_b);
    }
    notify_ui();

    if !to_thumb.is_empty() {
        spawn_thumb_batch(to_thumb, my_gen, feed_gen, shared, notify_hwnd, notify_pending);
    }
}

#[allow(clippy::too_many_arguments)]
fn perform_search(
    query: &str,
    offset: usize,
    user_initiated: bool,
    client_id: &mut String,
    feed_gen: &Arc<AtomicU64>,
    shared: &Arc<Mutex<ScSnapshot>>,
    notify_hwnd: HWND,
    notify_pending: &Arc<AtomicBool>,
    notify_ui: &dyn Fn(),
) {
    let my_gen = feed_gen.fetch_add(1, Ordering::Relaxed) + 1;
    if let Ok(mut g) = shared.lock() {
        g.is_searching = true;
        g.status_msg = if user_initiated {
            format!("Đang tìm \"{}\"...", query)
        } else {
            "Đang tải gợi ý SoundCloud...".to_string()
        };
    }
    notify_ui();

    match search_soundcloud_tracks_offset(query, 18, offset, client_id) {
        Ok(tracks) => {
            let count = tracks.len();
            let to_thumb: Vec<(u64, String)> = tracks
                .iter()
                .filter(|t| !t.artwork_url.is_empty())
                .map(|t| (t.id, t.artwork_url.clone()))
                .collect();

            if let Ok(mut g) = shared.lock() {
                g.is_searching = false;
                g.search_results = tracks;
                g.status_msg = if count == 0 {
                    "Không tìm thấy bài hát phù hợp".to_string()
                } else if user_initiated {
                    format!("Tìm thấy {} bài hát trên SoundCloud", count)
                } else {
                    "Khám phá nhạc thịnh hành SoundCloud".to_string()
                };
            }
            notify_ui();

            if !to_thumb.is_empty() {
                spawn_thumb_batch(to_thumb, my_gen, feed_gen, shared, notify_hwnd, notify_pending);
            }
        }
        Err(e) => {
            if let Ok(mut g) = shared.lock() {
                g.is_searching = false;
                g.status_msg = format!("Lỗi kết nối SoundCloud: {}", e);
            }
            notify_ui();
        }
    }
}

fn fetch_artwork_wic(
    wic: &IWICImagingFactory,
    url: &str,
    size: u32,
    next_id: &mut u64,
) -> Option<AlbumArtData> {
    let (code, bytes) = http_get_bytes(url).ok()?;
    if code != 200 || bytes.is_empty() {
        return None;
    }
    let mut art = decode_image_bytes_wic(wic, &bytes, size)?;
    art.id = *next_id;
    *next_id = next_id.wrapping_add(1).max(1);
    Some(art)
}

enum ResolvedStream {
    Progressive(String),
    Hls {
        mime: &'static str,
        init_url: Option<String>,
        segments: Vec<String>,
        seg_durations: Vec<f64>,
    },
}

fn resolve_track_stream(track_id: u64, client_id: &mut String) -> Result<ResolvedStream, String> {
    if client_id.is_empty() {
        *client_id = discover_fresh_client_id().unwrap_or_else(|| SEED_CLIENT_ID.to_string());
    }

    let mut url = format!(
        "https://api-v2.soundcloud.com/tracks/{}?client_id={}",
        track_id, client_id
    );
    let (mut code, mut body) = http_get_bytes(&url)?;
    if code == 401 || code == 403 {
        if let Some(fresh) = discover_fresh_client_id() {
            *client_id = fresh;
            save_cached_client_id(client_id);
            url = format!(
                "https://api-v2.soundcloud.com/tracks/{}?client_id={}",
                track_id, client_id
            );
            let res = http_get_bytes(&url)?;
            code = res.0;
            body = res.1;
        }
    }
    if code != 200 {
        return Err(format!("HTTP {}", code));
    }

    let text = String::from_utf8_lossy(&body);
    let root = parse_json(&text).ok_or_else(|| "JSON lỗi".to_string())?;
    let track_auth = root.get_str("track_authorization").unwrap_or("");

    let transcodings = root
        .get("media")
        .and_then(|m| m.get("transcodings"))
        .and_then(|t| t.as_array())
        .ok_or_else(|| "Bài hát bị giới hạn vùng/bản quyền".to_string())?;

    let mut candidates: Vec<(i32, &str, &str, &str)> = Vec::new();
    for tc in transcodings {
        let Some(t_url) = tc.get_str("url") else {
            continue;
        };
        if tc.get_bool("snipped").unwrap_or(false) {
            continue;
        }
        let fmt = tc.get("format");
        let proto = fmt.and_then(|f| f.get_str("protocol")).unwrap_or("");
        let mime = fmt.and_then(|f| f.get_str("mime_type")).unwrap_or("");

        let rank = if proto == "progressive" && mime.contains("mpeg") {
            1
        } else if proto == "hls" && mime.contains("audio/mp4") {
            2
        } else if proto == "hls" && mime == "audio/mpeg" {
            3
        } else if proto == "hls" {
            4
        } else {
            9
        };
        if rank < 9 {
            candidates.push((rank, proto, mime, t_url));
        }
    }
    candidates.sort_by_key(|c| c.0);

    for (_, proto, mime, tc_url) in candidates {
        let sep = if tc_url.contains('?') { '&' } else { '?' };
        let mut req_url = format!("{}{}client_id={}", tc_url, sep, client_id);
        if !track_auth.is_empty() {
            req_url.push_str("&track_authorization=");
            req_url.push_str(&url_encode(track_auth));
        }

        let Ok((sc, sbody)) = http_get_bytes(&req_url) else {
            continue;
        };
        if sc != 200 {
            continue;
        }
        let stext = String::from_utf8_lossy(&sbody);
        let Some(sjson) = parse_json(&stext) else {
            continue;
        };
        let Some(stream_url) = sjson.get_str("url") else {
            continue;
        };
        if stream_url.is_empty() {
            continue;
        }

        if proto == "progressive" {
            return Ok(ResolvedStream::Progressive(stream_url.to_string()));
        }

        let Ok((mc, mbody)) = http_get_bytes(stream_url) else {
            continue;
        };
        if mc != 200 {
            continue;
        }
        let m3u = String::from_utf8_lossy(&mbody);
        let (init_url, segments, seg_durations) = parse_m3u8_playlist(&m3u);
        if !segments.is_empty() {
            let out_mime = if init_url.is_some() || mime.contains("mp4") {
                "audio/mp4"
            } else {
                "audio/mpeg"
            };
            return Ok(ResolvedStream::Hls {
                mime: out_mime,
                init_url,
                segments,
                seg_durations,
            });
        }
    }

    Err("Không tìm được luồng phát khả dụng".to_string())
}

fn parse_m3u8_playlist(m3u: &str) -> (Option<String>, Vec<String>, Vec<f64>) {
    let mut init_url = None;
    let mut segments = Vec::new();
    let mut durations = Vec::new();
    let mut pending_dur = 10.0f64;

    for raw_line in m3u.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(idx) = rest.find("URI=\"") {
                let after = &rest[idx + 5..];
                if let Some(end_q) = after.find('"') {
                    init_url = Some(after[..end_q].to_string());
                }
            }
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let num_part = rest.split(',').next().unwrap_or("10.0").trim();
            if let Ok(d) = num_part.parse::<f64>() {
                pending_dur = d.max(0.1);
            }
        } else if line.starts_with("https://") || line.starts_with("http://") {
            segments.push(line.to_string());
            durations.push(pending_dur);
            pending_dur = 10.0;
        }
    }

    (init_url, segments, durations)
}

fn search_soundcloud_tracks(
    query: &str,
    limit: usize,
    client_id: &mut String,
) -> Result<Vec<ScTrack>, String> {
    search_soundcloud_tracks_offset(query, limit, 0, client_id)
}

fn search_soundcloud_tracks_offset(
    query: &str,
    limit: usize,
    offset: usize,
    client_id: &mut String,
) -> Result<Vec<ScTrack>, String> {
    if client_id.is_empty() {
        *client_id = discover_fresh_client_id().unwrap_or_else(|| SEED_CLIENT_ID.to_string());
    }

    let encoded_q = url_encode(query);
    let mut url = format!(
        "https://api-v2.soundcloud.com/search/tracks?q={}&client_id={}&limit={}&offset={}",
        encoded_q, client_id, limit, offset
    );

    let (mut code, mut body) = http_get_bytes(&url)?;
    if code == 401 || code == 403 {
        if let Some(fresh) = discover_fresh_client_id() {
            *client_id = fresh;
            save_cached_client_id(client_id);
            url = format!(
                "https://api-v2.soundcloud.com/search/tracks?q={}&client_id={}&limit={}&offset={}",
                encoded_q, client_id, limit, offset
            );
            let res = http_get_bytes(&url)?;
            code = res.0;
            body = res.1;
        }
    }

    if code != 200 {
        return Err(format!("HTTP {}", code));
    }

    let text = String::from_utf8_lossy(&body);
    let root = parse_json(&text).ok_or_else(|| "Phản hồi JSON không hợp lệ".to_string())?;
    let col = root
        .get("collection")
        .and_then(|c| c.as_array())
        .ok_or_else(|| "Không có dữ liệu bài hát".to_string())?;

    let mut out = Vec::with_capacity(col.len());
    for item in col {
        let id = item.get_u64("id").unwrap_or(0);
        if id == 0 {
            continue;
        }
        let policy = item.get_str("policy").unwrap_or("");
        if policy.eq_ignore_ascii_case("BLOCK") || policy.eq_ignore_ascii_case("SNIP") {
            continue;
        }

        let raw_title = item.get_str("title").unwrap_or("");
        let title = clean_media_text(raw_title);
        if title.is_empty() {
            continue;
        }

        let user_obj = item.get("user");
        let raw_artist = item
            .get("publisher_metadata")
            .and_then(|pm| pm.get_str("artist"))
            .filter(|s| !s.trim().is_empty())
            .or_else(|| user_obj.and_then(|u| u.get_str("username")))
            .unwrap_or("SoundCloud");
        let artist = clean_media_text(raw_artist);

        let duration_ms = item
            .get_u64("full_duration")
            .or_else(|| item.get_u64("duration"))
            .unwrap_or(0);

        let artwork_url = item
            .get_str("artwork_url")
            .filter(|s| !s.is_empty())
            .or_else(|| user_obj.and_then(|u| u.get_str("avatar_url")))
            .unwrap_or("")
            .to_string();

        let permalink_url = item.get_str("permalink_url").unwrap_or("").to_string();
        let playback_count = item.get_u64("playback_count").unwrap_or(0);

        out.push(ScTrack {
            id,
            title,
            artist,
            duration_ms,
            artwork_url,
            permalink_url,
            playback_count,
        });
    }

    Ok(out)
}

fn discover_fresh_client_id() -> Option<String> {
    let (code, html_bytes) = http_get_bytes("https://soundcloud.com").ok()?;
    if code != 200 {
        return None;
    }
    let html = String::from_utf8_lossy(&html_bytes);
    let marker = "https://a-v2.sndcdn.com/assets/";
    let mut script_urls = Vec::new();
    let mut rest = html.as_ref();
    while let Some(pos) = rest.find(marker) {
        let sub = &rest[pos..];
        if let Some(end) = sub.find('"').or_else(|| sub.find('\'')) {
            let candidate = &sub[..end];
            if candidate.ends_with(".js") {
                script_urls.push(candidate.to_string());
            }
            rest = &sub[end..];
        } else {
            break;
        }
    }

    for js_url in script_urls.iter().rev().take(6) {
        let Ok((jc, jbytes)) = http_get_bytes(js_url) else {
            continue;
        };
        if jc != 200 {
            continue;
        }
        let js = String::from_utf8_lossy(&jbytes);
        for pat in ["client_id:\"", "client_id=\""] {
            let mut scan = js.as_ref();
            while let Some(idx) = scan.find(pat) {
                let after = &scan[idx + pat.len()..];
                if after.len() >= 33 {
                    let id_cand = &after[..32];
                    let next_ch = after.as_bytes()[32];
                    if next_ch == b'"' && id_cand.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        save_cached_client_id(id_cand);
                        return Some(id_cand.to_string());
                    }
                }
                scan = &after[1.min(after.len())..];
            }
        }
    }
    None
}

fn appdata_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let dir = PathBuf::from(appdata).join("SodaTray");
        let _ = fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

fn load_cached_client_id() -> String {
    let path = appdata_dir().join("sc_client_id.txt");
    if let Ok(s) = fs::read_to_string(path) {
        let t = s.trim();
        if t.len() == 32 && t.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return t.to_string();
        }
    }
    SEED_CLIENT_ID.to_string()
}

fn save_cached_client_id(cid: &str) {
    let path = appdata_dir().join("sc_client_id.txt");
    let _ = fs::write(path, cid);
}

fn favorites_path() -> PathBuf {
    appdata_dir().join("favorites.json")
}

fn playlists_path() -> PathBuf {
    appdata_dir().join("playlists.json")
}

fn parse_track_list_json(arr: &[JsonVal]) -> Vec<ScTrack> {
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let id = item.get_u64("id").unwrap_or(0);
        let title = item.get_str("title").unwrap_or("").to_string();
        if id == 0 || title.is_empty() {
            continue;
        }
        out.push(ScTrack {
            id,
            title,
            artist: item.get_str("artist").unwrap_or("SoundCloud").to_string(),
            duration_ms: item.get_u64("duration_ms").unwrap_or(0),
            artwork_url: item.get_str("artwork_url").unwrap_or("").to_string(),
            permalink_url: item.get_str("permalink_url").unwrap_or("").to_string(),
            playback_count: item.get_u64("playback_count").unwrap_or(0),
        });
    }
    out
}

fn format_track_json(t: &ScTrack) -> String {
    format!(
        "{{\"id\":{},\"title\":\"{}\",\"artist\":\"{}\",\"duration_ms\":{},\"artwork_url\":\"{}\",\"permalink_url\":\"{}\",\"playback_count\":{}}}",
        t.id,
        json_escape(&t.title),
        json_escape(&t.artist),
        t.duration_ms,
        json_escape(&t.artwork_url),
        json_escape(&t.permalink_url),
        t.playback_count
    )
}

pub fn load_favorites_disk() -> Vec<ScTrack> {
    let Ok(raw) = fs::read_to_string(favorites_path()) else {
        return Vec::new();
    };
    let Some(root) = parse_json(&raw) else {
        return Vec::new();
    };
    root.as_array().map(parse_track_list_json).unwrap_or_default()
}

pub fn save_favorites_disk(favs: &[ScTrack]) {
    let mut s = String::from("[\n");
    for (i, t) in favs.iter().enumerate() {
        s.push_str("  ");
        s.push_str(&format_track_json(t));
        if i + 1 < favs.len() {
            s.push(',');
        }
        s.push('\n');
    }
    s.push_str("]\n");
    let _ = fs::write(favorites_path(), s);
}

pub fn load_playlists_disk() -> Vec<UserPlaylist> {
    let Ok(raw) = fs::read_to_string(playlists_path()) else {
        return Vec::new();
    };
    let Some(root) = parse_json(&raw) else {
        return Vec::new();
    };
    let Some(arr) = root.as_array() else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(arr.len());
    for pl_val in arr {
        let name = pl_val
            .get_str("name")
            .unwrap_or("Danh sách của tôi")
            .to_string();
        let tracks = pl_val
            .get("tracks")
            .and_then(|t| t.as_array())
            .map(parse_track_list_json)
            .unwrap_or_default();
        out.push(UserPlaylist { name, tracks });
    }
    out
}

pub fn save_playlists_disk(playlists: &[UserPlaylist]) {
    let mut s = String::from("[\n");
    for (pi, pl) in playlists.iter().enumerate() {
        s.push_str(&format!("  {{\n    \"name\": \"{}\",\n    \"tracks\": [\n", json_escape(&pl.name)));
        for (ti, t) in pl.tracks.iter().enumerate() {
            s.push_str("      ");
            s.push_str(&format_track_json(t));
            if ti + 1 < pl.tracks.len() {
                s.push(',');
            }
            s.push('\n');
        }
        s.push_str("    ]\n  }");
        if pi + 1 < playlists.len() {
            s.push(',');
        }
        s.push('\n');
    }
    s.push_str("]\n");
    let _ = fs::write(playlists_path(), s);
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

fn hash_title_id(title: &str, artist: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in title.to_lowercase().bytes().chain(artist.to_lowercase().bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h | (1u64 << 62)
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

// ============================================================================
// Native WinHTTP Keep-Alive Client
// ============================================================================

struct WinHttpHandle(*mut std::ffi::c_void);
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

fn parse_url_parts(url: &str) -> Option<(bool, String, u16, String)> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
    };

    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };

    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().ok()?),
        None => (host_port.to_string(), if https { 443 } else { 80 }),
    };

    Some((https, host, port, path.to_string()))
}

fn shared_winhttp_session() -> *mut std::ffi::c_void {
    static SESSION: OnceLock<usize> = OnceLock::new();
    let raw = *SESSION.get_or_init(|| unsafe {
        let ua = to_wide_null(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        );
        let h = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if !h.is_null() {
            let _ = WinHttpSetTimeouts(h, 6000, 6000, 10000, 15000);
        }
        h as usize
    });
    raw as *mut std::ffi::c_void
}

fn http_get_bytes(url: &str) -> Result<(u16, Vec<u8>), String> {
    http_get_custom_headers(
        url,
        "Accept: */*\r\nOrigin: https://soundcloud.com\r\nReferer: https://soundcloud.com/\r\n",
    )
}

pub(crate) fn http_get_custom_headers(url: &str, extra_headers: &str) -> Result<(u16, Vec<u8>), String> {
    let (https, host, port, path) =
        parse_url_parts(url).ok_or_else(|| "URL không hợp lệ".to_string())?;

    unsafe {
        let session_ptr = shared_winhttp_session();
        if session_ptr.is_null() {
            return Err("WinHttpOpen thất bại".to_string());
        }

        let host_w = to_wide_null(&host);
        let h_connect = WinHttpHandle(WinHttpConnect(
            session_ptr,
            PCWSTR(host_w.as_ptr()),
            port,
            0,
        ));
        if h_connect.0.is_null() {
            return Err("WinHttpConnect thất bại".to_string());
        }

        let verb_w = to_wide_null("GET");
        let path_w = to_wide_null(&path);
        let flags = if https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let h_req = WinHttpHandle(WinHttpOpenRequest(
            h_connect.0,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ));
        if h_req.0.is_null() {
            return Err("WinHttpOpenRequest thất bại".to_string());
        }

        let hdrs = to_wide_null(extra_headers);
        WinHttpSendRequest(
            h_req.0,
            Some(&hdrs[..hdrs.len() - 1]),
            None,
            0,
            0,
            0,
        )
        .map_err(|_| "Không gửi được yêu cầu mạng".to_string())?;

        WinHttpReceiveResponse(h_req.0, std::ptr::null_mut())
            .map_err(|_| "Không nhận được phản hồi mạng".to_string())?;

        let mut status_code: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            h_req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut _),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|_| "Lỗi đọc HTTP status".to_string())?;

        let mut out = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(h_req.0, &mut avail).is_err() || avail == 0 {
                break;
            }
            let chunk_len = (avail as usize).min(65536);
            let cur_len = out.len();
            out.resize(cur_len + chunk_len, 0u8);
            let mut read: u32 = 0;
            if WinHttpReadData(
                h_req.0,
                out[cur_len..].as_mut_ptr() as *mut _,
                chunk_len as u32,
                &mut read,
            )
            .is_err()
            {
                out.truncate(cur_len);
                break;
            }
            out.truncate(cur_len + read as usize);
            if read == 0 || out.len() > 24 * 1024 * 1024 {
                break;
            }
        }

        Ok((status_code as u16, out))
    }
}

// ============================================================================
// Minimal RFC-8259 Recursive JSON Parser
// ============================================================================

#[derive(Debug, Clone)]
pub(crate) enum JsonVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
}

impl JsonVal {
    pub(crate) fn get(&self, key: &str) -> Option<&JsonVal> {
        if let JsonVal::Obj(entries) = self {
            entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }

    pub(crate) fn get_str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(crate) fn get_u64(&self, key: &str) -> Option<u64> {
        match self.get(key)? {
            JsonVal::Num(n) if *n >= 0.0 => Some(*n as u64),
            _ => None,
        }
    }

    pub(crate) fn get_bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            JsonVal::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[JsonVal]> {
        if let JsonVal::Arr(v) = self {
            Some(v.as_slice())
        } else {
            None
        }
    }
}

pub(crate) fn parse_json(src: &str) -> Option<JsonVal> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    parse_val(bytes, &mut i)
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\r' | b'\n') {
        *i += 1;
    }
}

fn parse_val(b: &[u8], i: &mut usize) -> Option<JsonVal> {
    skip_ws(b, i);
    if *i >= b.len() {
        return None;
    }
    match b[*i] {
        b'"' => parse_str(b, i).map(JsonVal::Str),
        b'{' => parse_obj(b, i),
        b'[' => parse_arr(b, i),
        b't' if b[*i..].starts_with(b"true") => {
            *i += 4;
            Some(JsonVal::Bool(true))
        }
        b'f' if b[*i..].starts_with(b"false") => {
            *i += 5;
            Some(JsonVal::Bool(false))
        }
        b'n' if b[*i..].starts_with(b"null") => {
            *i += 4;
            Some(JsonVal::Null)
        }
        c if c == b'-' || c.is_ascii_digit() => parse_num(b, i),
        _ => None,
    }
}

fn parse_str(b: &[u8], i: &mut usize) -> Option<String> {
    if b.get(*i)? != &b'"' {
        return None;
    }
    *i += 1;
    let mut out = Vec::<u8>::new();

    while *i < b.len() {
        let c = b[*i];
        *i += 1;
        if c == b'"' {
            return Some(String::from_utf8_lossy(&out).into_owned());
        }
        if c == b'\\' {
            let esc = *b.get(*i)?;
            *i += 1;
            match esc {
                b'"' => out.push(b'"'),
                b'\\' => out.push(b'\\'),
                b'/' => out.push(b'/'),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0C),
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'u' => {
                    let u1 = parse_hex4(b, i)?;
                    let ch = if (0xD800..=0xDBFF).contains(&u1)
                        && b.get(*i..*i + 2) == Some(b"\\u")
                    {
                        *i += 2;
                        let u2 = parse_hex4(b, i)?;
                        let cp = 0x10000 + (((u1 as u32 - 0xD800) << 10) | (u2 as u32 - 0xDC00));
                        char::from_u32(cp).unwrap_or('\u{FFFD}')
                    } else {
                        char::from_u32(u1 as u32).unwrap_or('\u{FFFD}')
                    };
                    let mut tmp = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                }
                other => out.push(other),
            }
        } else {
            out.push(c);
        }
    }
    None
}

fn parse_hex4(b: &[u8], i: &mut usize) -> Option<u16> {
    let slice = std::str::from_utf8(b.get(*i..*i + 4)?).ok()?;
    let val = u16::from_str_radix(slice, 16).ok()?;
    *i += 4;
    Some(val)
}

fn parse_num(b: &[u8], i: &mut usize) -> Option<JsonVal> {
    let start = *i;
    while *i < b.len()
        && matches!(
            b[*i],
            b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'
        )
    {
        *i += 1;
    }
    let s = std::str::from_utf8(&b[start..*i]).ok()?;
    let n = s.parse::<f64>().ok()?;
    Some(JsonVal::Num(n))
}

fn parse_arr(b: &[u8], i: &mut usize) -> Option<JsonVal> {
    *i += 1;
    let mut vec = Vec::new();
    loop {
        skip_ws(b, i);
        if *b.get(*i)? == b']' {
            *i += 1;
            return Some(JsonVal::Arr(vec));
        }
        vec.push(parse_val(b, i)?);
        skip_ws(b, i);
        match *b.get(*i)? {
            b',' => *i += 1,
            b']' => {
                *i += 1;
                return Some(JsonVal::Arr(vec));
            }
            _ => return None,
        }
    }
}

fn parse_obj(b: &[u8], i: &mut usize) -> Option<JsonVal> {
    *i += 1;
    let mut entries = Vec::new();
    loop {
        skip_ws(b, i);
        if *b.get(*i)? == b'}' {
            *i += 1;
            return Some(JsonVal::Obj(entries));
        }
        let k = parse_str(b, i)?;
        skip_ws(b, i);
        if *b.get(*i)? != b':' {
            return None;
        }
        *i += 1;
        let v = parse_val(b, i)?;
        entries.push((k, v));
        skip_ws(b, i);
        match *b.get(*i)? {
            b',' => *i += 1,
            b'}' => {
                *i += 1;
                return Some(JsonVal::Obj(entries));
            }
            _ => return None,
        }
    }
}
