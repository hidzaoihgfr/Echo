//! L'icône près de l'horloge, et la fenêtre invisible qui la porte.
//! Cette fenêtre reçoit aussi l'arrêt de Windows, et les demandes d'un autre Écho lancé en double.
use crate::app::Phase;
use crate::config::Role;
use crate::moteur::Engine;
use crate::{ordres, Order};
use super::{text, wide};
use anyhow::Result;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::RegisterSuspendResumeNotification;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("EchoZone");
/// L'icône a été touchée.
const ICON: u32 = WM_APP + 1;
/// Un autre Écho demande : montrer la fenêtre, ou laisser la place.
const SHOW: u32 = WM_APP + 2;
const LEAVE: u32 = WM_APP + 3;
/// La fenêtre vient d'être fermée : dire une fois qu'Écho reste là.
const TELL: u32 = WM_APP + 4;

struct Ctx {
    engine: Arc<Engine>,
    tell: Sender<Order>,
    /// L'explorateur a redémarré : l'icône est à remettre.
    again: u32,
}
static CTX: OnceLock<Ctx> = OnceLock::new();

fn status(e: &Engine) -> String {
    let role = e.shared.config.lock().role;
    match e.shared.phase() {
        Phase::Live(n) => format!("connecté à {n}"),
        Phase::Back(n) => format!("reconnexion à {n}…"),
        Phase::Calling(n) | Phase::Typing(n) | Phase::Showing(n, _) => format!("liaison avec {n}…"),
        Phase::Idle if role.is_none() => "à régler".into(),
        Phase::Idle if role == Some(Role::Screen) && !e.shared.open.load(Ordering::Relaxed) => "en pause".into(),
        Phase::Idle => "en attente".into(),
    }
}

fn copy(to: &mut [u16], s: &str) {
    let v: Vec<u16> = s.encode_utf16().take(to.len() - 1).collect();
    to[..v.len()].copy_from_slice(&v);
    to[v.len()] = 0;
}

/// `false` : la barre des tâches n'en veut pas pour l'instant.
unsafe fn icon(hwnd: HWND, what: NOTIFY_ICON_MESSAGE, tip: &str, balloon: Option<&str>) -> bool {
    let mut d = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, uCallbackMessage: ICON, ..Default::default() };
    if what != NIM_DELETE {
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        // L'icône du programme, posée par la compilation sous le numéro 1.
        d.hIcon = GetModuleHandleW(None).ok().and_then(|m| LoadIconW(Some(m.into()), PCWSTR(1 as *const u16)).ok()).or_else(|| LoadIconW(None, IDI_APPLICATION).ok()).unwrap_or_default();
        copy(&mut d.szTip, tip);
        if let Some(b) = balloon {
            d.uFlags |= NIF_INFO;
            copy(&mut d.szInfoTitle, "Écho");
            copy(&mut d.szInfo, b);
        }
    }
    Shell_NotifyIconW(what, &d).as_bool()
}

