# SodaTray (汽水音乐 Taskbar Player, Real-time Visualizer & Native SoundCloud for Windows)

Ứng dụng điều khiển nhạc, hiển thị sóng âm thời gian thực và nghe nhạc trực tiếp **SoundCloud** siêu nhẹ nhúng trên thanh **Taskbar Windows 10/11**, lấy cảm hứng từ **汽水音乐 (Soda Music)** và **MotlySCL**. Được viết **100% bằng Rust thuần (`windows-rs`)**, không dùng WebView/Electron, không thư viện ngoài nặng nề.

## Tính năng nổi bật

- **Siêu nhẹ & Mượt mà**: File `.exe` độc lập chỉ ~`640 KB`, tiêu thụ ~`10–14 MB` RAM khi nghỉ (và ~`28–30 MB` khi stream SoundCloud) cùng **0% CPU** khi nhạc tạm dừng.
- **Chuyển Tab Âm Thanh Thông Minh & Tự Động Khôi Phục (Audio Tab Handoff & Auto-Resume)**:
  - Khi đang nghe một bản nhạc hoặc mixset dài trên **SoundCloud** và bạn mở tab khác có âm thanh (như lướt video **Facebook**, **YouTube** trên trình duyệt), thanh Taskbar sẽ chạy **hiệu ứng trượt chuyển tab mượt mà**, hiển thị thẻ tab SoundCloud chờ phía sau ảnh bìa (`<Nguồn ngoài> ⇄ ⏸ SoundCloud`) và giữ nguyên luồng stream cùng mốc thời gian chính xác.
  - Ngay khi âm thanh trên Facebook/YouTube kết thúc hoặc đóng tab, `SodaTray` sẽ **tự động chuyển tab ngược về SoundCloud và tiếp tục phát mượt mà (kèm fade-in âm lượng nhẹ)** ngay tại đúng giây đang nghe dở mà không bị đứt quãng.
- **3 Tab SoundCloud Tích Hợp (`Khám phá` · `♥ Thích` · `☰ Playlist`)**:
  - **Nhấn chuột trái vào giữa thanh nhạc** trên Taskbar để mở popup **SoundCloud** ngay phía trên Taskbar, stream trực tiếp định dạng **CMAF fMP4 HLS (`aac_96k`)** và **MP3 Progressive** dưới `0.4 giây` không cần trình duyệt.
  - **Tab `Khám phá` đa dạng & luôn mới mẻ**: Chọn nhanh 6 chủ đề (`Tất cả`, `V-Pop`, `Chill`, `Remix`, `Rap`, `Quốc tế`) với hơn 50 từ khóa pha trộn ngẫu nhiên, phân trang `offset` động, cơ chế chống lặp bài vừa hiển thị và nút **`↻ Đổi`** để làm mới danh sách bất cứ lúc nào (cũng tự động làm mới khi mở lại sau 2 phút).
  - **Tab `☰ Playlist` (Playlist của tôi)**: Quản lý nhiều danh sách phát cá nhân (`%APPDATA%\SodaTray\playlists.json`), đồng bộ nhanh từ danh sách Đã thích (`♥ Đồng bộ`), thêm bài bằng nút `+` trên từng dòng nhạc, **kéo thả chuột trực tiếp (hoặc nhấn `↑` / `↓`) để sắp xếp thứ tự bài hát**, và bật/tắt chế độ **`⇄ Ngẫu nhiên` (Shuffle)** hoặc **`↻ Thứ tự`**.
- **Nút Trái Tim `♥` & Danh Sách Yêu Thích Cá Nhân (`favorites.json`)**:
  - Nút **`♡` / `♥`** nằm ngay bên cạnh cụm điều khiển `|◀` `||` `▶|` trên thanh Taskbar (và trên từng dòng kết quả SoundCloud) giúp lưu nhanh bài hát từ cả SoundCloud lẫn trình phát ngoài vào tab **`♥ Thích`**.
