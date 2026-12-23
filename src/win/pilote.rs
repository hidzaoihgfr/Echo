//! Installation et retrait du pilote d'écran virtuel. C'est la seule partie d'Écho qui demande les droits d'administrateur.
//!
//! Le pilote est « Virtual Display Driver » (licence MIT), signé par la SignPath Foundation. Écho le livre tel quel.
use super::display::{self, HARDWARE};
use super::{text, wide};
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

#[cfg(pilote)]
const FILES: [(&str, &[u8]); 3] = [
    ("MttVDD.inf", include_bytes!("../../pilote/MttVDD.inf")),
    ("MttVDD.cat", include_bytes!("../../pilote/MttVDD.cat")),
    ("MttVDD.dll", include_bytes!("../../pilote/MttVDD.dll")),
];
/// Compilé sans le pilote (machine de développement).
#[cfg(not(pilote))]
const FILES: [(&str, &[u8]); 0] = [];

/// Classe « cartes graphiques » de Windows.
const DISPLAY: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);

/// Tailles des écrans de portables courants.
const SIZES: [(u32, u32); 17] = [
    (1280, 720), (1280, 800), (1366, 768), (1440, 900), (1536, 864), (1600, 900), (1920, 1080), (1920, 1200), (2160, 1440),
    (2240, 1400), (2256, 1504), (2560, 1440), (2560, 1600), (2880, 1800), (3000, 2000), (3072, 1920), (3840, 2160),
];

/// Réglages lus par le pilote : un écran, 60 images par seconde, et la souris dessinée dans l'image.
fn settings() -> String {
    let sizes: String = SIZES.iter().map(|(w, h)| format!("        <resolution><width>{w}</width><height>{h}</height><refresh_rate>60</refresh_rate></resolution>\r\n")).collect();
    format!(
        "<?xml version='1.0' encoding='utf-8'?>\r\n<!-- Écrit par Écho -->\r\n<vdd_settings>\r\n    <monitors><count>1</count></monitors>\r\n    <gpu><friendlyname>default</friendlyname></gpu>\r\n    <global><g_refresh_rate>60</g_refresh_rate></global>\r\n    <resolutions>\r\n{sizes}    </resolutions>\r\n    <logging><SendLogsThroughPipe>false</SendLogsThroughPipe><logging>false</logging><debuglogging>false</debuglogging></logging>\r\n    <colour><SDR10bit>false</SDR10bit><HDRPlus>false</HDRPlus><ColourFormat>RGB</ColourFormat></colour>\r\n    <cursor><HardwareCursor>false</HardwareCursor><CursorMaxX>128</CursorMaxX><CursorMaxY>128</CursorMaxY><AlphaCursorSupport>true</AlphaCursorSupport><XorCursorSupportLevel>2</XorCursorSupportLevel></cursor>\r\n</vdd_settings>\r\n"
    )
}

pub fn is_installed() -> bool {
    display::find().is_some()
}

fn home() -> PathBuf {
    std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| "C:\\Program Files".into()).join("Echo")
}

/// Compte rendu laissé par la partie qui tourne en administrateur.
fn report() -> PathBuf {
    home().join("installation.txt")
}

// ---------------- Depuis l'application, sans droits particuliers ----------------

/// Relance Écho en administrateur pour une seule tâche. Windows demande l'accord de l'utilisateur.
fn as_admin(task: &str) -> Result<()> {
    let exe = wide(&std::env::current_exe()?.to_string_lossy());
    let task = wide(task);
    let mut i = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(task.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut i).map_err(|_| anyhow!("L'autorisation de Windows a été refusée."))?;
        WaitForSingleObject(i.hProcess, INFINITE);
        let mut code = 1;
        let _ = GetExitCodeProcess(i.hProcess, &mut code);
        let _ = CloseHandle(i.hProcess);
        if code != 0 {
            bail!("{}", std::fs::read_to_string(report()).ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("L'installation s'est arrêtée (code {code}).")));
        }
    }
    Ok(())
}

pub fn ask_install() -> Result<()> {
    as_admin("--installer-pilote")
}
pub fn ask_remove() -> Result<()> {
    as_admin("--retirer-pilote")
}

// ---------------- En administrateur ----------------

/// Exécute une tâche d'administrateur et renvoie le code de sortie.
pub fn run(task: &str) -> i32 {
    let _ = std::fs::create_dir_all(home());
    let r = match task {
        "--installer-pilote" => install(),
        _ => remove(),
    };
    let said = r.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default();
    let _ = std::fs::write(report(), &said);
    if !said.is_empty() {
        eprintln!("{said}");
    }
    r.is_err() as i32
}

