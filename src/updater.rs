use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::{
    CreateProcessW, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::soundcloud::{http_get_custom_headers, parse_json};

pub const WM_APP_UPDATER_EVENT: u32 = WM_APP + 20;
pub const WM_APP_UPDATER_RESTART: u32 = WM_APP + 21;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Khi đưa dự án lên GitHub, bạn có thể điền sẵn `"username/SodaTray"` tại đây
/// (hoặc cấu hình trực tiếp ngay trong menu chuột phải / file `config.json`).
pub const DEFAULT_GITHUB_REPO: &str = "mrgame0ver/SodaTray";

const CF_UNICODETEXT_VAL: u32 = 13;
const PERIODIC_CHECK_SECS: u64 = 6 * 3600; // 6 hours

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    UpdateAvailable {
        version: String,
        download_url: String,
    },
    Downloading {
        version: String,
    },
    Applying {
        version: String,
    },
    NoRepoConfigured,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct UpdateSnapshot {
    pub state: UpdateState,
    pub toast_message: Option<String>,
    pub toast_seq: u64,
}

impl Default for UpdateSnapshot {
    fn default() -> Self {
        Self {
            state: UpdateState::Idle,
            toast_message: None,
            toast_seq: 0,
        }
    }
}

pub enum UpdateCommand {
    StartupAutoCheck {
        repo: String,
        auto_install: bool,
    },
    ManualCheck {
        repo: String,
        auto_install: bool,
    },
    DownloadAndInstall {
        version: String,
        download_url: String,
    },
    Shutdown,
}

pub struct UpdateController {
    shared: Arc<Mutex<UpdateSnapshot>>,
    notify_pending: Arc<AtomicBool>,
    tx: Sender<UpdateCommand>,
}

impl UpdateController {
    pub fn spawn(notify_hwnd: HWND, initial_repo: String, auto_update: bool) -> Self {
        cleanup_old_executable();

        let shared = Arc::new(Mutex::new(UpdateSnapshot::default()));
        let notify_pending = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<UpdateCommand>();
        let shared_c = Arc::clone(&shared);
        let pending_c = Arc::clone(&notify_pending);
        let hwnd_raw = notify_hwnd.0 as isize;

        let tx_init = tx.clone();
        if auto_update {
            let _ = tx_init.send(UpdateCommand::StartupAutoCheck {
                repo: initial_repo.clone(),
                auto_install: true,
            });
        }

        thread::spawn(move || {
            updater_worker_loop(
                HWND(hwnd_raw as *mut _),
                shared_c,
                pending_c,
                rx,
                initial_repo,
                auto_update,
            );
        });

        Self {
            shared,
            notify_pending,
            tx,
        }
    }

    pub fn send(&self, cmd: UpdateCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn snapshot(&self) -> UpdateSnapshot {
        self.notify_pending.store(false, Ordering::Release);
        self.shared.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

fn updater_worker_loop(
    notify_hwnd: HWND,
    shared: Arc<Mutex<UpdateSnapshot>>,
    notify_pending: Arc<AtomicBool>,
    rx: Receiver<UpdateCommand>,
    mut last_known_repo: String,
    mut last_auto_flag: bool,
) {
    let notify_ui = || {
        if !notify_pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(notify_hwnd, WM_APP_UPDATER_EVENT, WPARAM(0), LPARAM(0));
            }
        }
    };

    let mut last_periodic_check = Instant::now();

    loop {
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(cmd) => match cmd {
                UpdateCommand::Shutdown => break,
                UpdateCommand::StartupAutoCheck { repo, auto_install } => {
                    last_known_repo = repo.clone();
                    last_auto_flag = auto_install;
                    // Wait 4s after startup so UI & audio attach instantaneously with zero contention
                    thread::sleep(Duration::from_secs(4));
                    let eff_repo = resolve_effective_github_repo(&repo);
                    if eff_repo.is_empty() {
                        if let Ok(mut g) = shared.lock() {
                            g.state = UpdateState::NoRepoConfigured;
                        }
                        continue;
                    }
                    run_github_check(
                        &eff_repo,
                        auto_install,
                        false,
                        notify_hwnd,
                        &shared,
                        &notify_ui,
                    );
                    last_periodic_check = Instant::now();
                }
                UpdateCommand::ManualCheck { repo, auto_install } => {
                    last_known_repo = repo.clone();
                    last_auto_flag = auto_install;
                    let eff_repo = resolve_effective_github_repo(&repo);
                    if eff_repo.is_empty() {
                        push_state(
                            &shared,
                            UpdateState::NoRepoConfigured,
                            Some("Chưa đặt kho GitHub (Copy link repo rồi chọn Đặt kho từ Clipboard)".to_string()),
                            &notify_ui,
                        );
                        continue;
                    }
                    push_state(
                        &shared,
                        UpdateState::Checking,
                        Some(format!("🔄 Đang kiểm tra cập nhật ({})...", eff_repo)),
                        &notify_ui,
                    );
                    run_github_check(
                        &eff_repo,
                        auto_install,
                        true,
                        notify_hwnd,
                        &shared,
                        &notify_ui,
                    );
                    last_periodic_check = Instant::now();
                }
                UpdateCommand::DownloadAndInstall {
                    version,
                    download_url,
                } => {
                    perform_download_and_install(
                        &version,
                        &download_url,
                        notify_hwnd,
                        &shared,
                        &notify_ui,
                    );
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last_auto_flag
                    && last_periodic_check.elapsed() >= Duration::from_secs(PERIODIC_CHECK_SECS)
                {
                    last_periodic_check = Instant::now();
                    let eff_repo = resolve_effective_github_repo(&last_known_repo);
                    if !eff_repo.is_empty() {
                        run_github_check(&eff_repo, true, false, notify_hwnd, &shared, &notify_ui);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn push_state(
    shared: &Arc<Mutex<UpdateSnapshot>>,
    state: UpdateState,
    toast: Option<String>,
    notify_ui: &dyn Fn(),
) {
    if let Ok(mut g) = shared.lock() {
        g.state = state;
        if let Some(msg) = toast {
            g.toast_message = Some(msg);
            g.toast_seq = g.toast_seq.wrapping_add(1);
        }
    }
    notify_ui();
}

fn run_github_check(
    repo: &str,
    auto_install: bool,
    verbose_toast: bool,
    notify_hwnd: HWND,
    shared: &Arc<Mutex<UpdateSnapshot>>,
    notify_ui: &dyn Fn(),
) {
    let api_url = format!("https://api.github.com/repos/{}/releases/latest", repo);
    let headers = "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n";

    let (code, body) = match http_get_custom_headers(&api_url, headers) {
        Ok(r) => r,
        Err(e) => {
            push_state(
                shared,
                UpdateState::Error(e.clone()),
                if verbose_toast {
                    Some(format!("⚠️ Lỗi kết nối GitHub: {}", e))
                } else {
                    None
                },
                notify_ui,
            );
            return;
        }
    };

    if code == 404 {
        push_state(
            shared,
            UpdateState::UpToDate,
            if verbose_toast {
                Some(format!("Kho {} chưa có bản Release nào", repo))
            } else {
                None
            },
            notify_ui,
        );
        return;
    }

    if code != 200 {
        push_state(
            shared,
            UpdateState::Error(format!("GitHub HTTP {}", code)),
            if verbose_toast {
                Some(format!("⚠️ GitHub trả về mã HTTP {}", code))
            } else {
                None
            },
            notify_ui,
        );
        return;
    }

    let text = String::from_utf8_lossy(&body);
    let Some(root) = parse_json(&text) else {
        push_state(
            shared,
            UpdateState::Error("JSON Release không hợp lệ".to_string()),
            if verbose_toast {
                Some("⚠️ Dữ liệu GitHub Release lỗi".to_string())
            } else {
                None
            },
            notify_ui,
        );
        return;
    };

    let tag_raw = root.get_str("tag_name").unwrap_or("").trim();
    if tag_raw.is_empty() {
        push_state(shared, UpdateState::UpToDate, None, notify_ui);
        return;
    }

    if !is_remote_version_newer(CURRENT_VERSION, tag_raw) {
        push_state(
            shared,
            UpdateState::UpToDate,
            if verbose_toast {
                Some(format!("✓ Bạn đang dùng bản mới nhất (v{})", CURRENT_VERSION))
            } else {
                None
            },
            notify_ui,
        );
        return;
    }

    // Find Windows `.exe` asset inside `assets` array
    let mut best_exe_url: Option<String> = None;
    if let Some(assets) = root.get("assets").and_then(|a| a.as_array()) {
        for asset in assets {
            let name = asset.get_str("name").unwrap_or("");
            let dl = asset.get_str("browser_download_url").unwrap_or("");
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".exe") && !dl.is_empty() {
                best_exe_url = Some(dl.to_string());
                if lower.contains("sodatray") {
                    break;
                }
            }
        }
    }

    let clean_ver = tag_raw.trim_start_matches(['v', 'V']).to_string();
    let Some(dl_url) = best_exe_url else {
        push_state(
            shared,
            UpdateState::Error(format!("Bản v{} chưa đính kèm file .exe", clean_ver)),
            if verbose_toast {
                Some(format!("Bản v{} chưa có file SodaTray.exe trên Release", clean_ver))
            } else {
                None
            },
            notify_ui,
        );
        return;
    };

    if auto_install {
        perform_download_and_install(&clean_ver, &dl_url, notify_hwnd, shared, notify_ui);
    } else {
        push_state(
            shared,
            UpdateState::UpdateAvailable {
                version: clean_ver.clone(),
                download_url: dl_url,
            },
            Some(format!("⬆️ Đã có bản mới v{}! Mở menu chuột phải để cập nhật", clean_ver)),
            notify_ui,
        );
    }
}

fn perform_download_and_install(
    version: &str,
    download_url: &str,
    notify_hwnd: HWND,
    shared: &Arc<Mutex<UpdateSnapshot>>,
    notify_ui: &dyn Fn(),
) {
    push_state(
        shared,
        UpdateState::Downloading {
            version: version.to_string(),
        },
        Some(format!("⬇️ Đang tải bản cập nhật v{} từ GitHub...", version)),
        notify_ui,
    );

    let headers = "Accept: application/octet-stream\r\n";
    let (code, bytes) = match http_get_custom_headers(download_url, headers) {
        Ok(r) => r,
        Err(e) => {
            push_state(
                shared,
                UpdateState::UpdateAvailable {
                    version: version.to_string(),
                    download_url: download_url.to_string(),
                },
                Some(format!("⚠️ Tải bản cập nhật thất bại: {}", e)),
                notify_ui,
            );
            return;
        }
    };

    // Validate HTTP 200, minimum realistic size (> 100 KB), and Windows PE "MZ" signature!
    if code != 200 || bytes.len() < 100_000 || &bytes[0..2] != b"MZ" {
        push_state(
            shared,
            UpdateState::UpdateAvailable {
                version: version.to_string(),
                download_url: download_url.to_string(),
            },
            Some("⚠️ File tải về không hợp lệ, đã huỷ cập nhật an toàn".to_string()),
            notify_ui,
        );
        return;
    }

    let Ok(cur_exe) = env::current_exe() else {
        return;
    };
    let new_exe = cur_exe.with_extension("exe.new");
    let old_exe = cur_exe.with_extension("exe.old");

    if fs::write(&new_exe, &bytes).is_err() {
        push_state(
            shared,
            UpdateState::Error("Không ghi được file cập nhật".to_string()),
            Some("⚠️ Không đủ quyền ghi thư mục ứng dụng".to_string()),
            notify_ui,
        );
        return;
    }

    push_state(
        shared,
        UpdateState::Applying {
            version: version.to_string(),
        },
        Some(format!("✨ Đang áp dụng bản v{} và khởi động lại...", version)),
        notify_ui,
    );

    let _ = fs::remove_file(&old_exe);

    // Strategy 1: Atomic NTFS live-rename (`SodaTray.exe` -> `SodaTray.exe.old`, `SodaTray.exe.new` -> `SodaTray.exe`)
    let swapped_atomically =
        fs::rename(&cur_exe, &old_exe).is_ok() && fs::rename(&new_exe, &cur_exe).is_ok();

    let cmd_line = if swapped_atomically {
        format!(
            "cmd.exe /C \"ping 127.0.0.1 -n 2 > nul & start \"\" \"{}\" & del /f /q \"{}\" > nul 2>&1\"",
            cur_exe.display(),
            old_exe.display()
        )
    } else {
        // Strategy 2 fallback: wait for current instance to exit, move `.exe.new` over `.exe`, then relaunch
        let _ = fs::rename(&old_exe, &cur_exe);
        format!(
            "cmd.exe /C \"ping 127.0.0.1 -n 3 > nul & move /y \"{}\" \"{}\" > nul & start \"\" \"{}\"\"",
            new_exe.display(),
            cur_exe.display(),
            cur_exe.display()
        )
    };

    if spawn_hidden_cmd(&cmd_line) {
        unsafe {
            let _ = PostMessageW(notify_hwnd, WM_APP_UPDATER_RESTART, WPARAM(0), LPARAM(0));
        }
    }
}

fn spawn_hidden_cmd(cmd_line: &str) -> bool {
    unsafe {
        let mut wide: Vec<u16> = cmd_line.encode_utf16().collect();
        wide.push(0);
        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        let ok = CreateProcessW(
            None,
            PWSTR(wide.as_mut_ptr()),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            None,
            &si,
            &mut pi,
        )
        .is_ok();
        if ok {
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
        }
        ok
    }
}

pub fn cleanup_old_executable() {
    if let Ok(cur_exe) = env::current_exe() {
        let old_exe = cur_exe.with_extension("exe.old");
        if old_exe.exists() {
            let _ = fs::remove_file(old_exe);
        }
    }
}

pub fn resolve_effective_github_repo(configured: &str) -> String {
    if let Some(norm) = normalize_github_repo(configured) {
        return norm;
    }
    if let Some(norm) = normalize_github_repo(DEFAULT_GITHUB_REPO) {
        return norm;
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Ok(raw) = fs::read_to_string(dir.join("github_repo.txt")) {
                if let Some(norm) = normalize_github_repo(&raw) {
                    return norm;
                }
            }
            if let Some(git_repo) = detect_repo_from_git_dir(dir) {
                return git_repo;
            }
        }
    }
    if let Ok(cwd) = env::current_dir() {
        if let Some(git_repo) = detect_repo_from_git_dir(&cwd) {
            return git_repo;
        }
    }
    String::new()
}

fn detect_repo_from_git_dir(start_dir: &Path) -> Option<String> {
    let mut cur: Option<&Path> = Some(start_dir);
    for _ in 0..3 {
        let d = cur?;
        let git_cfg: PathBuf = d.join(".git").join("config");
        if let Ok(content) = fs::read_to_string(git_cfg) {
            for line in content.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("url") {
                    if let Some((_, url_part)) = rest.split_once('=') {
                        if let Some(norm) = normalize_github_repo(url_part.trim()) {
                            return Some(norm);
                        }
                    }
                }
            }
        }
        cur = d.parent();
    }
    None
}

/// Normalizes `"owner/repo"`, `"https://github.com/owner/repo.git"`, `"git@github.com:owner/repo"` -> `"owner/repo"`
pub fn normalize_github_repo(raw: &str) -> Option<String> {
    let mut s = raw.trim().trim_matches('"').trim_matches('\'').trim();
    if s.is_empty() {
        return None;
    }
    if let Some(after) = s.strip_prefix("https://github.com/") {
        s = after;
    } else if let Some(after) = s.strip_prefix("http://github.com/") {
        s = after;
    } else if let Some(after) = s.strip_prefix("github.com/") {
        s = after;
    } else if let Some(after) = s.strip_prefix("git@github.com:") {
        s = after;
    }

    s = s.trim_matches('/');
    let mut parts = s.split('/');
    let owner = parts.next()?.trim();
    let repo_raw = parts.next()?.trim();
    let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);

    let valid_token = |tok: &str| -> bool {
        !tok.is_empty()
            && tok.len() <= 80
            && tok
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };

    if valid_token(owner) && valid_token(repo) {
        Some(format!("{}/{}", owner, repo))
    } else {
        None
    }
}

pub fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let mut result = None;
        if let Ok(hdata) = GetClipboardData(CF_UNICODETEXT_VAL) {
            let ptr = GlobalLock(windows::Win32::Foundation::HGLOBAL(hdata.0)) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while len < 512 && *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                result = Some(String::from_utf16_lossy(slice));
                let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(hdata.0));
            }
        }
        let _ = CloseClipboard();
        result
    }
}

fn parse_semver_tuple(v: &str) -> (u32, u32, u32) {
    let clean = v
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("");
    let mut nums = clean.split('.').map(|p| p.trim().parse::<u32>().unwrap_or(0));
    (
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
    )
}

pub fn is_remote_version_newer(local: &str, remote: &str) -> bool {
    parse_semver_tuple(remote) > parse_semver_tuple(local)
}
