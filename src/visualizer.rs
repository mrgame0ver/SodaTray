use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

pub const NUM_BARS: usize = 28;
pub const WAVE_POINTS: usize = 56;
pub const MAX_BUBBLES: usize = 22;

const FFT_SIZE: usize = 1024;
// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT.Data1 == 3, WAVE_FORMAT_IEEE_FLOAT == 3, WAVE_FORMAT_PCM == 1, WAVE_FORMAT_EXTENSIBLE == 0xFFFE
const TAG_PCM: u16 = 1;
const TAG_IEEE_FLOAT: u16 = 3;
const TAG_EXTENSIBLE: u16 = 0xFFFE;

#[derive(Debug, Clone, Copy, Default)]
pub struct BubbleParticle {
    pub x_norm: f32, // 0.0 .. 1.0 across bar width
    pub y_norm: f32, // 0.0 (bottom) .. 1.0 (top)
    pub radius: f32, // logical px
    pub speed: f32,
    pub phase: f32,
    pub alpha: f32,
}

#[derive(Clone)]
pub struct AudioVisSnapshot {
    /// Smoothed spectrum magnitudes (0.0 ..= 1.0) across logarithmic frequency bands
    pub bars: [f32; NUM_BARS],
    /// Floating peak-hold caps (0.0 ..= 1.0)
    pub peaks: [f32; NUM_BARS],
    /// Smooth time-domain waveform (-1.0 ..= 1.0) with tapered edges
    pub waveform: [f32; WAVE_POINTS],
    /// Real-time low-frequency kick/bass pulse (0.0 ..= 1.0)
    pub bass_pulse: f32,
    /// Overall audio RMS activity (0.0 ..= 1.0)
    pub rms_energy: f32,
    /// Continuously advancing wave phase for silk ribbons & edge glow
    pub phase_rad: f32,
    /// Rising fizz/bubble particles ("汽水" soda bubbles)
    pub bubbles: [BubbleParticle; MAX_BUBBLES],
    pub has_signal: bool,
}

impl Default for AudioVisSnapshot {
    fn default() -> Self {
        let mut bubbles = [BubbleParticle::default(); MAX_BUBBLES];
        for (i, b) in bubbles.iter_mut().enumerate() {
            let seed = (i as f32 * 0.618_034) % 1.0;
            b.x_norm = (0.04 + seed * 0.92).clamp(0.03, 0.97);
            b.y_norm = ((i as f32 * 0.37) % 1.0).clamp(0.0, 1.0);
            b.radius = 1.2 + (i % 4) as f32 * 0.55;
            b.speed = 0.24 + (i % 5) as f32 * 0.09;
            b.phase = i as f32 * 1.13;
            b.alpha = 0.0;
        }
        Self {
            bars: [0.0; NUM_BARS],
            peaks: [0.0; NUM_BARS],
            waveform: [0.0; WAVE_POINTS],
            bass_pulse: 0.0,
            rms_energy: 0.0,
            phase_rad: 0.0,
            bubbles,
            has_signal: false,
        }
    }
}

pub struct AudioVisualizerEngine {
    shared: Arc<Mutex<AudioVisSnapshot>>,
    active: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
}

impl AudioVisualizerEngine {
    pub fn spawn(initially_active: bool) -> Self {
        let shared = Arc::new(Mutex::new(AudioVisSnapshot::default()));
        let active = Arc::new(AtomicBool::new(initially_active));
        let shutdown = Arc::new(AtomicBool::new(false));

        let shared_c = Arc::clone(&shared);
        let active_c = Arc::clone(&active);
        let shutdown_c = Arc::clone(&shutdown);

        thread::spawn(move || {
            loopback_worker(shared_c, active_c, shutdown_c);
        });

        Self {
            shared,
            active,
            shutdown,
        }
    }