fn install() -> Result<()> {
    if FILES.is_empty() {
        bail!("Cette version d'Écho a été compilée sans le pilote d'écran virtuel.");
    }
    let folder = home().join("pilote");
    std::fs::create_dir_all(&folder)?;
    for (name, data) in FILES {
        std::fs::write(folder.join(name), data)?;
    }
    // Endroit fixé par le pilote.
    std::fs::create_dir_all("C:\\VirtualDisplayDriver")?;
    std::fs::write("C:\\VirtualDisplayDriver\\vdd_settings.xml", settings())?;

    let new = nodes()?.is_empty();
    if new {
        add_node().context("Windows refuse d'ajouter l'écran virtuel")?;
    }
    if let Err(e) = update(&folder.join("MttVDD.inf")) {
        if new {
            let _ = remove_nodes();
        }
        return Err(e);
    }
    let until = Instant::now() + Duration::from_secs(15);
    while display::find().is_none() {
        if Instant::now() > until {
            bail!("Le pilote est installé, mais l'écran virtuel n'apparaît pas. Redémarrez l'ordinateur, puis rouvrez Écho.");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // Le pilote allume son écran tout de suite : il ne servira que pendant les séances.
    let until = Instant::now() + Duration::from_secs(6);
    while Instant::now() < until {
        if display::find().map(|v| v.active).unwrap_or(false) {
            std::thread::sleep(Duration::from_millis(700));
            let _ = display::detach();
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn update(inf: &Path) -> Result<()> {
    let (inf, id) = (wide(&inf.to_string_lossy()), wide(HARDWARE));
    unsafe {
        UpdateDriverForPlugAndPlayDevicesW(Some(HWND::default()), PCWSTR(id.as_ptr()), PCWSTR(inf.as_ptr()), INSTALLFLAG_FORCE, None).map_err(|e| match e.code().0 as u32 {
            // L'utilisateur a répondu non à la question de Windows, ou une règle de sécurité l'a fait pour lui.
            0xE000_0243 | 0xE000_0242 | 0x8007_04C7 | 0xE000_0241 => anyhow!("L'installation du pilote a été refusée. Sans lui, Windows ne peut pas avoir d'écran en plus."),
            _ => anyhow!("Windows n'a pas pu installer le pilote : {} ({:#x}).", e.message(), e.code().0),
        })
    }
}

/// Ouvre la liste des cartes graphiques et la referme à la fin.
struct Set(HDEVINFO);
impl Drop for Set {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

fn blank() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() }
}

fn property(set: &Set, d: &SP_DEVINFO_DATA, what: SETUP_DI_REGISTRY_PROPERTY) -> String {
    let mut b = [0u8; 2048];
    unsafe {
        let _ = SetupDiGetDeviceRegistryPropertyW(set.0, d, what, None, Some(&mut b), None);
    }
    text(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
}

/// Écrans virtuels déjà déclarés, qu'ils fonctionnent ou non. Renvoie la clé de leur pilote.
fn nodes() -> Result<Vec<String>> {
    each(|_, _| {})
}

fn each(mut f: impl FnMut(&Set, &SP_DEVINFO_DATA)) -> Result<Vec<String>> {
    unsafe {
        let set = Set(SetupDiGetClassDevsW(Some(&DISPLAY), PCWSTR::null(), None, SETUP_DI_GET_CLASS_DEVS_FLAGS(0))?);
        let (mut i, mut v) = (0, vec![]);
        let mut d = blank();
        while SetupDiEnumDeviceInfo(set.0, i, &mut d).is_ok() {
            if property(&set, &d, SPDRP_HARDWAREID).eq_ignore_ascii_case(HARDWARE) {
                v.push(property(&set, &d, SPDRP_DRIVER));
                f(&set, &d);
            }
            i += 1;
        }
        Ok(v)
    }
}

fn add_node() -> Result<()> {
    unsafe {
        let set = Set(SetupDiCreateDeviceInfoList(Some(&DISPLAY), None)?);
        let mut d = blank();
        SetupDiCreateDeviceInfoW(set.0, w!("Display"), &DISPLAY, PCWSTR::null(), None, DICD_GENERATE_ID, Some(&mut d))?;
        // Liste de textes : chacun finit par un zéro, et la liste aussi.
        let ids: Vec<u8> = HARDWARE.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
        SetupDiSetDeviceRegistryPropertyW(set.0, &mut d, SPDRP_HARDWAREID, Some(&ids))?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set.0, Some(&d))?;
    }
    Ok(())
}

fn remove_nodes() -> Result<Vec<String>> {
    each(|set, d| unsafe {
        let _ = SetupDiCallClassInstaller(DIF_REMOVE, set.0, Some(d));
    })
}

/// Nom du fichier de pilote que Windows a gardé (« oem42.inf »).
fn stored(driver: &str) -> Option<String> {
    let key = wide(&format!("SYSTEM\\CurrentControlSet\\Control\\Class\\{driver}"));
    let mut b = [0u16; 260];
    let mut n = std::mem::size_of_val(&b) as u32;
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(key.as_ptr()), w!("InfPath"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut _), Some(&mut n)) }.ok().ok()?;
    Some(text(&b)).filter(|s| s.to_lowercase().starts_with("oem"))
}

fn remove() -> Result<()> {
    let _ = display::detach();
    let infs: Vec<String> = nodes()?.iter().filter_map(|d| stored(d)).collect();
    remove_nodes()?;
    for i in infs {
        let i = wide(&i);
        unsafe {
            let _ = SetupUninstallOEMInfW(PCWSTR(i.as_ptr()), SUOI_FORCEDELETE, None);
        }
    }
    let _ = std::fs::remove_dir_all("C:\\VirtualDisplayDriver");
    let _ = std::fs::remove_dir_all(home().join("pilote"));
    if !nodes()?.is_empty() {
        bail!("L'écran virtuel n'a pas pu être retiré. Redémarrez l'ordinateur, puis réessayez.");
    }
    Ok(())
}
