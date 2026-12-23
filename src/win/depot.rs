//! Écho s'installe lui-même, pour ce compte seulement et sans droits particuliers : le fichier téléchargé se copie à sa
//! place, ajoute son raccourci au menu Démarrer, et peut être retiré depuis les Paramètres de Windows.
use super::{text, wide, zone};
use anyhow::{anyhow, bail, Context, Result};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Echo";
/// Démarrage avec Windows : sans fenêtre.
pub const QUIET: &str = "--discret";
/// L'ancien Écho finit de partir.
pub const AFTER: &str = "--apres";
const NO_WINDOW: u32 = 0x0800_0000;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn folder(var: &str) -> Result<PathBuf> {
    std::env::var_os(var).map(PathBuf::from).ok_or_else(|| anyhow!("{var} est introuvable"))
}

pub fn home() -> Result<PathBuf> {
    Ok(folder("LOCALAPPDATA")?.join("Programs").join("Echo"))
}
pub fn exe() -> Result<PathBuf> {
    Ok(home()?.join("Echo.exe"))
}
fn shortcut() -> Result<PathBuf> {
    Ok(folder("APPDATA")?.join("Microsoft\\Windows\\Start Menu\\Programs\\Écho.lnk"))
}

/// Ce programme est-il celui qui est installé ?
pub fn is_home() -> bool {
    let same = |a: &Path, b: &Path| a.canonicalize().ok().zip(b.canonicalize().ok()).map(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str())).unwrap_or(false);
    std::env::current_exe().ok().zip(exe().ok()).map(|(a, b)| same(&a, &b)).unwrap_or(false)
}

// ---------------- Registre ----------------

fn put(key: &str, name: &str, value: &str) -> Result<()> {
    let (k, n, v) = (wide(key), wide(name), wide(value));
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), REG_SZ.0, Some(v.as_ptr() as *const _), v.len() as u32 * 2) }.ok()?;
    Ok(())
}
fn put_number(key: &str, name: &str, value: u32) -> Result<()> {
    let (k, n) = (wide(key), wide(name));
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), REG_DWORD.0, Some(&value as *const _ as *const _), 4) }.ok()?;
    Ok(())
}
fn get(key: &str, name: &str) -> Option<String> {
    let (k, n) = (wide(key), wide(name));
    let mut b = [0u16; 600];
    let mut len = std::mem::size_of_val(&b) as u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut _), Some(&mut len)) }.ok().ok()?;
    Some(text(&b))
}
fn drop_value(key: &str, name: &str) {
    let (k, n) = (wide(key), wide(name));
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()));
    }
}

/// Écho démarre-t-il avec Windows ?
pub fn starts() -> bool {
    get(RUN, "Echo").is_some()
}
pub fn set_starts(on: bool) -> Result<()> {
    if on {
        put(RUN, "Echo", &format!("\"{}\" {QUIET}", exe()?.display()))
    } else {
        drop_value(RUN, "Echo");
        Ok(())
    }
}

// ---------------- Installation ----------------

/// Écrit un fichier, en laissant à l'ancien programme le temps de se fermer.
pub fn write(to: &Path, data: &[u8]) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match std::fs::write(to, data) {
            Ok(()) => return Ok(()),
            Err(e) if Instant::now() > until => return Err(e).with_context(|| format!("impossible d'écrire {}", to.display())),
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}

fn link(at: &Path, target: &Path) -> Result<()> {
    let (at, target, dir) = (wide(&at.to_string_lossy()), wide(&target.to_string_lossy()), wide(&home()?.to_string_lossy()));
    // Dans son propre fil : la fenêtre d'Écho règle ces bibliothèques autrement.
    std::thread::spawn(move || -> Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            l.SetPath(PCWSTR(target.as_ptr()))?;
            l.SetWorkingDirectory(PCWSTR(dir.as_ptr()))?;
            l.cast::<IPersistFile>()?.Save(PCWSTR(at.as_ptr()), true)?;
        }
        Ok(())
    })
    .join()
    .map_err(|_| anyhow!("raccourci impossible"))?
}