    /// Enable or pause capture cleanly (0.00% CPU when visualizer & bass effects are off or music paused)
    pub fn set_active(&self, enable: bool) {
        self.active.store(enable, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> AudioVisSnapshot {
        self.shared
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

struct LoopbackSession {
    device_id: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    sample_rate: u32,
    is_float: bool,
    bits_per_sample: u16,
}

impl Drop for LoopbackSession {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn query_default_render_device_id() -> Option<String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let id_pwstr = device.GetId().ok()?;
        let id_str = id_pwstr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id_pwstr.0 as *const _));
        if id_str.is_empty() {
            None
        } else {
            Some(id_str)
        }
    }
}

fn open_default_loopback() -> Option<LoopbackSession> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let device_id = device
            .GetId()
            .ok()
            .map(|pw| {
                let s = pw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pw.0 as *const _));
                s
            })
            .unwrap_or_default();
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;

        let mix_ptr = client.GetMixFormat().ok()?;
        if mix_ptr.is_null() {
            return None;
        }

        let wf: WAVEFORMATEX = *mix_ptr;
        let channels = (wf.nChannels as usize).max(1);
        let sample_rate = wf.nSamplesPerSec.max(8000);
        let bits = wf.wBitsPerSample;

        let is_float = if wf.wFormatTag == TAG_IEEE_FLOAT {
            true
        } else if wf.wFormatTag == TAG_PCM {
            false
        } else if wf.wFormatTag == TAG_EXTENSIBLE
            && wf.cbSize >= (std::mem::size_of::<WAVEFORMATEXTENSIBLE>() - std::mem::size_of::<WAVEFORMATEX>()) as u16
        {
            let ext = *(mix_ptr as *const WAVEFORMATEXTENSIBLE);
            // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT has Data1 == 0x00000003
            let sub_data1 = { ext.SubFormat.data1 };
            sub_data1 == 3
        } else {
            bits == 32
        };

        // 50 ms shared loopback buffer (100-ns units = 500_000)
        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            500_000,
            0,
            mix_ptr,
            None,
        );
        CoTaskMemFree(Some(mix_ptr as *const _));
        init_res.ok()?;

        let capture: IAudioCaptureClient = client.GetService().ok()?;
        client.Start().ok()?;

        Some(LoopbackSession {
            device_id,
            client,
            capture,
            channels,
            sample_rate,
            is_float,
            bits_per_sample: bits,
        })
    }
}

