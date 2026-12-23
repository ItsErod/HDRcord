use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::core::{implement, Interface, IUnknown, GUID, HRESULT, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, DEVICE_STATE_ACTIVE, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
    STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcessId, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const HUSH_VOLUME: f32 = 0.0001;
const VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK: PCWSTR =
    windows::core::w!("VAD\\Process_Loopback");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioMode {
    Off,
    TargetApp,
    SystemMinusDiscord,
}

pub struct AudioHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    pub error: Arc<Mutex<Option<String>>>,
}

impl AudioHandle {
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        restore_journal();
    }
}

impl Drop for AudioHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_audio(mode: AudioMode, target_pid: Option<u32>) -> Option<AudioHandle> {
    if mode == AudioMode::Off {
        return None;
    }
    restore_journal();
    let stop = Arc::new(AtomicBool::new(false));
    let error = Arc::new(Mutex::new(None));
    let stop_t = stop.clone();
    let error_t = error.clone();
    let join = thread::Builder::new()
        .name("hdrcord-audio".into())
        .spawn(move || {
            if let Err(err) = audio_thread(mode, target_pid, stop_t) {
                if let Ok(mut slot) = error_t.lock() {
                    *slot = Some(err);
                }
            }
            restore_journal();
        })
        .ok();
    Some(AudioHandle { stop, join, error })
}

pub fn restore_journal() {
    if let Some(path) = journal_path() {
        if let Ok(text) = fs::read_to_string(&path) {
            for line in text.lines() {
                let mut parts = line.split(',');
                let pid = parts.next().and_then(|s| s.parse::<u32>().ok());
                let volume = parts.next().and_then(|s| s.parse::<f32>().ok());
                let mute = parts.next().and_then(|s| s.parse::<i32>().ok());
                if let (Some(pid), Some(volume), Some(mute)) = (pid, volume, mute) {
                    let _ = set_session_volume(pid, volume, mute != 0);
                }
            }
        }
        let _ = fs::remove_file(path);
    }
}

fn audio_thread(mode: AudioMode, target_pid: Option<u32>, stop: Arc<AtomicBool>) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let self_pid = unsafe { GetCurrentProcessId() };
    let mut captures: Vec<LoopbackCapture> = Vec::new();
    let mut hushed: HashMap<u32, (f32, bool)> = HashMap::new();

    match mode {
        AudioMode::Off => return Ok(()),
        AudioMode::TargetApp => {
            let pid = target_pid.ok_or_else(|| {
                "Target App audio needs a window capture. Pick a window, or use System minus Discord."
                    .to_string()
            })?;
            let root = root_process(pid);
            captures.push(LoopbackCapture::open(root, true)?);
            hush_pid(root, &mut hushed);
        }
        AudioMode::SystemMinusDiscord => {
            let discord = discord_pids();
            for pid in session_pids() {
                if pid == 0 || pid == self_pid || discord.contains(&pid) {
                    continue;
                }
                if let Ok(cap) = LoopbackCapture::open(pid, true) {
                    captures.push(cap);
                    hush_pid(pid, &mut hushed);
                }
            }
            if captures.is_empty() {
                return Err("No system audio sessions were available to capture.".into());
            }
        }
    }

    write_journal(&hushed);
    let mut render = RenderClient::open()?;
    let mut last_session_scan = std::time::Instant::now();

    while !stop.load(Ordering::SeqCst) {
        if mode == AudioMode::SystemMinusDiscord && last_session_scan.elapsed() > Duration::from_secs(1)
        {
            let discord = discord_pids();
            let existing: HashSet<u32> = captures.iter().map(|c| c.pid).collect();
            for pid in session_pids() {
                if pid == 0 || pid == self_pid || discord.contains(&pid) || existing.contains(&pid) {
                    continue;
                }
                if let Ok(cap) = LoopbackCapture::open(pid, true) {
                    captures.push(cap);
                    hush_pid(pid, &mut hushed);
                }
            }
            write_journal(&hushed);
            last_session_scan = std::time::Instant::now();
        }

        let mut mixed = vec![0.0f32; 480 * CHANNELS as usize];
        let mut got_any = false;
        for cap in captures.iter_mut() {
            match cap.read() {
                Ok(samples) if !samples.is_empty() => {
                    let gain = session_gain(cap.pid);
                    let frames = (samples.len() / CHANNELS as usize).min(mixed.len() / CHANNELS as usize);
                    for i in 0..frames * CHANNELS as usize {
                        mixed[i] += samples[i] * gain;
                    }
                    got_any = true;
                }
                _ => {}
            }
        }

        if !got_any {
            thread::sleep(Duration::from_millis(5));
            continue;
        }

        for s in mixed.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
        if let Err(err) = render.write(&mixed) {
            return Err(format!("Audio render failed: {err}"));
        }
    }

    Ok(())
}

