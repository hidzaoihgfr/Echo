//! Carte graphique : création, petits programmes de conversion des couleurs, et dessin d'une image plein cadre.
use anyhow::{anyhow, Context, Result};
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D11_SRV_DIMENSION_TEXTURE2D};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIAdapter1, IDXGIDevice};

pub struct Gpu {
    pub device: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub name: String,
    pub nvidia: bool,
}

impl Gpu {
    /// Sur une carte précise : celle qui porte l'écran à capturer.
    pub fn on(adapter: &IDXGIAdapter1) -> Result<Gpu> {
        Self::create(Some(&adapter.cast()?), D3D_DRIVER_TYPE_UNKNOWN, D3D11_CREATE_DEVICE_FLAG(0))
    }

    /// Carte par défaut, si possible capable de décompresser la vidéo. `true` : elle l'est.
    pub fn for_view() -> Result<(Gpu, bool)> {
        if let Ok(g) = Self::create(None, D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_VIDEO_SUPPORT) {
            return Ok((g, true));
        }
        Self::create(None, D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_FLAG(0)).or_else(|_| Self::create(None, D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_FLAG(0))).map(|g| (g, false))
    }

    fn create(adapter: Option<&IDXGIAdapter>, kind: windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE, more: D3D11_CREATE_DEVICE_FLAG) -> Result<Gpu> {
        let (mut device, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(adapter, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | more, Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx))
                .context("la carte graphique n'a pas pu être utilisée")?;
            let (device, ctx) = (device.ok_or_else(|| anyhow!("carte graphique absente"))?, ctx.ok_or_else(|| anyhow!("carte graphique absente"))?);
            // La compression et la décompression travaillent aussi depuis leurs propres tâches.
            if let Ok(m) = device.cast::<ID3D11Multithread>() {
                let _ = m.SetMultithreadProtected(true);
            }
            let desc = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?;
            Ok(Gpu { device, ctx, name: super::text(&desc.Description), nvidia: desc.VendorId == 0x10de })
        }
    }

    pub fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, usage: D3D11_USAGE, bind: u32, cpu: u32) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind,
            CPUAccessFlags: cpu,
            MiscFlags: 0,
        };
        let mut t = None;
        unsafe { self.device.CreateTexture2D(&d, None, Some(&mut t))? };
        t.ok_or_else(|| anyhow!("texture absente"))
    }

    /// Lecture d'une texture par un programme. `format` choisit le plan d'une image vidéo.
    pub fn read(&self, t: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11ShaderResourceView> {
        let d = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 } },
        };
        let mut v = None;
        unsafe { self.device.CreateShaderResourceView(t, Some(&d), Some(&mut v))? };
        v.ok_or_else(|| anyhow!("vue absente"))
    }

    pub fn target(&self, t: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11RenderTargetView> {
        let d = D3D11_RENDER_TARGET_VIEW_DESC { Format: format, ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D, Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } } };
        let mut v = None;
        unsafe { self.device.CreateRenderTargetView(t, Some(&d), Some(&mut v))? };
        v.ok_or_else(|| anyhow!("vue absente"))
    }

    pub fn painter(&self) -> Result<Painter> {
        Painter::new(self)
    }
}

/// Couleurs de l'écran (RVB) vers celles de la vidéo (BT.709, plage réduite), et retour.
const SHADERS: &str = r#"
struct V { float4 p : SV_Position; float2 t : TEXCOORD; };
Texture2D<float4> a : register(t0);
Texture2D<float2> b : register(t1);
SamplerState s : register(s0);
cbuffer C : register(b0) { float2 part; float2 unused; };

