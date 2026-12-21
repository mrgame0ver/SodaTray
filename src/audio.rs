use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

fn with_endpoint_volume<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&IAudioEndpointVolume) -> windows::core::Result<R>,
{
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let endpoint_vol: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        f(&endpoint_vol).ok()
    }
}

#[allow(dead_code)]
pub fn get_master_volume() -> Option<(f32, bool)> {
    with_endpoint_volume(|ep| unsafe {
        let vol = ep.GetMasterVolumeLevelScalar()?;
        let muted = ep.GetMute()?.as_bool();
        Ok((vol.clamp(0.0, 1.0), muted))
    })
}

pub fn adjust_master_volume(delta: f32) -> Option<(f32, bool)> {
    with_endpoint_volume(|ep| unsafe {
        let cur = ep.GetMasterVolumeLevelScalar()?.clamp(0.0, 1.0);
        let mut muted = ep.GetMute()?.as_bool();
        let next = (cur + delta).clamp(0.0, 1.0);
        ep.SetMasterVolumeLevelScalar(next, std::ptr::null())?;
        if muted && delta > 0.0 && next > 0.005 {
            let _ = ep.SetMute(false, std::ptr::null());
            muted = false;
        }
        Ok((next, muted))
    })
}

pub fn toggle_master_mute() -> Option<(f32, bool)> {
    with_endpoint_volume(|ep| unsafe {
        let cur = ep.GetMasterVolumeLevelScalar()?.clamp(0.0, 1.0);
        let muted = ep.GetMute()?.as_bool();
        let next_mute = !muted;
        ep.SetMute(next_mute, std::ptr::null())?;
        Ok((cur, next_mute))
    })
}
