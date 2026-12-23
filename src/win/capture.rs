//! Capture d'un écran par Windows (Desktop Duplication) : une image seulement quand quelque chose a changé.
use super::gpu::Gpu;
use crate::temps::ticks_to_us;
use anyhow::{anyhow, Context, Result};
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::*;

pub struct Capture {
    pub gpu: Gpu,
    dup: IDXGIOutputDuplication,
    /// Copie de la dernière image de l'écran.
    frame: ID3D11Texture2D,
    pub view: ID3D11ShaderResourceView,
    pub w: u32,
    pub h: u32,
    /// Windows dessine la souris à part, hors de l'image : signalé une fois dans le journal.
    apart: bool,
}

pub enum Grab {
    Still,
    /// Date d'affichage à l'écran.
    New(i64),
    /// Windows a repris l'écran (changement de résolution, demande d'autorisation…) : il faut rouvrir.
    Lost,
}

/// Cherche l'écran `name` (« \\.\DISPLAY2 ») et la carte graphique qui le porte.
fn find(name: &str) -> Result<Option<(IDXGIAdapter1, IDXGIOutput)>> {
    unsafe {
        // Une liste neuve à chaque fois : un écran qui vient d'apparaître n'est pas dans l'ancienne.
        let f: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut a = 0;
        while let Ok(adapter) = f.EnumAdapters1(a) {
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                let d = output.GetDesc()?;
                if d.AttachedToDesktop.as_bool() && super::text(&d.DeviceName) == name {
                    return Ok(Some((adapter, output)));
                }
                o += 1;
            }
            a += 1;
        }
        Ok(None)
    }
}

impl Capture {
    /// Attend que l'écran soit prêt, au plus `patience`.
    pub fn open(name: &str, patience: Duration) -> Result<Capture> {
        let until = Instant::now() + patience;
        loop {
            let r = Self::try_open(name);
            if r.is_ok() || Instant::now() > until {
                return r;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    fn try_open(name: &str) -> Result<Capture> {
        let (adapter, output) = find(name)?.ok_or_else(|| anyhow!("L'écran virtuel n'apparaît pas."))?;
        let gpu = Gpu::on(&adapter)?;
        unsafe {
            // La forme récente demande explicitement des couleurs ordinaires, même si l'écran est en HDR.
            let new = output.cast::<IDXGIOutput5>().and_then(|o| o.DuplicateOutput1(&gpu.device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM]));
            let dup = match new {
                Ok(d) => d,
                Err(_) => output.cast::<IDXGIOutput1>()?.DuplicateOutput(&gpu.device).context("Windows refuse la capture de l'écran virtuel")?,
            };
            let mode = dup.GetDesc().ModeDesc;
            let frame = gpu.texture(mode.Width, mode.Height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE.0 as u32, 0)?;
            let view = gpu.read(&frame, DXGI_FORMAT_B8G8R8A8_UNORM)?;
            Ok(Capture { gpu, dup, frame, view, w: mode.Width, h: mode.Height, apart: false })
        }
    }

    pub fn next(&mut self, wait: Duration) -> Result<Grab> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        unsafe {
            match self.dup.AcquireNextFrame(wait.as_millis() as u32, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Grab::Still),
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST || e.code() == DXGI_ERROR_INVALID_CALL => return Ok(Grab::Lost),
                Err(e) => return Err(e).context("La capture de l'écran s'est arrêtée"),
            }
            if info.LastMouseUpdateTime != 0 && info.PointerPosition.Visible.as_bool() && !self.apart {
                self.apart = true;
                crate::journal!("la souris est dessinée à part par Windows : elle manque dans l'image");
            }
            // Seule la souris a bougé : elle est déjà dessinée dans l'image par le pilote.
            let new = info.LastPresentTime != 0;
            if let (true, Some(r)) = (new, res) {
                self.gpu.ctx.CopyResource(&self.frame, &r.cast::<ID3D11Texture2D>()?);
            }
            let _ = self.dup.ReleaseFrame();
            Ok(if new { Grab::New(ticks_to_us(info.LastPresentTime)) } else { Grab::Still })
        }
    }
}