struct LoopbackCapture {
    pid: u32,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: HANDLE,
}

impl LoopbackCapture {
    fn open(pid: u32, include_tree: bool) -> Result<Self, String> {
        let client = activate_loopback(pid, include_tree)?;
        unsafe {
            let format = float_format();
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    0,
                    0,
                    &format.Format,
                    None,
                )
                .map_err(|e| format!("Loopback initialize failed: {e}"))?;
            let event = CreateEventW(None, false, false, None)
                .map_err(|e| format!("Audio event failed: {e}"))?;
            client
                .SetEventHandle(event)
                .map_err(|e| format!("SetEventHandle failed: {e}"))?;
            let capture: IAudioCaptureClient = client
                .GetService()
                .map_err(|e| format!("Capture client failed: {e}"))?;
            client
                .Start()
                .map_err(|e| format!("Loopback start failed: {e}"))?;
            Ok(Self {
                pid,
                client,
                capture,
                event,
            })
        }
    }

    fn read(&mut self) -> Result<Vec<f32>, String> {
        unsafe {
            let _ = WaitForSingleObject(self.event, 8);
            let mut out = Vec::new();
            loop {
                let packet = self
                    .capture
                    .GetNextPacketSize()
                    .map_err(|e| e.to_string())?;
                if packet == 0 {
                    break;
                }
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .map_err(|e| e.to_string())?;
                if frames > 0 {
                    let count = frames as usize * CHANNELS as usize;
                    if flags & 0x2 != 0 || data.is_null() {
                        out.extend(std::iter::repeat(0.0).take(count));
                    } else {
                        let slice = std::slice::from_raw_parts(data as *const f32, count);
                        out.extend_from_slice(slice);
                    }
                }
                self.capture
                    .ReleaseBuffer(frames)
                    .map_err(|e| e.to_string())?;
            }
            Ok(out)
        }
    }
}

impl Drop for LoopbackCapture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.event);
        }
    }
}

struct RenderClient {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    buffer_frames: u32,
}

impl RenderClient {
    fn open() -> Result<Self, String> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| format!("Audio enumerator failed: {e}"))?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|e| format!("Default playback device failed: {e}"))?;
            let client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| format!("Playback client failed: {e}"))?;
            let format = float_format();
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    0,
                    0,
                    &format.Format,
                    None,
                )
                .map_err(|e| format!("Playback initialize failed: {e}"))?;
            let event = CreateEventW(None, false, false, None).map_err(|e| e.to_string())?;
            client.SetEventHandle(event).map_err(|e| e.to_string())?;
            let buffer_frames = client.GetBufferSize().map_err(|e| e.to_string())?;
            let render: IAudioRenderClient = client.GetService().map_err(|e| e.to_string())?;
            client.Start().map_err(|e| e.to_string())?;
            Ok(Self {
                client,
                render,
                event,
                buffer_frames,
            })
        }
    }

    fn write(&mut self, samples: &[f32]) -> windows::core::Result<()> {
        unsafe {
            let frames = (samples.len() / CHANNELS as usize) as u32;
            let mut offset = 0u32;
            while offset < frames {
                let _ = WaitForSingleObject(self.event, 20);
                let padding = self.client.GetCurrentPadding()?;
                let available = self.buffer_frames.saturating_sub(padding);
                if available == 0 {
                    continue;
                }
                let chunk = available.min(frames - offset);
                let dest = self.render.GetBuffer(chunk)?;
                std::ptr::copy_nonoverlapping(
                    samples.as_ptr().add(offset as usize * CHANNELS as usize),
                    dest as *mut f32,
                    chunk as usize * CHANNELS as usize,
                );
                self.render.ReleaseBuffer(chunk, 0)?;
                offset += chunk;
            }
            Ok(())
        }
    }
}

