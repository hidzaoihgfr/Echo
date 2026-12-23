//! Tout ce qui est propre à Windows : écran virtuel, capture, compression, affichage.
pub mod capture;
pub mod decode;
pub mod display;
pub mod gpu;
pub mod nvenc;
pub mod pilote;
pub mod soft;
pub mod source;
pub mod view;
pub mod wifi;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_LITE, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Texte pour Windows : UTF-16 terminé par un zéro.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Lit un texte de Windows, arrêté au premier zéro.
pub fn text(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
}

/// Au lancement : tailles d'écran réelles, sans la mise à l'échelle de Windows.
pub fn init_process() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// À appeler au début de chaque tâche qui compresse ou décompresse.
pub fn init_thread() -> anyhow::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
    }
    Ok(())
}

unsafe extern "system" fn on_shutdown(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_ENDSESSION && wp.0 != 0 {
        let _ = display::detach();
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Windows s'éteint pendant une séance : l'écran virtuel est retiré, sinon il serait encore là au prochain démarrage.
pub fn watch_shutdown() {
    std::thread::spawn(|| unsafe {
        let Ok(me) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(on_shutdown), hInstance: me.into(), lpszClassName: w!("EchoArret"), ..Default::default() };
        RegisterClassW(&class);
        // Invisible, mais fenêtre ordinaire : Windows ne prévient que celles-là.
        if CreateWindowExW(WS_EX_TOOLWINDOW, w!("EchoArret"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(me.into()), None).is_err() {
            return;
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            DispatchMessageW(&m);
        }
    });
}