- **Điều Khiển SMTC Đa Ứng Dụng Chính Xác**:
  - Tự động theo dõi ứng dụng vừa chuyển sang trạng thái `Playing` gần nhất và khóa lệnh `Next` / `Prev` / `Play` đúng vào phiên đang hiển thị (không bao giờ nhảy nhầm về ứng dụng cũ đã tắt/tạm dừng).
- **5 Chế độ Sóng Nhạc Thời Gian Thực (WASAPI Loopback + FFT 1024 điểm)** & **5 Bảng Màu**:
  - `Spectrum Bars & Peak Caps`, `Mirror Soundwave`, `Fluid Silk Ribbon (汽水)`, `Live Oscilloscope`, `Fizzy Bubbles`.
  - Vị trí mặc định khi mở lần đầu nằm **sát mép trái Taskbar** (`FarLeft`), **tự động nhận diện `Taskbar alignment` (căn giữa / căn trái trên Windows 11, nút Widgets, và thanh Taskbar truyền thống Windows 10)** để tự dịch chuyển né vùng icon ứng dụng không bao giờ đè lên nút Start hay icon đang mở; tự chuyển sang chế độ nổi khi Taskbar đặt dọc.
- **Đa Ngôn Ngữ Đồng Bộ 100% (`i18n.rs` — Mặc định Tiếng Việt thuần)**:
  - Tích hợp 5 ngôn ngữ hoàn chỉnh không pha trộn ngoại ngữ: **Tiếng Việt (mặc định)**, **English**, **中文 (简体)**, **日本語**, **한국어** — chuyển đổi tức thì ngay trong menu chuột phải **`🌐 Ngôn ngữ`**.
- **Độ Ổn Định & Tương Thích Cao Giữa Windows 10 & Windows 11**:
  - Tự động nhận diện và chuyển kênh thu sóng âm WASAPI Loopback khi người dùng cắm/rút hoặc đổi thiết bị phát mặc định (Loa ↔ Tai nghe Bluetooth / USB / HDMI).
  - Hỗ trợ DPI đa màn hình (`MonitorFromRect` + fallback GDI `LOGPIXELSX` cho Windows 10 cũ), tự phục hồi tức thì khi `explorer.exe` khởi động lại hoặc đổi độ phân giải màn hình.
- **Tự Động Kiểm Tra & Tự Cập Nhật Từ GitHub Releases (`updater.rs`)**:
  - Tự động kiểm tra bản phát hành mới trên GitHub Releases (`api.github.com/repos/<owner>/<repo>/releases/latest`) sau khi khởi động và định kỳ ngầm, hoặc kiểm tra ngay qua menu chuột phải **`🔄 Cập nhật tự động`**.
  - Khi có phiên bản mới hơn, ứng dụng tự tải `SodaTray.exe` về, xác thực chữ ký PE `MZ`, hoán đổi file thực thi nguyên tử và tự khởi động lại sang bản mới mượt mà.
  - Đi kèm sẵn GitHub Actions [`.github/workflows/release.yml`](.github/workflows/release.yml): khi đẩy tag dạng `v1.0.1` lên GitHub, hệ thống tự động build `SodaTray.exe` và xuất bản Release chuẩn.

## Hướng dẫn cập nhật từ GitHub

Ứng dụng đã được cấu hình sẵn tự động kiểm tra và cập nhật từ **[github.com/mrgame0ver/SodaTray](https://github.com/mrgame0ver/SodaTray)**.

- **Kiểm tra thủ công**: Chuột phải vào thanh nhạc → **`Cập nhật tự động`** → **`Kiểm tra bản cập nhật mới ngay`**.
- **Phát hành bản mới**: Tăng `version` trong `Cargo.toml` (ví dụ `"1.1.1"`), commit và đẩy tag:
  ```powershell
  git tag v1.1.1
  git push origin main --tags
  ```
  GitHub Actions (`.github/workflows/release.yml`) sẽ tự động biên dịch `SodaTray.exe` và đăng lên trang Releases để ứng dụng của người dùng tự cập nhật về.

## Biên dịch

```powershell
cargo build --release
```