impl Drop for RenderClient {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.event);
        }
    }
}

fn float_format() -> WAVEFORMATEXTENSIBLE {
    let block_align = CHANNELS * 4;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * block_align as u32,
            nBlockAlign: block_align,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: 0x3,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivateHandler {
    done: Arc<(Mutex<bool>, Condvar)>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivateHandler_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let (lock, cvar) = &*self.done;
        if let Ok(mut done) = lock.lock() {
            *done = true;
        }
        cvar.notify_all();
        Ok(())
    }
}

fn activate_loopback(pid: u32, include_tree: bool) -> Result<IAudioClient, String> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: if include_tree {
                    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                } else {
                    windows::Win32::Media::Audio::PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                },
            },
        },
    };

    #[repr(C)]
    struct BlobPropVariant {
        vt: u16,
        w_reserved1: u16,
        w_reserved2: u16,
        w_reserved3: u16,
        cb_size: u32,
        p_blob_data: *mut u8,
    }

    let raw = BlobPropVariant {
        vt: VT_BLOB.0,
        w_reserved1: 0,
        w_reserved2: 0,
        w_reserved3: 0,
        cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        p_blob_data: &mut params as *mut _ as *mut u8,
    };
    let variant = std::mem::ManuallyDrop::new(raw);

    let done = Arc::new((Mutex::new(false), Condvar::new()));
    let handler: IActivateAudioInterfaceCompletionHandler = ActivateHandler { done: done.clone() }.into();

    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant as *const _ as *const PROPVARIANT),
            &handler,
        )
        .map_err(|e| format!("Process loopback activation failed: {e}"))?;

        let (lock, cvar) = &*done;
        let mut ready = lock.lock().map_err(|e| e.to_string())?;
        let timeout = Duration::from_secs(5);
        let start = std::time::Instant::now();
        while !*ready {
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err("Process loopback activation timed out.".into());
            }
            let (next, wait) = cvar
                .wait_timeout(ready, remaining)
                .map_err(|e| e.to_string())?;
            ready = next;
            if wait.timed_out() && !*ready {
                return Err("Process loopback activation timed out.".into());
            }
        }
        drop(ready);

        let mut result = HRESULT(0);
        let mut unknown: Option<IUnknown> = None;
        operation
            .GetActivateResult(&mut result, &mut unknown)
            .map_err(|e| format!("Process loopback result failed: {e}"))?;
        result
            .ok()
            .map_err(|e| format!("Process loopback was rejected: {e}"))?;
        unknown
            .ok_or_else(|| "Process loopback returned no client.".to_string())?
            .cast()
            .map_err(|e| format!("Process loopback cast failed: {e}"))
    }
}

fn hush_pid(pid: u32, hushed: &mut HashMap<u32, (f32, bool)>) {
    if hushed.contains_key(&pid) {
        let _ = set_session_volume(pid, HUSH_VOLUME, false);
        return;
    }
    let original = get_session_volume(pid).unwrap_or((1.0, false));
    if set_session_volume(pid, HUSH_VOLUME, false).is_ok() {
        hushed.insert(pid, original);
    }
}

fn session_gain(pid: u32) -> f32 {
    match get_session_volume(pid) {
        Some((volume, _)) if volume > 1e-7 => (1.0 / volume).min(20_000.0),
        _ => 1.0 / HUSH_VOLUME,
    }
}

fn get_session_volume(pid: u32) -> Option<(f32, bool)> {
    with_session(pid, |session| unsafe {
        let volume: windows::Win32::Media::Audio::ISimpleAudioVolume = session.cast().ok()?;
        let level = volume.GetMasterVolume().ok()?;
        let mute = volume.GetMute().ok()?.as_bool();
        Some((level, mute))
    })
}