fn loopback_worker(
    shared: Arc<Mutex<AudioVisSnapshot>>,
    active: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    // Precompute Hann window for 1024-point FFT
    let mut hann = [0.0f32; FFT_SIZE];
    for (i, w) in hann.iter_mut().enumerate() {
        *w = 0.5 * (1.0 - (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos());
    }

    let mut ring = vec![0.0f32; FFT_SIZE];
    let mut ring_pos: usize = 0;

    let mut fft_re = [0.0f32; FFT_SIZE];
    let mut fft_im = [0.0f32; FFT_SIZE];

    let mut state = AudioVisSnapshot::default();
    let mut peak_hold_timers = [0.0f32; NUM_BARS];

    let mut session_opt: Option<LoopbackSession> = None;
    let mut last_reopen = Instant::now() - Duration::from_secs(5);
    let mut last_endpoint_check = Instant::now();
    let mut last_tick = Instant::now();
    let mut silent_frames: u32 = 0;

    while !shutdown.load(Ordering::Relaxed) {
        if !active.load(Ordering::Relaxed) {
            // Drop active WASAPI session when visualizer is disabled or idle -> 0.00% CPU!
            if session_opt.is_some() {
                session_opt = None;
                state.bars = [0.0; NUM_BARS];
                state.peaks = [0.0; NUM_BARS];
                state.waveform = [0.0; WAVE_POINTS];
                state.bass_pulse = 0.0;
                state.rms_energy = 0.0;
                state.has_signal = false;
                if let Ok(mut g) = shared.lock() {
                    *g = state.clone();
                }
            }
            thread::sleep(Duration::from_millis(120));
            last_tick = Instant::now();
            continue;
        }

        // Hot-swap WASAPI loopback automatically if Windows switches default playback output (e.g. Bluetooth / USB Headset)
        if let Some(ref sess) = session_opt {
            if last_endpoint_check.elapsed() >= Duration::from_millis(2200) {
                last_endpoint_check = Instant::now();
                if let Some(cur_id) = query_default_render_device_id() {
                    if !sess.device_id.is_empty() && cur_id != sess.device_id {
                        session_opt = None;
                        last_reopen = Instant::now() - Duration::from_secs(5);
                    }
                }
            }
        }

        if session_opt.is_none() && last_reopen.elapsed() >= Duration::from_millis(1200) {
            last_reopen = Instant::now();
            last_endpoint_check = Instant::now();
            session_opt = open_default_loopback();
        }

        let now = Instant::now();
        let dt = now
            .duration_since(last_tick)
            .as_secs_f32()
            .clamp(0.005, 0.10);
        last_tick = now;

        let mut got_audio_samples = false;
        let mut sample_rate = 48_000u32;

        if let Some(ref sess) = session_opt {
            sample_rate = sess.sample_rate;
            match unsafe { drain_packets(sess, &mut ring, &mut ring_pos) } {
                Ok(had_samples) => {
                    got_audio_samples = had_samples;
                }
                Err(()) => {
                    // Default audio endpoint changed (e.g. Bluetooth headphones connected) -> reopen smoothly
                    session_opt = None;
                }
            }
        }

        // Unroll latest 1024 mono samples from ring buffer
        let mut rms_acc = 0.0f32;
        if got_audio_samples {
            silent_frames = 0;
        } else {
            silent_frames = silent_frames.saturating_add(1);
            // Decay ring buffer smoothly when WASAPI stops sending packets on pause
            if silent_frames > 2 {
                for s in &mut ring {
                    *s *= 0.65;
                }
            }
        }

        for i in 0..FFT_SIZE {
            let s = ring[(ring_pos + i) % FFT_SIZE];
            rms_acc += s * s;
            fft_re[i] = s * hann[i];
            fft_im[i] = 0.0;
        }
        let rms = (rms_acc / FFT_SIZE as f32).sqrt();

        if rms > 0.0006 {
            fft_in_place(&mut fft_re, &mut fft_im);

            // Map FFT bins logarithmically from ~42 Hz to ~13,500 Hz across NUM_BARS
            let nyquist = (sample_rate as f32 * 0.5).max(8000.0);
            let f_min = 42.0f32;
            let f_max = 13500.0f32.min(nyquist * 0.92);
            let ratio_log = (f_max / f_min).ln();

            let mut raw_bars = [0.0f32; NUM_BARS];
            let mut bass_energy = 0.0f32;
            let mut bass_count = 0usize;

            for b in 0..NUM_BARS {
                let t0 = b as f32 / NUM_BARS as f32;
                let t1 = (b + 1) as f32 / NUM_BARS as f32;
                let freq0 = f_min * (ratio_log * t0).exp();
                let freq1 = f_min * (ratio_log * t1).exp();

                let bin0 = ((freq0 * FFT_SIZE as f32 / sample_rate as f32).floor() as usize)
                    .clamp(1, FFT_SIZE / 2 - 2);
                let bin1 = ((freq1 * FFT_SIZE as f32 / sample_rate as f32).ceil() as usize)
                    .max(bin0 + 1)
                    .clamp(2, FFT_SIZE / 2 - 1);

                let mut peak_mag = 0.0f32;
                let mut sum_mag = 0.0f32;
                for k in bin0..=bin1 {
                    let mag = (fft_re[k] * fft_re[k] + fft_im[k] * fft_im[k]).sqrt()
                        / (FFT_SIZE as f32 * 0.25);
                    peak_mag = peak_mag.max(mag);
                    sum_mag += mag;
                }
                let avg_mag = sum_mag / ((bin1 - bin0 + 1) as f32);
                let combined = peak_mag * 0.65 + avg_mag * 0.35;

                // Frequency-tilt compensation (pink-noise perceptual balance so highs dance nicely alongside bass!)
                let tilt = 1.0 + (b as f32 / NUM_BARS as f32) * 2.35;
                // Soft logarithmic dB compression -> silky 0.0 .. 1.0 visual range
                let scaled = (combined * tilt * 14.0 + 1.0).ln() * 0.42;
                raw_bars[b] = scaled.clamp(0.0, 1.0);

                if freq1 <= 190.0 {
                    bass_energy += raw_bars[b];
                    bass_count += 1;
                }
            }

            // Spatial 3-tap neighbor smoothing so adjacent bars form an organic curve
            for b in 0..NUM_BARS {
                let prev = if b > 0 { raw_bars[b - 1] } else { raw_bars[b] };
                let next = if b + 1 < NUM_BARS {
                    raw_bars[b + 1]
                } else {
                    raw_bars[b]
                };
                let target = (prev * 0.18 + raw_bars[b] * 0.64 + next * 0.18).clamp(0.0, 1.0);

                // Fast spring attack, smooth gravity decay
                let cur = state.bars[b];
                state.bars[b] = if target > cur {
                    cur + (target - cur) * (22.0 * dt).min(0.88)
                } else {
                    (cur - cur * (6.8 * dt).min(0.45) - 0.18 * dt).max(target * 0.3)
                }
                .clamp(0.0, 1.0);

                // Peak-hold cap physics
                if state.bars[b] >= state.peaks[b] {
                    state.peaks[b] = state.bars[b];
                    peak_hold_timers[b] = 0.22; // Hold 220ms at top
                } else if peak_hold_timers[b] > 0.0 {
                    peak_hold_timers[b] -= dt;
                } else {
                    state.peaks[b] = (state.peaks[b] - 0.72 * dt).max(state.bars[b]);
                }
            }

            // Bass pulse physics
            let raw_bass = if bass_count > 0 {
                (bass_energy / bass_count as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if raw_bass > state.bass_pulse {
                state.bass_pulse += (raw_bass - state.bass_pulse) * (24.0 * dt).min(0.9);
            } else {
                state.bass_pulse = (state.bass_pulse - 2.6 * dt).max(0.0);
            }

            // Time-domain waveform (latest 512 samples downsampled & raised-cosine tapered)
            let span = 512usize;
            let start = FFT_SIZE - span;
            for i in 0..WAVE_POINTS {
                let u = i as f32 / (WAVE_POINTS - 1) as f32;
                let envelope = (PI * u).sin().powf(0.75); // Pins both ends smoothly to 0
                let idx = start + ((u * (span - 1) as f32) as usize);
                let s = ring[(ring_pos + idx) % FFT_SIZE];
                // Auto-gain normalize lightly so quiet & loud songs both show graceful curves
                let gain = (1.6 / (rms * 4.5 + 0.18)).clamp(1.2, 5.5);
                let target_w = (s * gain * envelope).clamp(-1.0, 1.0);
                state.waveform[i] = state.waveform[i] * 0.35 + target_w * 0.65;
            }

            state.rms_energy = (rms * 3.8).clamp(0.0, 1.0);
            state.has_signal = true;
        } else {
            // Smooth decay to rest when silent
            let mut any_alive = false;
            for b in 0..NUM_BARS {
                state.bars[b] = (state.bars[b] - 2.4 * dt).max(0.0);
                state.peaks[b] = (state.peaks[b] - 1.5 * dt).max(0.0);
                if state.bars[b] > 0.005 || state.peaks[b] > 0.005 {
                    any_alive = true;
                }
            }
            for w in &mut state.waveform {
                *w *= (1.0 - 9.0 * dt).max(0.0);
            }
            state.bass_pulse = (state.bass_pulse - 3.0 * dt).max(0.0);
            state.rms_energy = (state.rms_energy - 2.5 * dt).max(0.0);
            state.has_signal = any_alive;
        }

        // Advance fluid phase & fizzy soda bubble particles ("汽水" bubbles!)
        let speed_mult = 1.0 + state.bass_pulse * 2.1 + state.rms_energy * 0.8;
        state.phase_rad = (state.phase_rad + dt * 2.4 * speed_mult) % (2.0 * PI * 100.0);

        let target_bubble_alpha = if state.has_signal {
            (0.28 + state.bass_pulse * 0.62).clamp(0.0, 0.92)
        } else {
            0.0
        };

        for (i, b) in state.bubbles.iter_mut().enumerate() {
            b.y_norm += b.speed * speed_mult * dt;
            b.phase += dt * (1.8 + (i % 3) as f32 * 0.5);
            if b.y_norm > 1.08 {
                b.y_norm = -0.06;
                let next_x = ((b.x_norm + 0.381_966 + i as f32 * 0.07) % 0.92) + 0.04;
                b.x_norm = next_x.clamp(0.04, 0.96);
            }
            b.alpha += (target_bubble_alpha - b.alpha) * (5.0 * dt).min(1.0);
        }

        if let Ok(mut g) = shared.lock() {
            *g = state.clone();
        }

        thread::sleep(Duration::from_millis(22));
    }

    drop(session_opt);
    unsafe {
        CoUninitialize();
    }
}

unsafe fn drain_packets(
    sess: &LoopbackSession,
    ring: &mut [f32],
    ring_pos: &mut usize,
) -> Result<bool, ()> {
    let mut got_any = false;
    let mut guard = 0;

    while guard < 32 {
        guard += 1;
        let packet_frames = sess.capture.GetNextPacketSize().map_err(|_| ())?;
        if packet_frames == 0 {
            break;
        }

        let mut data_ptr: *mut u8 = std::ptr::null_mut();
        let mut num_frames: u32 = 0;
        let mut flags: u32 = 0;

        sess.capture
            .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
            .map_err(|_| ())?;

        let silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null();
        let frames = num_frames as usize;
        let ch = sess.channels;

        if silent {
            for _ in 0..frames {
                ring[*ring_pos] = 0.0;
                *ring_pos = (*ring_pos + 1) % FFT_SIZE;
            }
        } else if sess.is_float && sess.bits_per_sample == 32 {
            let slice = std::slice::from_raw_parts(data_ptr as *const f32, frames * ch);
            for f in 0..frames {
                let mut mono = 0.0f32;
                let base = f * ch;
                let take_ch = ch.min(2);
                for c in 0..take_ch {
                    mono += slice[base + c];
                }
                mono /= take_ch as f32;
                ring[*ring_pos] = mono.clamp(-1.5, 1.5);
                *ring_pos = (*ring_pos + 1) % FFT_SIZE;
            }
            got_any = true;
        } else if sess.bits_per_sample == 16 {
            let slice = std::slice::from_raw_parts(data_ptr as *const i16, frames * ch);
            for f in 0..frames {
                let mut mono = 0.0f32;
                let base = f * ch;
                let take_ch = ch.min(2);
                for c in 0..take_ch {
                    mono += slice[base + c] as f32 / 32768.0;
                }
                mono /= take_ch as f32;
                ring[*ring_pos] = mono;
                *ring_pos = (*ring_pos + 1) % FFT_SIZE;
            }
            got_any = true;
        }

        let _ = sess.capture.ReleaseBuffer(num_frames);
    }

    Ok(got_any)
}

/// In-place Radix-2 Cooley-Tukey FFT (N = 1024)
fn fft_in_place(re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..FFT_SIZE {
        let mut bit = FFT_SIZE >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Butterfly stages
    let mut len = 2usize;
    while len <= FFT_SIZE {
        let half = len >> 1;
        let ang = -2.0 * PI / (len as f32);
        let wlen_re = ang.cos();
        let wlen_im = ang.sin();

        let mut i = 0usize;
        while i < FFT_SIZE {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
                let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;

                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;

                let next_w_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_w_re;
            }
            i += len;
        }
        len <<= 1;
    }
}
