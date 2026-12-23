use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::{factory, Interface, IInspectable};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_SHADER_RESOURCE_VIEW_DESC,
    D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_SRV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindow};

use crate::display::{monitor_from_window, query_monitor, DisplayInfo};
use crate::gfx::{Gpu, Presenter};
use hdrcord::tonemap::{ToneMapMode, ToneMapParams};

#[derive(Clone, Copy, Debug)]
pub enum CaptureTarget {
    Monitor(isize),
    Window(isize),
}

#[derive(Clone, Debug)]
pub struct CaptureConfig {
    pub target: CaptureTarget,
    pub fps: u32,
    pub cursor: bool,
    pub mode: ToneMapMode,
    pub exposure: f32,
    pub saturation: f32,
}

pub struct LiveParams {
    pub mode: AtomicI32,
    pub exposure_milli: AtomicU32,
    pub saturation_milli: AtomicU32,
    pub fps: AtomicU32,
    pub cursor: AtomicBool,
}

impl LiveParams {
    pub fn from_config(cfg: &CaptureConfig) -> Self {
        Self {
            mode: AtomicI32::new(cfg.mode as i32),
            exposure_milli: AtomicU32::new((cfg.exposure * 1000.0) as u32),
            saturation_milli: AtomicU32::new((cfg.saturation * 1000.0) as u32),
            fps: AtomicU32::new(cfg.fps.max(1)),
            cursor: AtomicBool::new(cfg.cursor),
        }
    }

    pub fn snapshot(&self, display: &DisplayInfo) -> ToneMapParams {
        ToneMapParams {
            mode: ToneMapMode::from_index(self.mode.load(Ordering::Relaxed)),
            sdr_white_nits: display.sdr_white_nits,
            source_peak_nits: display.max_luminance,
            exposure: self.exposure_milli.load(Ordering::Relaxed) as f32 / 1000.0,
            saturation: self.saturation_milli.load(Ordering::Relaxed) as f32 / 1000.0,
            hdr: display.hdr,
        }
    }
}

pub struct CaptureHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    pub live: Arc<LiveParams>,
    pub error: Arc<Mutex<Option<String>>>,
}

impl CaptureHandle {
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_capture(
    stream_hwnd: isize,
    config: CaptureConfig,
    display: DisplayInfo,
) -> CaptureHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let live = Arc::new(LiveParams::from_config(&config));
    let error = Arc::new(Mutex::new(None));
    let stop_t = stop.clone();
    let live_t = live.clone();
    let error_t = error.clone();

    let join = thread::Builder::new()
        .name("hdrcord-capture".into())
        .spawn(move || {
            if let Err(err) = capture_thread(stream_hwnd, config, display, stop_t, live_t) {
                if let Ok(mut slot) = error_t.lock() {
                    *slot = Some(err);
                }
            }
        })
        .ok();

    CaptureHandle {
        stop,
        join,
        live,
        error,
    }
}