fn set_session_volume(pid: u32, level: f32, mute: bool) -> windows::core::Result<()> {
    let mut found = false;
    let _ = with_session(pid, |session| {
        unsafe {
            if let Ok(volume) = session.cast::<windows::Win32::Media::Audio::ISimpleAudioVolume>() {
                let _ = volume.SetMasterVolume(level, std::ptr::null());
                let _ = volume.SetMute(mute, std::ptr::null());
                found = true;
            }
        }
        Some(())
    });
    if found {
        Ok(())
    } else {
        Err(windows::core::Error::from_win32())
    }
}

fn with_session<T>(pid: u32, mut f: impl FnMut(windows::Win32::Media::Audio::IAudioSessionControl) -> Option<T>) -> Option<T> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let collection = enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .ok()?;
        let count = collection.GetCount().ok()?;
        for i in 0..count {
            let device = collection.Item(i).ok()?;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
            let sessions = manager.GetSessionEnumerator().ok()?;
            let session_count = sessions.GetCount().ok()?;
            for s in 0..session_count {
                let control = sessions.GetSession(s).ok()?;
                if let Ok(control2) = control.cast::<IAudioSessionControl2>() {
                    if control2.GetProcessId().ok() == Some(pid) {
                        if let Some(value) = f(control) {
                            return Some(value);
                        }
                    }
                }
            }
        }
        None
    }
}

fn session_pids() -> Vec<u32> {
    let mut pids = HashSet::new();
    unsafe {
        let enumerator: IMMDeviceEnumerator = match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        {
            Ok(e) => e,
            Err(_) => return Vec::new(),
        };
        let collection = match enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let count = collection.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(device) = collection.Item(i) else { continue };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
            let session_count = sessions.GetCount().unwrap_or(0);
            for s in 0..session_count {
                let Ok(control) = sessions.GetSession(s) else { continue };
                if let Ok(control2) = control.cast::<IAudioSessionControl2>() {
                    if let Ok(pid) = control2.GetProcessId() {
                        pids.insert(pid);
                    }
                }
            }
        }
    }
    pids.into_iter().collect()
}

fn discord_pids() -> HashSet<u32> {
    let mut pids = HashSet::new();
    for (pid, name) in process_list() {
        let lower = name.to_ascii_lowercase();
        if lower == "discord.exe"
            || lower == "discordptb.exe"
            || lower == "discordcanary.exe"
            || lower == "discorddevelopment.exe"
        {
            pids.insert(pid);
        }
    }
    pids
}

fn root_process(pid: u32) -> u32 {
    let list = process_list();
    let mut current = pid;
    let current_name = list
        .iter()
        .find(|(p, _)| *p == current)
        .map(|(_, n)| n.to_ascii_lowercase());
    loop {
        let parent = parent_pid(current);
        if parent == 0 || parent == current {
            break;
        }
        let parent_name = list
            .iter()
            .find(|(p, _)| *p == parent)
            .map(|(_, n)| n.to_ascii_lowercase());
        if parent_name != current_name {
            break;
        }
        current = parent;
    }
    current
}

fn process_list() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let snap = match CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            Ok(s) => s,
            Err(_) => return out,
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                out.push((entry.th32ProcessID, crate::util::from_wide(&entry.szExeFile)));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn parent_pid(pid: u32) -> u32 {
    unsafe {
        let snap = match CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            Ok(s) => s,
            Err(_) => return 0,
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut parent = 0;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID == pid {
                    parent = entry.th32ParentProcessID;
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        parent
    }
}

fn journal_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(base).join("HDRcord");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("session-volumes.txt"))
}

fn write_journal(sessions: &HashMap<u32, (f32, bool)>) {
    let Some(path) = journal_path() else { return };
    let mut text = String::new();
    for (pid, (volume, mute)) in sessions {
        text.push_str(&format!("{pid},{volume},{}\n", if *mute { 1 } else { 0 }));
    }
    let _ = fs::write(path, text);
}

#[allow(dead_code)]
fn _keep_imports() {
    let _ = CoTaskMemFree;
    let _ = STGM_READ;
    let _ = WAIT_OBJECT_0;
    let _ = GUID::zeroed();
}
