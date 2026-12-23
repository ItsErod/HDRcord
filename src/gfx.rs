use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader,
    ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D,
    ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER, D3D11_BUFFER_DESC, D3D11_COMPARISON_NEVER,
    D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_DESC, DXGI_MODE_SCALING_UNSPECIFIED,
    DXGI_MODE_SCANLINE_ORDER_UNSPECIFIED, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use hdrcord::tonemap::{shader_source, ToneMapParams};

#[repr(C)]
#[derive(Clone, Copy)]
struct ShaderConstants {
    sdr_white_nits: f32,
    source_peak_nits: f32,
    exposure: f32,
    saturation: f32,
    mode: i32,
    hdr: i32,
    padding: [f32; 2],
}

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

impl Gpu {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            Ok(Self {
                device: device.unwrap(),
                context: context.unwrap(),
            })
        }
    }
}

pub struct Presenter {
    swapchain: IDXGISwapChain1,
    rtv: ID3D11RenderTargetView,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    constants: ID3D11Buffer,
    width: u32,
    height: u32,
}

impl Presenter {
    pub fn new(gpu: &Gpu, hwnd: HWND) -> windows::core::Result<Self> {
        unsafe {
            let dxgi_device: IDXGIDevice = gpu.device.cast()?;
            let adapter = dxgi_device.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;

            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            let width = (rect.right - rect.left).max(2) as u32;
            let height = (rect.bottom - rect.top).max(2) as u32;

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: windows::Win32::Graphics::Dxgi::Common::DXGI_ALPHA_MODE_IGNORE,
                Flags: 0,
            };

            let swapchain = factory.CreateSwapChainForHwnd(
                &gpu.device,
                hwnd,
                &desc,
                None,
                None,
            )?;
            let _ = factory.MakeWindowAssociation(
                hwnd,
                windows::Win32::Graphics::Dxgi::DXGI_MWA_NO_ALT_ENTER,
            );

            let rtv = create_rtv(gpu, &swapchain)?;
            let (vs, ps) = compile_shaders(gpu)?;
            let sampler = create_sampler(gpu)?;
            let constants = create_constant_buffer(gpu)?;

            Ok(Self {
                swapchain,
                rtv,
                vs,
                ps,
                sampler,
                constants,
                width,
                height,
            })
        }
    }

    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) -> windows::core::Result<()> {
        let width = width.max(2);
        let height = height.max(2);
        if width == self.width && height == self.height {
            return Ok(());
        }
        unsafe {
            gpu.context.OMSetRenderTargets(None, None);
            self.swapchain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
            self.rtv = create_rtv(gpu, &self.swapchain)?;
            self.width = width;
            self.height = height;
        }
        Ok(())
    }

    pub fn draw(
        &mut self,
        gpu: &Gpu,
        srv: &ID3D11ShaderResourceView,
        params: &ToneMapParams,
    ) -> windows::core::Result<()> {
        unsafe {
            let constants = ShaderConstants {
                sdr_white_nits: params.sdr_white_nits,
                source_peak_nits: params.source_peak_nits,
                exposure: params.exposure,
                saturation: params.saturation,
                mode: params.mode as i32,
                hdr: if params.hdr { 1 } else { 0 },
                padding: [0.0, 0.0],
            };
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(
                &self.constants,
                0,
                D3D11_MAP_WRITE_DISCARD,
                0,
                Some(&mut mapped),
            )?;
            std::ptr::copy_nonoverlapping(
                &constants as *const _ as *const u8,
                mapped.pData as *mut u8,
                std::mem::size_of::<ShaderConstants>(),
            );
            gpu.context.Unmap(&self.constants, 0);

            let viewport = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.width as f32,
                Height: self.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            gpu.context.RSSetViewports(Some(&[viewport]));
            gpu.context
                .OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            gpu.context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            gpu.context.IASetInputLayout(None);
            gpu.context.VSSetShader(&self.vs, None);
            gpu.context.PSSetShader(&self.ps, None);
            gpu.context
                .PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            gpu.context
                .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            gpu.context
                .PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            gpu.context.Draw(3, 0);
            gpu.context.PSSetShaderResources(0, Some(&[None]));
            self.swapchain.Present(1, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }
}

fn create_rtv(gpu: &Gpu, swapchain: &IDXGISwapChain1) -> windows::core::Result<ID3D11RenderTargetView> {
    unsafe {
        let backbuffer: ID3D11Texture2D = swapchain.GetBuffer(0)?;
        let mut rtv = None;
        gpu.device
            .CreateRenderTargetView(&backbuffer, None, Some(&mut rtv))?;
        Ok(rtv.unwrap())
    }
}

fn compile_shaders(gpu: &Gpu) -> windows::core::Result<(ID3D11VertexShader, ID3D11PixelShader)> {
    let source = shader_source();
    let vs_blob = compile(source, s!("vs_main"), s!("vs_5_0"))?;
    let ps_blob = compile(source, s!("ps_main"), s!("ps_5_0"))?;
    unsafe {
        let vs_bytes = blob_bytes(&vs_blob);
        let ps_bytes = blob_bytes(&ps_blob);
        let mut vs = None;
        let mut ps = None;
        gpu.device
            .CreateVertexShader(vs_bytes, None, Some(&mut vs))?;
        gpu.device
            .CreatePixelShader(ps_bytes, None, Some(&mut ps))?;
        Ok((vs.unwrap(), ps.unwrap()))
    }
}

fn compile(source: &str, entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    unsafe {
        let mut blob = None;
        let mut errors = None;
        let hr = D3DCompile(
            source.as_ptr() as *const _,
            source.len(),
            None,
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut blob,
            Some(&mut errors),
        );
        if hr.is_err() {
            if let Some(err) = errors {
                let msg = blob_bytes(&err);
                let text = String::from_utf8_lossy(msg);
                return Err(windows::core::Error::new(
                    hr.unwrap_err().code(),
                    format!("Shader compile failed: {text}"),
                ));
            }
            hr?;
        }
        Ok(blob.unwrap())
    }
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()) }
}

fn create_sampler(gpu: &Gpu) -> windows::core::Result<ID3D11SamplerState> {
    unsafe {
        let desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: f32::MAX,
        };
        let mut sampler = None;
        gpu.device.CreateSamplerState(&desc, Some(&mut sampler))?;
        Ok(sampler.unwrap())
    }
}

fn create_constant_buffer(gpu: &Gpu) -> windows::core::Result<ID3D11Buffer> {
    unsafe {
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<ShaderConstants>() as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut buffer = None;
        gpu.device.CreateBuffer(&desc, None, Some(&mut buffer))?;
        Ok(buffer.unwrap())
    }
}

#[allow(dead_code)]
fn _keep_mode_desc() {
    let _ = DXGI_MODE_DESC {
        Width: 0,
        Height: 0,
        RefreshRate: DXGI_RATIONAL {
            Numerator: 0,
            Denominator: 1,
        },
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        ScanlineOrdering: DXGI_MODE_SCANLINE_ORDER_UNSPECIFIED,
        Scaling: DXGI_MODE_SCALING_UNSPECIFIED,
    };
}