unsafe fn menu(hwnd: HWND, c: &Ctx) {
    let Ok(m) = CreatePopupMenu() else { return };
    let e = &c.engine;
    let role = e.shared.config.lock().role;
    let phase = e.shared.phase();
    let add = |id: usize, t: &str, on: bool| {
        let t = wide(t);
        let _ = AppendMenuW(m, if on { MF_STRING } else { MF_STRING | MF_GRAYED }, id, PCWSTR(t.as_ptr()));
    };
    add(0, &format!("Écho : {}", status(e)), false);
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
    add(1, "Ouvrir", true);
    let busy = matches!(phase, Phase::Live(_) | Phase::Back(_) | Phase::Calling(_));
    let known: Vec<_> = e.found().into_iter().filter(|f| e.shared.config.lock().knows(&f.card.id)).take(5).collect();
    match role {
        Some(_) if busy => add(2, "Déconnecter", true),
        Some(Role::Main) if e.ready.load(Ordering::Relaxed) => known.iter().enumerate().for_each(|(i, f)| add(10 + i, &format!("Connecter à {}", f.card.name), true)),
        Some(Role::Screen) if !e.shared.open.load(Ordering::Relaxed) => add(3, "Reprendre", true),
        _ => {}
    }
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
    add(9, "Quitter Écho", true);
    let _ = SetMenuDefaultItem(m, 1, 0);
    let mut at = POINT::default();
    let _ = GetCursorPos(&mut at);
    // Sans ça, le menu resterait ouvert quand on clique ailleurs.
    let _ = SetForegroundWindow(hwnd);
    let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, hwnd, None).0 as usize;
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(m);
    match picked {
        1 => drop(c.tell.send(Order::Open)),
        2 => e.disconnect(),
        3 => e.shared.open.store(true, Ordering::Relaxed),
        9 => drop(c.tell.send(Order::Quit)),
        n if n >= 10 => {
            if let Some(f) = known.get(n - 10) {
                e.connect(f.ip, Some(f.card.id.clone()), f.card.name.clone());
            }
        }
        _ => {}
    }
    crate::ui::wake();
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(c) = CTX.get() else { return DefWindowProcW(hwnd, msg, wp, lp) };
    let order = |o: Order| {
        let _ = c.tell.send(o);
        crate::ui::wake();
        LRESULT(0)
    };
    match msg {
        ICON if matches!(lp.0 as u32, WM_LBUTTONUP | NIN_BALLOONUSERCLICK) => order(Order::Open),
        ICON if lp.0 as u32 == WM_RBUTTONUP => {
            menu(hwnd, c);
            LRESULT(0)
        }
        // Pulse demande quelque chose, à la voix de quelqu'un.
        WM_COPYDATA if lp.0 != 0 => {
            let d = &*(lp.0 as *const COPYDATASTRUCT);
            if d.dwData != ordres::MARK || d.lpData.is_null() || d.cbData > 1024 {
                return LRESULT(0);
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(d.lpData as *const u8, d.cbData as usize)).into_owned();
            let r = ordres::obey(&c.engine, &text);
            crate::ui::wake();
            LRESULT(r)
        }
        SHOW => order(Order::Open),
        LEAVE => order(Order::Quit),
        TELL => {
            icon(hwnd, NIM_MODIFY, &format!("Écho : {}", status(&c.engine)), Some("Écho reste ouvert ici, près de l'horloge."));
            LRESULT(0)
        }
        WM_TIMER => {
            thread_local!(static LAST: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
            let tip = format!("Écho : {}", status(&c.engine));
            LAST.with(|l| {
                // Au démarrage de Windows, la barre des tâches n'est pas toujours prête : on recommence jusqu'à ce que l'icône y soit.
                if *l.borrow() != tip && (icon(hwnd, NIM_MODIFY, &tip, None) || icon(hwnd, NIM_ADD, &tip, None)) {
                    *l.borrow_mut() = tip;
                }
            });
            // Un code à montrer alors que la fenêtre est fermée : personne ne le verrait.
            if matches!(c.engine.shared.phase(), Phase::Showing(..)) && !crate::ui::is_open() {
                return order(Order::Open);
            }
            LRESULT(0)
        }
        // Windows s'éteint pendant une séance : au revoir à l'autre PC, et l'écran virtuel est retiré, sinon il serait encore là
        // au prochain démarrage.
        WM_ENDSESSION if wp.0 != 0 => {
            c.engine.close();
            let _ = super::display::detach();
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            match wp.0 as u32 {
                PBT_APMSUSPEND => c.engine.asleep(),
                PBT_APMRESUMEAUTOMATIC => c.engine.awake(),
                _ => {}
            }
            LRESULT(1)
        }
        m if m == c.again => {
            icon(hwnd, NIM_ADD, &format!("Écho : {}", status(&c.engine)), None);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// L'icône disparaît quand on le lâche.
pub struct Zone(isize);

impl Zone {
    pub fn start(engine: Arc<Engine>, tell: Sender<Order>) -> Result<Zone> {
        let (ok, made) = channel::<Result<isize>>();
        std::thread::spawn(move || unsafe {
            let open = || -> Result<HWND> {
                let again = RegisterWindowMessageW(w!("TaskbarCreated"));
                let _ = CTX.set(Ctx { engine: engine.clone(), tell, again });
                let me = GetModuleHandleW(None)?;
                let class = WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: me.into(), lpszClassName: CLASS, ..Default::default() };
                RegisterClassW(&class);
                // Invisible, mais fenêtre ordinaire : Windows n'annonce son arrêt qu'à celles-là.
                let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("Écho"), WS_POPUP, 0, 0, 0, 0, None, None, Some(me.into()), None)?;
                icon(hwnd, NIM_ADD, &format!("Écho : {}", status(&engine)), None);
                SetTimer(Some(hwnd), 1, 1500, None);
                // Sans cette demande, les portables récents (veille « connectée ») ne préviennent pas.
                let _ = RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE);
                Ok(hwnd)
            };
            match open() {
                Ok(h) => drop(ok.send(Ok(h.0 as isize))),
                Err(e) => return drop(ok.send(Err(e))),
            }
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        });
        Ok(Zone(made.recv()??))
    }

    /// Prévient, une seule fois, qu'Écho continue après la fermeture de sa fenêtre.
    pub fn tell(&self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.0 as *mut _)), TELL, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for Zone {
    fn drop(&mut self) {
        unsafe {
            icon(HWND(self.0 as *mut _), NIM_DELETE, "", None);
        }
    }
}

// ---------------- Un seul Écho à la fois ----------------

fn other() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, None) }.ok().filter(|h| !h.is_invalid())
}

fn ask(what: u32) {
    if let Some(h) = other() {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            // L'autre Écho pourra ainsi passer au premier plan.
            let _ = AllowSetForegroundWindow(pid);
            let _ = PostMessageW(Some(h), what, WPARAM(0), LPARAM(0));
        }
    }
}

/// Place tenue par cet Écho, rendue quand on la lâche.
pub struct Only(HANDLE);
impl Drop for Only {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Prend la place, ou montre l'Écho déjà ouvert. `quiet` : au démarrage de Windows, on ne montre rien.
/// `wait` : l'ancien est en train de partir (mise à jour).
pub fn only(quiet: bool, wait: Duration) -> Option<Only> {
    let until = Instant::now() + wait;
    loop {
        unsafe {
            let h = CreateMutexW(None, true, w!("Local\\EchoUnique")).ok()?;
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return Some(Only(h));
            }
            let _ = CloseHandle(h);
        }
        if Instant::now() >= until {
            if !quiet {
                ask(SHOW);
            }
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Demande à l'Écho ouvert de partir, et attend qu'il l'ait fait.
pub fn make_room() -> bool {
    let until = Instant::now() + Duration::from_secs(12);
    while other().is_some() {
        if Instant::now() > until {
            return false;
        }
        ask(LEAVE);
        std::thread::sleep(Duration::from_millis(300));
    }
    true
}

/// Petit message de Windows, pour ce qui se passe sans fenêtre.
pub fn say(t: &str) {
    let t = wide(t);
    unsafe {
        MessageBoxW(None, PCWSTR(t.as_ptr()), w!("Écho"), MB_OK | MB_ICONINFORMATION);
    }
}

/// Nom de classe d'une fenêtre, pour les essais.
#[allow(dead_code)]
pub fn class_of(h: HWND) -> String {
    let mut b = [0u16; 64];
    unsafe { GetClassNameW(h, &mut b) };
    text(&b)
}