/// Fiche dans « Applications installées » de Windows.
fn declare() -> Result<()> {
    let e = exe()?;
    for (n, v) in [
        ("DisplayName", "Écho".to_string()),
        ("DisplayVersion", version().into()),
        ("Publisher", "Écho".into()),
        ("DisplayIcon", e.display().to_string()),
        ("InstallLocation", home()?.display().to_string()),
        ("UninstallString", format!("\"{}\" --desinstaller", e.display())),
    ] {
        put(UNINSTALL, n, &v)?;
    }
    let size = std::fs::metadata(&e).map(|m| m.len() / 1024).unwrap_or(0) as u32;
    for (n, v) in [("EstimatedSize", size), ("NoModify", 1), ("NoRepair", 1)] {
        put_number(UNINSTALL, n, v)?;
    }
    Ok(())
}

pub fn launch(args: &[&str]) -> Result<()> {
    Command::new(exe()?).args(args).spawn().context("Écho n'a pas pu être relancé")?;
    Ok(())
}

/// S'installe si besoin. `true` : l'Écho installé a pris le relais, celui-ci peut s'arrêter.
pub fn settle() -> Result<bool> {
    if is_home() {
        // Après une mise à jour, la fiche de Windows annonce la nouvelle version.
        if get(UNINSTALL, "DisplayVersion").as_deref() != Some(version()) {
            declare()?;
        }
        return Ok(false);
    }
    let (to, me) = (exe()?, std::fs::read(std::env::current_exe()?)?);
    let first = !to.exists();
    let there = get(UNINSTALL, "DisplayVersion").unwrap_or_default();
    // Un ancien fichier retrouvé dans les téléchargements ne remplace pas une version plus récente.
    let keep = !first && (crate::maj::newer(&there, version()) || std::fs::read(&to).map(|b| b == me).unwrap_or(false));
    if !keep {
        if !zone::make_room() {
            bail!("Écho est ouvert et ne se ferme pas. Fermez-le depuis son icône près de l'horloge, puis réessayez.");
        }
        std::fs::create_dir_all(home()?)?;
        write(&to, &me)?;
        declare()?;
        link(&shortcut()?, &to)?;
        if first {
            set_starts(true)?;
        }
        crate::journal!("Écho {} installé dans {}", version(), home()?.display());
    }
    launch(&[])?;
    Ok(true)
}

/// Retire Écho de ce PC : programme, réglages, et pilote d'écran virtuel s'il est là.
pub fn remove() -> Result<()> {
    zone::make_room();
    if super::pilote::is_installed() {
        super::pilote::ask_remove().context("L'écran virtuel est resté installé")?;
    }
    let _ = set_starts(false);
    let k = wide(UNINSTALL);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()));
    }
    let _ = std::fs::remove_file(shortcut()?);
    let _ = std::fs::remove_dir_all(crate::config::folder());
    // Un programme ne peut pas s'effacer lui-même : Windows s'en charge juste après.
    let h = home()?;
    if h.ends_with("Programs\\Echo") {
        let _ = Command::new("cmd").raw_arg(format!("/c ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", h.display())).creation_flags(NO_WINDOW).current_dir(folder("TEMP")?).spawn();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_registry() {
        let k = "Software\\EchoEssai";
        put(k, "Nom", "Écho « été »").unwrap();
        assert_eq!(get(k, "Nom").as_deref(), Some("Écho « été »"));
        drop_value(k, "Nom");
        assert_eq!(get(k, "Nom"), None);
        let w = wide(k);
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(w.as_ptr())) }.ok().unwrap();
    }

    #[test]
    fn makes_a_shortcut() {
        let at = std::env::temp_dir().join("Écho essai.lnk");
        link(&at, Path::new("C:\\Windows\\notepad.exe")).unwrap();
        assert!(std::fs::metadata(&at).unwrap().len() > 100);
        let _ = std::fs::remove_file(at);
    }
}
