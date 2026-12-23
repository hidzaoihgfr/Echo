//! La fenêtre du deuxième écran : plein écran, sans bordure, elle affiche les images dès leur arrivée.
use super::decode::{Decoder, Image};
use super::gpu::{Gpu, Paint, Painter};
use crate::seance::{Bell, Screen, Start, Stats, View};
use anyhow::{anyhow, Context, Result};
use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_I};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Réveille la fenêtre depuis la tâche qui reçoit les images.
struct Event(isize);
impl Bell for Event {
    fn ring(&self) {
        unsafe {
            let _ = SetEvent(HANDLE(self.0 as *mut _));
        }
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(HANDLE(self.0 as *mut _));
        }
    }
}

/// Ce que Windows signale à la fenêtre.
struct Signals {
    closed: Cell<bool>,
    /// À redessiner sans attendre une nouvelle image.
    stale: Cell<bool>,
    moved: Cell<Option<Instant>>,
    at: Cell<(i32, i32)>,
    /// Mesures toujours visibles (touche I).
    pinned: Cell<bool>,
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Signals;
    if let Some(s) = p.as_ref() {
        match msg {
            WM_CLOSE => {
                s.closed.set(true);
                return LRESULT(0);
            }
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => s.closed.set(true),
            WM_KEYDOWN if wp.0 as u16 == VK_I.0 => s.pinned.set(!s.pinned.get()),
            WM_MOUSEMOVE => {
                // Windows envoie parfois ce message sans que la souris ait bougé.
                let at = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
                if s.at.replace(at) != at {
                    s.moved.set(Some(Instant::now()));
                }
            }
            WM_SETCURSOR if !s.recent() => {
                SetCursor(None);
                return LRESULT(1);
            }
            WM_SIZE | WM_DISPLAYCHANGE => s.stale.set(true),
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                s.stale.set(true);
                let _ = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

impl Signals {
    /// La souris du portable vient de bouger : elle réapparaît, avec les mesures.
    fn recent(&self) -> bool {
        self.moved.get().map(|t| t.elapsed() < Duration::from_secs(4)).unwrap_or(false)
    }
}

/// Petit panneau de mesures, posé par-dessus l'image.
struct Panel {
    hwnd: HWND,
    text: Box<std::cell::RefCell<Vec<u16>>>,
    shown: bool,
}

unsafe extern "system" fn on_panel(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const std::cell::RefCell<Vec<u16>>;
    if let (WM_PAINT, Some(text)) = (msg, p.as_ref()) {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        let back = CreateSolidBrush(COLORREF(0x001a1412));
        FillRect(dc, &r, back);
        let _ = DeleteObject(back.into());
        let size = 15 * GetDpiForWindow(hwnd) as i32 / 96;
        let font = CreateFontW(-size, 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00f5f0ee));
        let mut inner = RECT { left: size, top: size * 2 / 3, right: r.right - size, bottom: r.bottom };
        // Copie : Windows lit un texte vide à une adresse invalide, et peut modifier celui qu'on lui donne.
        let mut said = text.borrow().clone();
        if !said.is_empty() {
            DrawTextW(dc, &mut said, &mut inner, DT_LEFT | DT_NOPREFIX);
        }
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(hwnd, &ps);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

impl Panel {
    unsafe fn new(over: HWND, at: RECT) -> Result<Panel> {
        let me = GetModuleHandleW(None)?;
        let class = WNDCLASSW { lpfnWndProc: Some(on_panel), hInstance: me.into(), lpszClassName: w!("EchoMesures"), ..Default::default() };
        RegisterClassW(&class);
        let k = GetDpiForWindow(over) as i32;
        let (width, height) = (470 * k / 96, 92 * k / 96);
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED;
        let hwnd = CreateWindowExW(ex, w!("EchoMesures"), w!(""), WS_POPUP, at.left + 24 * k / 96, at.top + 24 * k / 96, width, height, Some(over), None, Some(me.into()), None)?;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 225, LWA_ALPHA)?;
        let text = Box::new(std::cell::RefCell::new("En attente de la première image…".encode_utf16().collect::<Vec<u16>>()));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &*text as *const _ as isize);
        Ok(Panel { hwnd, text, shown: false })
    }

    fn write(&mut self, s: &str) {
        *self.text.borrow_mut() = s.encode_utf16().collect();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn show(&mut self, on: bool) {
        if std::mem::replace(&mut self.shown, on) != on {
            unsafe {
                let _ = ShowWindow(self.hwnd, if on { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }
}

/// Dernière image décompressée, prête à être redessinée.
struct Shown {
    y: ID3D11ShaderResourceView,
    uv: ID3D11ShaderResourceView,
    /// Textures à remplir : une seule (NV12) ou deux.
    to_y: ID3D11Texture2D,
    to_uv: Option<ID3D11Texture2D>,
    size: (u32, u32),
}

pub struct Window {
    hwnd: HWND,
    signals: Box<Signals>,
    bell: Arc<Event>,
    gpu: Gpu,
    /// La carte graphique sait décompresser la vidéo.
    video: bool,
    painter: Painter,
    swap: IDXGISwapChain1,
    panel: Panel,
    decoder: Option<Decoder>,
    shown: Option<Shown>,
    /// Taille utile de l'image : la décompression ajoute parfois quelques lignes vides.
    picture: (u32, u32),
    started: Instant,
    /// Images données à la suite sans rien obtenir du décompresseur.
    fruitless: u32,
    /// Message affiché à la place des mesures.
    said: bool,
}

/// Sans une seule image après autant d'essais, la carte graphique n'y arrivera pas.
const PATIENCE: u32 = 20;

/// Taille de l'écran principal de ce PC, en pixels réels.
pub fn screen() -> Screen {
    unsafe { Screen { w: GetSystemMetrics(SM_CXSCREEN).max(640) as u32, h: GetSystemMetrics(SM_CYSCREEN).max(480) as u32 } }
}

impl Window {
    /// `full` : plein écran. Sinon une petite fenêtre, pour les essais sur une seule machine.
    pub fn open(title: &str, full: bool) -> Result<Window> {
        unsafe {
            let me = GetModuleHandleW(None)?;
            let class = WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: me.into(), lpszClassName: w!("EchoEcran"), hCursor: LoadCursorW(None, IDC_ARROW)?, style: CS_HREDRAW | CS_VREDRAW, ..Default::default() };
            RegisterClassW(&class);
            let s = screen();
            let area = if full { RECT { left: 0, top: 0, right: s.w as i32, bottom: s.h as i32 } } else { RECT { left: 40, top: 40, right: 680, bottom: 400 } };
            let title = super::wide(title);
            let hwnd = CreateWindowExW(WS_EX_APPWINDOW, w!("EchoEcran"), PCWSTR(title.as_ptr()), WS_POPUP, area.left, area.top, area.right - area.left, area.bottom - area.top, None, None, Some(me.into()), None)?;
            let signals = Box::new(Signals { closed: Cell::new(false), stale: Cell::new(true), moved: Cell::new(None), at: Cell::new((i32::MIN, 0)), pinned: Cell::new(false) });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &*signals as *const _ as isize);

            let (gpu, video) = Gpu::for_view()?;
            let painter = gpu.painter()?;
            let dx = gpu.device.cast::<IDXGIDevice1>()?;
            // Aucune image d'avance : chacune part à l'écran dès qu'elle est prête.
            dx.SetMaximumFrameLatency(1)?;
            let factory: IDXGIFactory2 = dx.GetAdapter()?.GetParent()?;
            let d = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &d, None, None).context("l'affichage n'a pas pu démarrer")?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let panel = Panel::new(hwnd, area)?;
            // Un passage éclair au premier plan la fait passer devant tout, barre des tâches comprise.
            for z in [HWND_TOPMOST, HWND_NOTOPMOST] {
                let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            }
            let _ = SetForegroundWindow(hwnd);
            // Le portable ne s'endort pas tant qu'il sert d'écran.
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
            let bell = Arc::new(Event(CreateEventW(None, false, false, None)?.0 as isize));
            crate::journal!("fenêtre ouverte, {} × {}, {} (vidéo par la carte : {video})", area.right - area.left, area.bottom - area.top, gpu.name);
            Ok(Window { hwnd, signals, bell, gpu, video, painter, swap, panel, decoder: None, shown: None, picture: (0, 0), started: Instant::now(), fruitless: 0, said: false })
        }
    }

    fn prepare(&mut self, size: (u32, u32), joined: bool) -> Result<()> {
        if self.shown.as_ref().map(|s| s.size == size && s.to_uv.is_none() == joined).unwrap_or(false) {
            return Ok(());
        }
        let g = &self.gpu;
        let read = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        let (w, h) = size;
        self.shown = Some(if joined {
            let t = g.texture(w, h, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, read, 0)?;
            Shown { y: g.read(&t, DXGI_FORMAT_R8_UNORM)?, uv: g.read(&t, DXGI_FORMAT_R8G8_UNORM)?, to_y: t, to_uv: None, size }
        } else {
            let (y, uv) = (g.texture(w, h, DXGI_FORMAT_R8_UNORM, D3D11_USAGE_DEFAULT, read, 0)?, g.texture(w / 2, h / 2, DXGI_FORMAT_R8G8_UNORM, D3D11_USAGE_DEFAULT, read, 0)?);
            Shown { y: g.read(&y, DXGI_FORMAT_R8_UNORM)?, uv: g.read(&uv, DXGI_FORMAT_R8G8_UNORM)?, to_y: y, to_uv: Some(uv), size }
        });
        Ok(())
    }

    /// Range l'image décompressée dans nos textures.
    fn keep(&mut self, i: Image, size: (u32, u32)) -> Result<()> {
        self.prepare(size, matches!(i, Image::Card(..)))?;
        let s = self.shown.as_ref().ok_or_else(|| anyhow!("textures absentes"))?;
        unsafe {
            match &i {
                Image::Card(t, at, _) => self.gpu.ctx.CopySubresourceRegion(&s.to_y, 0, 0, 0, 0, t, *at, None),
                Image::Memory { bytes, row } => {
                    let (w, h) = (size.0 as usize, size.1 as usize);
                    debug_assert!(*row == w);
                    self.gpu.ctx.UpdateSubresource(&s.to_y, 0, None, bytes.as_ptr() as *const _, *row as u32, 0);
                    if let Some(uv) = &s.to_uv {
                        self.gpu.ctx.UpdateSubresource(uv, 0, None, bytes[w * h..].as_ptr() as *const _, *row as u32, 0);
                    }
                }
            }
        }
        Ok(())
    }

    fn paint(&mut self) -> Result<()> {
        unsafe {
            let mut r = RECT::default();
            GetClientRect(self.hwnd, &mut r)?;
            let (w, h) = (r.right.max(1) as f32, r.bottom.max(1) as f32);
            let d = self.swap.GetDesc1()?;
            if (d.Width, d.Height) != (r.right.max(1) as u32, r.bottom.max(1) as u32) {
                // Windows refuse tant qu'une ancienne image attend d'être libérée.
                self.gpu.ctx.Flush();
                self.swap.ResizeBuffers(0, 0, 0, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            }
            let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            let to = self.gpu.target(&back, DXGI_FORMAT_B8G8R8A8_UNORM)?;
            self.gpu.ctx.ClearRenderTargetView(&to, &[0.0, 0.0, 0.0, 1.0]);
            if let Some(s) = self.shown.as_ref().filter(|_| self.picture.0 > 0) {
                let (pw, ph) = (self.picture.0 as f32, self.picture.1 as f32);
                // Même forme que l'original : bandes noires plutôt qu'une image étirée.
                let k = (w / pw).min(h / ph);
                let (dw, dh) = ((pw * k).round(), (ph * k).round());
                let area = [((w - dw) / 2.0).floor(), ((h - dh) / 2.0).floor(), dw, dh];
                let part = [pw / s.size.0 as f32, ph / s.size.1 as f32];
                self.painter.draw(Paint::Color, &[Some(s.y.clone()), Some(s.uv.clone())], &to, area, part);
            }
            // Sans attendre : si une image plus récente arrive avant le prochain rafraîchissement, elle prend sa place.
            self.swap.Present(0, DXGI_PRESENT(0)).ok()?;
        }
        self.signals.stale.set(false);
        Ok(())
    }

    /// Relit ce qui est affiché, pour les essais : (largeur, hauteur, pixels bleu-vert-rouge-opacité).
    #[cfg(feature = "essai")]
    pub fn photo(&self) -> Result<(u32, u32, Vec<u8>)> {
        let s = self.shown.as_ref().ok_or_else(|| anyhow!("rien d'affiché"))?;
        let (w, h) = self.picture;
        let t = self.gpu.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?;
        let part = [w as f32 / s.size.0 as f32, h as f32 / s.size.1 as f32];
        self.painter.draw(Paint::Color, &[Some(s.y.clone()), Some(s.uv.clone())], &self.gpu.target(&t, DXGI_FORMAT_B8G8R8A8_UNORM)?, [0.0, 0.0, w as f32, h as f32], part);
        let c = self.gpu.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32)?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        unsafe {
            self.gpu.ctx.CopyResource(&c, &t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.gpu.ctx.Map(&c, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            for y in 0..h as usize {
                out.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w as usize * 4));
            }
            self.gpu.ctx.Unmap(&c, 0);
        }
        Ok((w, h, out))
    }
}

impl View for Window {
    fn wait(&mut self, time: Duration) -> bool {
        unsafe {
            MsgWaitForMultipleObjectsEx(Some(&[HANDLE(self.bell.0 as *mut _)]), time.as_millis() as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        // Les mesures se montrent au début, quand la souris bouge, ou en permanence avec la touche I.
        let on = self.said || self.signals.pinned.get() || self.signals.recent() || self.started.elapsed() < Duration::from_secs(12);
        self.panel.show(on);
        if self.signals.stale.get() {
            if let Err(e) = self.paint() {
                crate::journal!("affichage : {e:#}");
                self.signals.stale.set(false);
            }
        }
        !self.signals.closed.get()
    }

    fn bell(&self) -> Arc<dyn Bell> {
        self.bell.clone()
    }

    fn decoder(&self) -> String {
        if self.decoder.as_ref().map(|d| d.by_card).unwrap_or(false) { "carte graphique" } else { "processeur" }.into()
    }

    fn start(&mut self, s: &Start) -> Result<()> {
        self.picture = (s.w, s.h);
        self.decoder = None;
        let by_card = self.video.then(|| Decoder::new(Some(&self.gpu), s.w, s.h));
        let d = match by_card {
            Some(Ok(d)) => d,
            other => {
                if let Some(Err(e)) = other {
                    crate::journal!("décompression par la carte graphique impossible : {e:#}");
                }
                Decoder::new(None, s.w, s.h)?
            }
        };
        self.decoder = Some(d);
        crate::journal!("image en {} × {}, compression : {}, décompression : {}", s.w, s.h, s.encoder, self.decoder());
        Ok(())
    }

    fn show(&mut self, data: &[u8], visible: bool) -> Result<Option<usize>> {
        let d = self.decoder.as_mut().ok_or_else(|| anyhow!("décompression pas prête"))?;
        let (size, by_card) = (d.size, d.by_card);
        let r = d.feed(data).map(|i| i.map(|i| (i, d.size)));
        let r = r.and_then(|got| match got {
            Some(((i, age), size)) => self.keep(i, size).map(|_| Some(age)),
            None => Ok(None),
        });
        if let Ok(Some(age)) = r {
            self.fruitless = 0;
            if visible {
                self.paint()?;
            }
            return Ok(visible.then_some(age));
        }
        self.fruitless += 1;
        if by_card && self.fruitless >= PATIENCE {
            // Certaines cartes annoncent savoir le faire, puis échouent : le processeur prend le relais.
            crate::journal!("la carte graphique ne décompresse pas l'image ({}), passage au processeur", r.err().map(|e| format!("{e:#}")).unwrap_or_else(|| "aucune image".into()));
            (self.video, self.fruitless) = (false, 0);
            self.decoder = Some(Decoder::new(None, size.0, size.1)?);
            return Err(anyhow!("changement de décompresseur"));
        }
        r.map(|_| None)
    }

    fn say(&mut self, text: Option<&str>) {
        self.said = text.is_some();
        self.panel.write(&text.map(|t| format!("{t}\nÉchap : arrêter")).unwrap_or_default());
    }

    fn stats(&mut self, s: &Stats) {
        let ms = |v: Option<f32>| v.map(|v| format!("{v:.0} ms")).unwrap_or_else(|| "—".into());
        self.panel.write(&format!(
            "{:.0} images/s   ·   retard {} (pire {})   ·   {:.1} Mb/s\n{} × {}   ·   réseau {}   ·   {} → {}\nÉchap : arrêter   ·   I : garder ces mesures",
            s.fps, ms(s.delay), ms(s.worst), s.mbps, s.w, s.h, ms(s.trip), s.encoder, s.decoder
        ).replace('.', ","));
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        #[cfg(feature = "essai")]
        crate::essai::keep_photo(self.photo());
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            SetWindowLongPtrW(self.panel.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.panel.hwnd);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