fn capture_thread(
    stream_hwnd: isize,
    config: CaptureConfig,
    mut display: DisplayInfo,
    stop: Arc<AtomicBool>,
    live: Arc<LiveParams>,
) -> Result<(), String> {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    let hwnd = HWND(stream_hwnd as *mut _);
    let gpu = Gpu::new().map_err(|e| format!("Direct3D 11 device failed: {e}"))?;
    let mut presenter =
        Presenter::new(&gpu, hwnd).map_err(|e| format!("Stream swap chain failed: {e}"))?;

    let item = create_item(config.target).map_err(|e| format!("Capture target failed: {e}"))?;
    let winrt_device = wrap_device(&gpu).map_err(|e| format!("WinRT device failed: {e}"))?;

    let mut size = item.Size().map_err(|e| e.to_string())?;
    let hdr = display.hdr;
    let format = if hdr {
        DirectXPixelFormat::R16G16B16A16Float
    } else {
        DirectXPixelFormat::B8G8R8A8UIntNormalized
    };
    let dxgi_format = if hdr {
        DXGI_FORMAT_R16G16B16A16_FLOAT
    } else {
        DXGI_FORMAT_B8G8R8A8_UNORM
    };

    let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        format,
        2,
        size,
    )
    .map_err(|e| format!("Frame pool failed: {e}"))?;

    let arrived = Arc::new(AtomicBool::new(false));
    let arrived_cb = arrived.clone();
    frame_pool
        .FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
            move |_, _| {
                arrived_cb.store(true, Ordering::SeqCst);
                Ok(())
            },
        ))
        .map_err(|e| e.to_string())?;

    let session = frame_pool
        .CreateCaptureSession(&item)
        .map_err(|e| format!("Capture session failed: {e}"))?;
    let _ = session.SetIsCursorCaptureEnabled(config.cursor);
    disable_border(&session);
    session
        .StartCapture()
        .map_err(|e| format!("StartCapture failed: {e}"))?;

    let mut last_present = Instant::now() - Duration::from_secs(1);
    let mut last_display_poll = Instant::now();
    let mut copy_tex: Option<ID3D11Texture2D> = None;
    let mut copy_srv: Option<ID3D11ShaderResourceView> = None;
    let mut copy_size = (0u32, 0u32);
    let mut cursor_enabled = config.cursor;

    while !stop.load(Ordering::SeqCst) {
        if !unsafe { IsWindow(hwnd).as_bool() } {
            break;
        }

        let want_cursor = live.cursor.load(Ordering::Relaxed);
        if want_cursor != cursor_enabled {
            let _ = session.SetIsCursorCaptureEnabled(want_cursor);
            cursor_enabled = want_cursor;
        }

        if last_display_poll.elapsed() > Duration::from_millis(750) {
            display = refresh_display(config.target, display);
            last_display_poll = Instant::now();
        }

        unsafe {
            let mut rect = windows::Win32::Foundation::RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            let w = (rect.right - rect.left).max(2) as u32;
            let h = (rect.bottom - rect.top).max(2) as u32;
            let _ = presenter.resize(&gpu, w, h);
        }

        if !arrived.swap(false, Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
            continue;
        }

        let fps = live.fps.load(Ordering::Relaxed).max(1);
        let min_delta = Duration::from_secs_f64(1.0 / fps as f64);
        if last_present.elapsed() < min_delta {
            // Drain extra frames so the pool does not stall.
            while let Ok(frame) = frame_pool.TryGetNextFrame() {
                let _ = frame.Close();
            }
            continue;
        }

        let frame = match frame_pool.TryGetNextFrame() {
            Ok(f) => f,
            Err(_) => continue,
        };

        if let Ok(content) = frame.ContentSize() {
            if content.Width != size.Width || content.Height != size.Height {
                size = content;
                let _ = frame_pool.Recreate(&winrt_device, format, 2, size);
            }
        }

        let result = (|| -> windows::core::Result<()> {
            let texture = texture_from_frame(&frame)?;
            let desc = texture_desc(&texture);
            if copy_tex.is_none() || copy_size != (desc.Width, desc.Height) {
                let (tex, srv) = create_copy_target(&gpu, desc.Width, desc.Height, dxgi_format)?;
                copy_tex = Some(tex);
                copy_srv = Some(srv);
                copy_size = (desc.Width, desc.Height);
            }
            unsafe {
                gpu.context
                    .CopyResource(copy_tex.as_ref().unwrap(), &texture);
            }
            let params = live.snapshot(&display);
            presenter.draw(&gpu, copy_srv.as_ref().unwrap(), &params)?;
            Ok(())
        })();

        let _ = frame.Close();
        if result.is_ok() {
            last_present = Instant::now();
        }
    }

    let _ = session.Close();
    let _ = frame_pool.Close();
    Ok(())
}

fn refresh_display(target: CaptureTarget, fallback: DisplayInfo) -> DisplayInfo {
    match target {
        CaptureTarget::Monitor(h) => query_monitor(HMONITOR(h as *mut _)),
        CaptureTarget::Window(h) => {
            let hwnd = HWND(h as *mut _);
            if unsafe { IsWindow(hwnd).as_bool() } {
                query_monitor(monitor_from_window(hwnd))
            } else {
                fallback
            }
        }
    }
}

fn create_item(target: CaptureTarget) -> windows::core::Result<GraphicsCaptureItem> {
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    unsafe {
        match target {
            CaptureTarget::Monitor(h) => interop.CreateForMonitor(HMONITOR(h as *mut _)),
            CaptureTarget::Window(h) => interop.CreateForWindow(HWND(h as *mut _)),
        }
    }
}

fn wrap_device(gpu: &Gpu) -> windows::core::Result<IDirect3DDevice> {
    unsafe {
        let dxgi: IDXGIDevice = gpu.device.cast()?;
        let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?;
        inspectable.cast()
    }
}

fn disable_border(session: &GraphicsCaptureSession) {
    let _ = session.SetIsBorderRequired(false);
}

fn texture_from_frame(
    frame: &windows::Graphics::Capture::Direct3D11CaptureFrame,
) -> windows::core::Result<ID3D11Texture2D> {
    let surface = frame.Surface()?;
    let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
    unsafe { access.GetInterface() }
}

fn texture_desc(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        desc
    }
}

fn create_copy_target(
    gpu: &Gpu,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> windows::core::Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width.max(1),
            Height: height.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        let tex = tex.unwrap();
        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                },
            },
        };
        let mut srv = None;
        gpu.device
            .CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut srv))?;
        Ok((tex, srv.unwrap()))
    }
}

#[allow(dead_code)]
fn _size_keep(s: SizeInt32) -> SizeInt32 {
    s
}