V full(uint i : SV_VertexID) {
    V o;
    float2 t = float2((i << 1) & 2, i & 2);
    o.p = float4(t * float2(2, -2) + float2(-1, 1), 0, 1);
    o.t = t * part;
    return o;
}
float luma(V v) : SV_Target {
    return dot(a.Sample(s, v.t).rgb, float3(0.182586, 0.614231, 0.062007)) + 0.062745;
}
float2 chroma(V v) : SV_Target {
    float3 c = a.Sample(s, v.t).rgb;
    return float2(dot(c, float3(-0.100644, -0.338572, 0.439216)), dot(c, float3(0.439216, -0.398942, -0.040274))) + 0.501961;
}
float4 color(V v) : SV_Target {
    float y = 1.164384 * (a.Sample(s, v.t).r - 0.062745);
    float2 c = b.Sample(s, v.t) - 0.501961;
    return float4(saturate(float3(y + 1.792741 * c.y, y - 0.213249 * c.x - 0.532909 * c.y, y + 2.112402 * c.x)), 1);
}
"#;

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let (mut code, mut errors): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
    unsafe {
        let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec();
        D3DCompile(SHADERS.as_ptr() as *const _, SHADERS.len(), None, None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut errors))
            .map_err(|e| anyhow!("{e} {}", errors.as_ref().map(|b| String::from_utf8_lossy(&bytes(b)).into_owned()).unwrap_or_default()))?;
        code.as_ref().map(bytes).ok_or_else(|| anyhow!("programme graphique vide"))
    }
}

#[derive(Clone, Copy)]
pub enum Paint {
    Luma,
    Chroma,
    Color,
}

/// Dessine une texture entière dans une autre, en convertissant ses couleurs.
pub struct Painter {
    ctx: ID3D11DeviceContext,
    full: ID3D11VertexShader,
    luma: ID3D11PixelShader,
    chroma: ID3D11PixelShader,
    color: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    part: ID3D11Buffer,
    set: std::cell::Cell<[f32; 2]>,
}

impl Painter {
    fn new(gpu: &Gpu) -> Result<Painter> {
        unsafe {
            let d = &gpu.device;
            let mut full = None;
            d.CreateVertexShader(&compile(s!("full"), s!("vs_4_0"))?, None, Some(&mut full))?;
            let pixel = |name| -> Result<ID3D11PixelShader> {
                let mut p = None;
                d.CreatePixelShader(&compile(name, s!("ps_4_0"))?, None, Some(&mut p))?;
                p.ok_or_else(|| anyhow!("programme graphique absent"))
            };
            let mut sampler = None;
            let sd = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            d.CreateSamplerState(&sd, Some(&mut sampler))?;
            let mut part = None;
            let bd = D3D11_BUFFER_DESC { ByteWidth: 16, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            d.CreateBuffer(&bd, None, Some(&mut part))?;
            let gone = || anyhow!("ressource graphique absente");
            Ok(Painter {
                ctx: gpu.ctx.clone(),
                full: full.ok_or_else(gone)?,
                luma: pixel(s!("luma"))?,
                chroma: pixel(s!("chroma"))?,
                color: pixel(s!("color"))?,
                sampler: sampler.ok_or_else(gone)?,
                part: part.ok_or_else(gone)?,
                set: Default::default(),
            })
        }
    }

    /// `from` : une ou deux textures. `area` : gauche, haut, largeur, hauteur. `part` : portion utile de la source.
    pub fn draw(&self, what: Paint, from: &[Option<ID3D11ShaderResourceView>], to: &ID3D11RenderTargetView, area: [f32; 4], part: [f32; 2]) {
        unsafe {
            let c = &self.ctx;
            if self.set.replace(part) != part {
                let v = [part[0], part[1], 0.0, 0.0];
                c.UpdateSubresource(&self.part, 0, None, v.as_ptr() as *const _, 0, 0);
            }
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.full, None);
            c.VSSetConstantBuffers(0, Some(&[Some(self.part.clone())]));
            c.PSSetShader(
                match what {
                    Paint::Luma => &self.luma,
                    Paint::Chroma => &self.chroma,
                    Paint::Color => &self.color,
                },
                None,
            );
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.PSSetShaderResources(0, Some(from));
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: area[0], TopLeftY: area[1], Width: area[2], Height: area[3], MinDepth: 0.0, MaxDepth: 1.0 }]));
            c.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
            c.Draw(3, 0);
            // Libère les textures : la suivante peut être à la fois lue et écrite.
            c.PSSetShaderResources(0, Some(&[None, None]));
            c.OMSetRenderTargets(Some(&[None]), None);
        }
    }
}
