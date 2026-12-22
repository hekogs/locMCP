use super::*;
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::{
            Endpoints::{IAudioEndpointVolume, IAudioMeterInformation},
            *,
        },
        System::Com::{
            StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
            *,
        },
    },
    core::{Interface, PWSTR},
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
type Win<T> = windows::core::Result<T>;

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Allocation(*mut std::ffi::c_void);
impl Drop for Allocation {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0)) }
    }
}
fn take_string(p: PWSTR) -> String {
    let _memory = Allocation(p.0.cast());
    unsafe { p.to_string().unwrap_or_default() }
}
fn friendly(d: &IMMDevice) -> Win<String> {
    unsafe {
        let store = d.OpenPropertyStore(STGM_READ)?;
        let mut value = store.GetValue(&PKEY_Device_FriendlyName)?;
        let name = PropVariantToStringAlloc(&value).map(take_string);
        PropVariantClear(&mut value)?;
        name
    }
}
fn session_rows(d: &IMMDevice, key: &str, changes: Option<&Value>) -> Win<Vec<Value>> {
    let mut rows = Vec::new();
    unsafe {
        let manager: IAudioSessionManager2 = d.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for i in 0..sessions.GetCount()?.min(256) {
            let Ok(item) = sessions.GetSession(i) else {
                continue;
            };
            let Ok(info) = item.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(volume) = item.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            let Ok(instance) = info.GetSessionInstanceIdentifier() else {
                continue;
            };
            let id = hash(take_string(instance).as_bytes());
            if let Some(a) = changes {
                if a["session_key"] != id {
                    continue;
                }
                if let Some(v) = a["volume"].as_u64() {
                    volume.SetMasterVolume(v as f32 / 100., std::ptr::null())?;
                }
                if let Some(v) = a["mute"].as_bool() {
                    volume.SetMute(v, std::ptr::null())?;
                }
            }
            rows.push(json!({"endpoint_id":key,"session_key":id,"pid":info.GetProcessId().ok(),"name":info.GetDisplayName().map(take_string).unwrap_or_default(),"volume":volume.GetMasterVolume().ok().map(|v|(v*100.).round()),"mute":volume.GetMute().ok().map(|v|v.as_bool())}));
        }
    }
    Ok(rows)
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
struct Notice(windows_sys::Win32::Foundation::HWND);
impl Drop for Notice {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
impl Notice {
    fn confirm(question: &str, label: &str) -> R<Self> {
        unsafe {
            if MessageBoxW(
                std::ptr::null_mut(),
                wide(question).as_ptr(),
                wide("locMCP").as_ptr(),
                MB_YESNO | MB_DEFBUTTON2 | MB_TOPMOST | MB_ICONWARNING,
            ) != IDYES
            {
                return Err("Local consent declined".into());
            }
            let h = CreateWindowExW(
                WS_EX_TOPMOST,
                wide("STATIC").as_ptr(),
                wide(label).as_ptr(),
                WS_VISIBLE | WS_CAPTION | WS_SYSMENU | WS_POPUP,
                30,
                30,
                510,
                75,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if h.is_null() {
                return Err("Cannot show recording indicator".into());
            }
            let current = Self(h);
            current.pump()?;
            Ok(current)
        }
    }
    fn pump(&self) -> R<()> {
        unsafe {
            let mut msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, self.0, 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_CLOSE {
                    return Err("Canceled locally".into());
                }
                DispatchMessageW(&msg);
            }
            if IsWindowVisible(self.0) == 0 {
                return Err("Indicator closed".into());
            }
        }
        Ok(())
    }
}
fn wave(fmt: &[u8], samples: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len() + 80);
    bytes.extend(b"RIFF");
    bytes.extend(((20 + fmt.len() + samples.len()) as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend((fmt.len() as u32).to_le_bytes());
    bytes.extend(fmt);
    bytes.extend(b"data");
    bytes.extend((samples.len() as u32).to_le_bytes());
    bytes.extend(samples);
    bytes
}
fn err(e: windows::core::Error) -> String {
    format!("Windows audio: {}", e.code())
}
fn record(x: &Access, d: &IMMDevice, a: &Value) -> R<Value> {
    let seconds = num(a, "seconds", 3, 10)?.max(1);
    let path = string(a, "path")?;
    if !path.to_ascii_lowercase().ends_with(".wav") || path.chars().any(char::is_control) {
        return Err("New WAV path required".into());
    }
    let (w, p) = x.target(path)?;
    if w.info(&p).is_ok() {
        return Err("Destination already exists".into());
    }
    let notice = Notice::confirm(
        &format!(
            "Разрешить запись системного звука на {seconds} с? Файл будет доступен агенту.\nRecord system audio for {seconds}s? The agent can access the file.\n{path}"
        ),
        "locMCP  ●  Recording system audio / Запись звука — × Stop",
    )?;
    x.check()?;
    unsafe {
        let audio: IAudioClient = d.Activate(CLSCTX_ALL, None).map_err(err)?;
        let fmt = audio.GetMixFormat().map_err(err)?;
        let _mem = Allocation(fmt.cast());
        if fmt.is_null() {
            return Err("Missing format".into());
        }
        let align = (*fmt).nBlockAlign as usize;
        let size = 18 + (*fmt).cbSize as usize;
        let rate = (*fmt).nSamplesPerSec as usize;
        if size > 256
            || align == 0
            || align > 256
            || rate > 384000
            || rate == 0
            || rate * align * seconds as usize > 32 << 20
        {
            return Err("Unsupported audio format".into());
        }
        let format = std::slice::from_raw_parts(fmt.cast::<u8>(), size);
        audio
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                2_000_000,
                0,
                fmt,
                None,
            )
            .map_err(err)?;
        let source: IAudioCaptureClient = audio.GetService().map_err(err)?;
        let capacity = rate * align * seconds as usize;
        let mut bytes = vec![0; capacity];
        audio.Start().map_err(err)?;
        let start = Instant::now();
        let mut offset = 0;
        let mut packets = 0;
        while start.elapsed() < Duration::from_secs(seconds) && offset < capacity {
            x.check()?;
            notice.pump()?;
            if source.GetNextPacketSize().map_err(err)? == 0 {
                std::thread::sleep(Duration::from_millis(8));
                continue;
            }
            let (mut ptr, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            source
                .GetBuffer(&mut ptr, &mut frames, &mut flags, None, None)
                .map_err(err)?;
            let len = frames as usize * align;
            let now = (start.elapsed().as_secs_f64() * rate as f64) as usize;
            if now * align > offset + len + rate / 20 * align {
                offset = (now * align).saturating_sub(len).min(capacity)
            }
            let count = len.min(capacity - offset);
            if !ptr.is_null() && flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                bytes[offset..offset + count]
                    .copy_from_slice(std::slice::from_raw_parts(ptr, count));
            }
            source.ReleaseBuffer(frames).map_err(err)?;
            offset += count;
            packets += 1;
        }
        audio.Stop().map_err(err)?;
        drop(notice);
        let mut result = x.write(path, &wave(format, &bytes))?;
        result["packets"] = json!(packets);
        Ok(result)
    }
}
pub(super) fn run(x: &Access, n: &str, a: &Value) -> R<Value> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(err)?;
        let _com = Apartment;
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(err)?;
        let default = devices
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .and_then(|d| d.GetId())
            .map(take_string)
            .ok();
        let target = if let Some(v) = a.get("endpoint_id") {
            Some(v.as_str().ok_or("Invalid endpoint_id")?)
        } else {
            default.as_deref()
        };
        let all = devices
            .EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)
            .map_err(err)?;
        let mut rows = Vec::new();
        for i in 0..all.GetCount().map_err(err)?.min(128) {
            let d = all.Item(i).map_err(err)?;
            let id = take_string(d.GetId().map_err(err)?);
            let input = d
                .cast::<IMMEndpoint>()
                .map_err(err)?
                .GetDataFlow()
                .map_err(err)?
                == eCapture;
            if n == "audio_devices" {
                rows.push(json!({"endpoint_id":id,"name":friendly(&d).unwrap_or_default(),"direction":if input{"input"}else{"output"},"default_playback":default.as_ref()==Some(&id)}));
                continue;
            }
            if matches!(n, "audio_sessions" | "audio_route") {
                if !input {
                    rows.extend(session_rows(&d, &id, None).map_err(err)?)
                }
                continue;
            }
            if target != Some(&id) {
                continue;
            }
            x.check()?;
            if input && x.mode != Mode::Unlock {
                return Err("Unlock required for input endpoints".into());
            }
            match n {
                "audio_volume" => {
                    if a.get("volume").is_some() || a.get("mute").is_some() {
                        if x.mode != Mode::Unlock {
                            return Err("Unlock required for volume changes".into());
                        }
                        num(a, "volume", 0, 100)?;
                        if a.get("mute").is_some_and(|v| !v.is_boolean()) {
                            return Err("Expected a boolean".into());
                        }
                    }
                    if a.get("session_key").is_some() {
                        return session_rows(&d, &id, Some(a))
                            .map_err(err)?
                            .pop()
                            .ok_or("Session not found on this endpoint".into());
                    }
                    let volume: IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None).map_err(err)?;
                    if let Some(v) = a["volume"].as_u64() {
                        volume
                            .SetMasterVolumeLevelScalar(v as f32 / 100., std::ptr::null())
                            .map_err(err)?;
                    }
                    if let Some(v) = a["mute"].as_bool() {
                        volume.SetMute(v, std::ptr::null()).map_err(err)?;
                    }
                    return Ok(
                        json!({"endpoint_id":id,"mute":volume.GetMute().map_err(err)?.as_bool(),"volume":(volume.GetMasterVolumeLevelScalar().map_err(err)?*100.).round()}),
                    );
                }
                "audio_monitor" => {
                    let duration =
                        Duration::from_millis(num(a, "duration_ms", 1000, 5000)?.max(100));
                    let notice = if input {
                        Some(Notice::confirm(
                            "Измерить уровень микрофона без записи? / Measure microphone level without recording?",
                            "locMCP — Microphone level / Уровень микрофона",
                        )?)
                    } else {
                        None
                    };
                    let meter: IAudioMeterInformation =
                        d.Activate(CLSCTX_ALL, None).map_err(err)?;
                    let start = Instant::now();
                    let mut peak = 0.0f32;
                    while start.elapsed() < duration {
                        x.check()?;
                        if let Some(ui) = &notice {
                            ui.pump()?
                        }
                        peak = peak.max(meter.GetPeakValue().map_err(err)?);
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    return Ok(json!({"peak":peak,"near_clipping":peak>=0.99,"endpoint_id":id}));
                }
                "audio_capture" if !input => return record(x, &d, a),
                _ => return Err("Playback device required".into()),
            }
        }
        if n == "audio_route" {
            return route(x, a, rows);
        }
        if matches!(n, "audio_sessions" | "audio_devices") {
            Ok(json!({"items":rows}))
        } else {
            Err("No matching active endpoint".into())
        }
    }
}
#[test]
fn wav_header() {
    let b = wave(&[0; 18], &[0; 20]);
    assert_eq!(&b[..4], b"RIFF");
    assert_eq!(
        u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize,
        b.len() - 8
    );
}
fn route(x: &Access, a: &Value, mut rows: Vec<Value>) -> R<Value> {
    x.server.extensions.guard.check()?;
    let pid = num(a, "pid", 0, u32::MAX as u64)?;
    if pid == 0 {
        return Err("PID required".into());
    }
    rows.retain(|v| v["pid"] == pid);
    if rows.is_empty() {
        return Err("Start playback in the target app first".into());
    }
    if a.get("endpoint_id").is_some() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let id = string(a, "endpoint_id")?;
        let devices = run(x, "audio_devices", &json!({}))?;
        let outputs = devices["items"].as_array().ok_or("No endpoints")?;
        let name = outputs
            .iter()
            .find(|d| d["endpoint_id"] == id && d["direction"] == "output")
            .and_then(|d| d["name"].as_str())
            .filter(|n| !n.is_empty())
            .ok_or("Active playback device required")?;
        if outputs
            .iter()
            .filter(|d| d["direction"] == "output" && d["name"] == name)
            .count()
            != 1
        {
            return Err("Ambiguous playback device".into());
        }
        x.check()?;
        let script = include_str!("route.ps1")
            .replace("PID_VALUE", &pid.to_string())
            .replace("ENDPOINT_BASE64", &STANDARD.encode(name));
        return desktop::ps(&script).map_err(|_|"Cannot verify the app or output in the mixer. Check Windows Settings before retrying.".into());
    }
    desktop::ps("Start-Process 'ms-settings:apps-volume'; 'true'")?;
    Ok(
        json!({"pid":pid,"current_sessions":rows,"mixer_open":true,"next":"Select the app output in the Windows mixer."}),
    )
}
