//! L'écran virtuel vu par la séance : capturé, converti, compressé.
use super::capture::{Capture, Grab};
use super::display::{self, Attached};
use super::gpu::{Gpu, Paint, Painter};
use crate::seance::{Next, Picture, Screen, Source, Start, START_RATE};
use anyhow::{anyhow, Context, Result};
use std::rc::Rc;
use std::time::Duration;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Image aux couleurs de la vidéo : la luminance, et les couleurs deux fois moins fines.
pub struct Planes {
    pub w: u32,
    pub h: u32,
    pub y: ID3D11Texture2D,
    /// `None` : les couleurs sont dans la même texture (format NV12).
    pub uv: Option<ID3D11Texture2D>,
    to_y: ID3D11RenderTargetView,
    to_uv: ID3D11RenderTargetView,
}

impl Planes {
    /// Une seule texture, pour la puce vidéo.
    pub fn joined(gpu: &Gpu, w: u32, h: u32) -> Result<Planes> {
        let y = gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?;
        Ok(Planes { w, h, to_y: gpu.target(&y, DXGI_FORMAT_R8_UNORM)?, to_uv: gpu.target(&y, DXGI_FORMAT_R8G8_UNORM)?, y, uv: None })
    }

    /// Deux textures, à relire ensuite par le processeur.
    fn split(gpu: &Gpu, w: u32, h: u32) -> Result<Planes> {
        let y = gpu.texture(w, h, DXGI_FORMAT_R8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?;
        let uv = gpu.texture(w / 2, h / 2, DXGI_FORMAT_R8G8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?;
        Ok(Planes { w, h, to_y: gpu.target(&y, DXGI_FORMAT_R8_UNORM)?, to_uv: gpu.target(&uv, DXGI_FORMAT_R8G8_UNORM)?, y, uv: Some(uv) })
    }

    fn fill(&self, p: &Painter, from: &ID3D11ShaderResourceView) {
        let from = [Some(from.clone())];
        p.draw(Paint::Luma, &from, &self.to_y, [0.0, 0.0, self.w as f32, self.h as f32], [1.0, 1.0]);
        p.draw(Paint::Chroma, &from, &self.to_uv, [0.0, 0.0, (self.w / 2) as f32, (self.h / 2) as f32], [1.0, 1.0]);
    }
}

pub trait Encoder {
    /// Compresse l'image courante. Vide si le compresseur n'a encore rien à donner.
    fn encode(&mut self, complete: bool) -> Result<Vec<u8>>;
    fn set_rate(&mut self, bits: u32) -> Result<()>;
    fn name(&self) -> String;
}

/// Capture et compression d'une taille d'écran donnée.
struct Chain {
    cap: Capture,
    painter: Painter,
    planes: Rc<Planes>,
    enc: Box<dyn Encoder>,
}

impl Chain {
    fn open(name: &str, bits: u32) -> Result<Chain> {
        let cap = Capture::open(name, Duration::from_secs(8))?;
        let painter = cap.gpu.painter()?;
        let nvidia = || -> Result<(Rc<Planes>, Box<dyn Encoder>)> {
            let planes = Rc::new(Planes::joined(&cap.gpu, cap.w, cap.h)?);
            let e = super::nvenc::Nvenc::new(&cap.gpu.device, planes.clone(), bits)?;
            Ok((planes, Box::new(e)))
        };
        let (planes, enc) = nvidia().or_else(|e| -> Result<_> {
            crate::journal!("compression par la carte graphique impossible ({}) : {e:#}", cap.gpu.name);
            let planes = Rc::new(Planes::split(&cap.gpu, cap.w, cap.h)?);
            let e = super::soft::Soft::new(&cap.gpu, planes.clone(), bits)?;
            Ok((planes, Box::new(e)))
        })?;
        crate::journal!("capture de {name} en {} × {} par {}, compression : {}", cap.w, cap.h, cap.gpu.name, enc.name());
        Ok(Chain { cap, painter, planes, enc })
    }
}

/// Quand l'image s'immobilise, elle est renvoyée quelques fois : chaque passage la rend plus nette.
const POLISH: u32 = 3;

pub struct VirtualScreen {
    chain: Option<Chain>,
    size: (u32, u32),
    encoder: String,
    bits: u32,
    /// Une image a déjà été capturée depuis l'ouverture.
    seen: bool,
    polish: u32,
    /// En dernier : l'écran n'est retiré qu'une fois la capture fermée.
    screen: Attached,
}

impl VirtualScreen {
    /// Ajoute l'écran virtuel au bureau, à la taille du portable, et commence à le capturer.
    pub fn open(want: Screen, place: Option<(i32, i32)>, on_leave: impl FnOnce((i32, i32)) + Send + 'static) -> Result<VirtualScreen> {
        let v = display::find().ok_or_else(|| anyhow!("L'écran virtuel n'est pas installé."))?;
        let mut screen = Attached { name: v.name.clone(), on_leave: Some(Box::new(on_leave)) };
        display::attach(&v, want.w, want.h, place)?;
        // Windows renomme parfois l'écran en l'allumant.
        screen.name = display::find().map(|v| v.name).unwrap_or(v.name);
        let chain = Chain::open(&screen.name, START_RATE).context("L'écran virtuel est là, mais son image n'a pas pu être capturée")?;
        Ok(VirtualScreen { size: (chain.cap.w, chain.cap.h), encoder: chain.enc.name(), chain: Some(chain), bits: START_RATE, seen: false, polish: 0, screen })
    }
}

impl Source for VirtualScreen {
    fn next(&mut self, wait: Duration, complete: bool) -> Result<Next> {
        let Some(c) = &mut self.chain else {
            // Windows a repris l'écran : on retente jusqu'à ce qu'il le rende.
            match Chain::open(&self.screen.name, self.bits) {
                Ok(c) => {
                    let size = (c.cap.w, c.cap.h);
                    self.encoder = c.enc.name();
                    (self.chain, self.seen) = (Some(c), false);
                    self.size = size;
                    return Ok(Next::Resized);
                }
                Err(e) if display::find().map(|v| v.active).unwrap_or(false) => {
                    crate::journal!("capture pas encore rendue : {e:#}");
                    return Ok(Next::Still);
                }
                Err(e) => return Err(e.context("L'écran virtuel a disparu")),
            }
        };
        let shown = match c.cap.next(wait)? {
            Grab::New(shown) => {
                c.planes.fill(&c.painter, &c.cap.view);
                (self.seen, self.polish) = (true, POLISH);
                shown
            }
            Grab::Still if self.seen && (complete || self.polish > 0) => {
                self.polish = self.polish.saturating_sub(1);
                0
            }
            Grab::Still => return Ok(Next::Still),
            Grab::Lost => {
                self.chain = None;
                return Ok(Next::Still);
            }
        };
        let data = c.enc.encode(complete)?;
        Ok(if data.is_empty() { Next::Still } else { Next::Picture(Picture { data, shown }) })
    }

    fn set_rate(&mut self, bits: u32) {
        self.bits = bits;
        if let Some(e) = self.chain.as_mut().and_then(|c| c.enc.set_rate(bits).err()) {
            crate::journal!("débit inchangé : {e:#}");
        }
    }

    fn start(&self) -> Start {
        Start { w: self.size.0, h: self.size.1, encoder: self.encoder.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::decode::{Decoder, Image};
    use crate::win::soft::Soft;

    const BARS: [[u8; 3]; 8] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255], [0, 0, 0], [128, 128, 128], [165, 176, 255], [255, 160, 40]];

    /// Valeurs attendues pour une couleur (BT.709, plage réduite).
    fn expected(c: [u8; 3]) -> [f64; 3] {
        let [r, g, b] = c.map(|v| v as f64 / 255.0);
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        [16.0 + 219.0 * y, 128.0 + 224.0 * (b - y) / 1.8556, 128.0 + 224.0 * (r - y) / 1.5748]
    }

    /// Luminance puis couleurs d'une image NV12, au milieu de chaque bande.
    fn check(what: &str, w: usize, h: usize, coded: usize, px: &[u8]) {
        for (i, c) in BARS.iter().enumerate() {
            let (x, y) = (w * (2 * i + 1) / 16, h / 2);
            let uv = w * coded + (y / 2) * w + (x / 2) * 2;
            let got = [px[y * w + x], px[uv], px[uv + 1]];
            for (g, e) in got.iter().zip(expected(*c)) {
                assert!((*g as f64 - e).abs() < 3.0, "{what}, bande {i} : {got:?} au lieu de {:?}", expected(*c));
            }
        }
    }

    #[test]
    fn colors_survive_the_trip() {
        crate::win::init_thread().unwrap();
        let (gpu, _) = Gpu::for_view().unwrap();
        let (w, h) = (640u32, 368u32);
        let t = gpu.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE.0 as u32, 0).unwrap();
        let px: Vec<u8> = (0..h).flat_map(|_| (0..w).flat_map(move |x| { let [r, g, b] = BARS[(x * 8 / w) as usize]; [b, g, r, 255] })).collect();
        unsafe { gpu.ctx.UpdateSubresource(&t, 0, None, px.as_ptr() as *const _, w * 4, 0) };
        let view = gpu.read(&t, DXGI_FORMAT_B8G8R8A8_UNORM).unwrap();
        let painter = gpu.painter().unwrap();

        // Chemin de secours : conversion, compression, décompression.
        let split = Rc::new(Planes::split(&gpu, w, h).unwrap());
        split.fill(&painter, &view);
        let mut enc = Soft::new(&gpu, split, 8_000_000).unwrap();
        let mut dec = Decoder::new(None, w, h).unwrap();
        for n in 1..=3 {
            let data = enc.encode(n == 1).unwrap();
            assert!(!data.is_empty(), "image {n} retenue par le compresseur");
            match dec.feed(&data).unwrap() {
                Some((Image::Memory { bytes, .. }, 0)) => check("secours", w as usize, h as usize, dec.size.1 as usize, &bytes),
                _ => panic!("image {n} retenue par le décompresseur"),
            }
        }

        // Chemin de la carte NVIDIA : une seule texture. Toutes les machines d'essai ne le permettent pas.
        match Planes::joined(&gpu, w, h) {
            Err(e) => println!("NV12 impossible sur {} : {e:#}", gpu.name),
            Ok(j) => {
                j.fill(&painter, &view);
                let c = gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32).unwrap();
                let mut px = vec![];
                unsafe {
                    gpu.ctx.CopyResource(&c, &j.y);
                    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                    gpu.ctx.Map(&c, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
                    for y in 0..(h * 3 / 2) as usize {
                        px.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w as usize));
                    }
                    gpu.ctx.Unmap(&c, 0);
                }
                check("carte", w as usize, h as usize, h as usize, &px);
                println!("NV12 vérifié sur {}", gpu.name);
            }
        }
    }
}
