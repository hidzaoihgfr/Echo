//! Tout ce qui est propre à Windows : écran virtuel, capture, compression, affichage.
pub mod capture;
pub mod decode;
pub mod depot;
pub mod display;
pub mod gpu;
pub mod nvenc;
pub mod pilote;
pub mod soft;
pub mod source;
pub mod view;
pub mod wifi;
pub mod zone;

use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_LITE, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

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
