//! L'écran virtuel : le trouver, l'ajouter au bureau de Windows, l'en retirer. Aucun droit d'administrateur n'est nécessaire.
use anyhow::{anyhow, bail, Result};
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::*;

/// Identifiant matériel du pilote (Virtual Display Driver).
pub const HARDWARE: &str = "Root\\MttVDD";

#[derive(Clone, Debug, PartialEq)]
pub struct Virtual {
    /// « \\.\DISPLAY2 »
    pub name: String,
    pub active: bool,
}

fn devices() -> Vec<DISPLAY_DEVICEW> {
    let mut v = vec![];
    for i in 0..64 {
        let mut d = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut d, 0) }.as_bool() {
            break;
        }
        v.push(d);
    }
    v
}

fn active(d: &DISPLAY_DEVICEW) -> bool {
    d.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP)
}

/// L'écran du pilote : celui qui est allumé, sinon celui auquel un moniteur est branché.
pub fn find() -> Option<Virtual> {
    let ours: Vec<_> = devices().into_iter().filter(|d| super::text(&d.DeviceID).eq_ignore_ascii_case(HARDWARE)).collect();
    let wired = |d: &&DISPLAY_DEVICEW| {
        let mut m = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        unsafe { EnumDisplayDevicesW(PCWSTR(d.DeviceName.as_ptr()), 0, &mut m, 0) }.as_bool()
    };
    let d = ours.iter().find(|d| active(d)).or_else(|| ours.iter().find(wired)).or(ours.first())?;
    Some(Virtual { name: super::text(&d.DeviceName), active: active(d) })
}

fn mode(name: &[u16], which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut m = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(PCWSTR(name.as_ptr()), which, &mut m) }.as_bool().then_some(m)
}

/// Tailles proposées par l'écran virtuel : (largeur, hauteur, images par seconde).
pub fn modes(name: &str) -> Vec<(u32, u32, u32)> {
    let n = super::wide(name);
    let mut v: Vec<_> = (0..2000).map_while(|i| mode(&n, ENUM_DISPLAY_SETTINGS_MODE(i))).filter(|m| m.dmBitsPerPel == 32).map(|m| (m.dmPelsWidth, m.dmPelsHeight, m.dmDisplayFrequency)).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// La taille du portable si elle existe, sinon la plus grande de même forme, sinon la plus grande qui tienne dedans.
pub fn choose(modes: &[(u32, u32, u32)], w: u32, h: u32) -> Option<(u32, u32, u32)> {
    // 60 images par seconde : au-delà, le réseau et la carte graphique travailleraient pour rien.
    let hz = modes.iter().map(|m| m.2).min_by_key(|z| z.abs_diff(60))?;
    let all: Vec<_> = modes.iter().copied().filter(|m| m.2 == hz).collect();
    let fits = |m: &&(u32, u32, u32)| m.0 <= w && m.1 <= h;
    let shape = |m: &&(u32, u32, u32)| ((m.0 as f64 / m.1 as f64) / (w as f64 / h as f64) - 1.0).abs() < 0.01;
    let area = |m: &&(u32, u32, u32)| m.0 as u64 * m.1 as u64;
    all.iter()
        .find(|m| (m.0, m.1) == (w, h))
        .or_else(|| all.iter().filter(fits).filter(shape).max_by_key(area))
        .or_else(|| all.iter().filter(fits).max_by_key(area))
        .or_else(|| all.iter().min_by_key(area))
        .copied()
}

/// Bord droit du bureau, et haut de l'écran principal : le nouvel écran se met à droite des autres.
fn right_of_all(but: &str) -> (i32, i32) {
    let edges = devices().into_iter().filter(active).filter(|d| super::text(&d.DeviceName) != but).filter_map(|d| {
        let m = mode(&d.DeviceName, ENUM_CURRENT_SETTINGS)?;
        Some(unsafe { m.Anonymous1.Anonymous2.dmPosition.x } + m.dmPelsWidth as i32)
    });
    (edges.max().unwrap_or(0), 0)
}

fn apply() -> Result<()> {
    match unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) } {
        DISP_CHANGE_SUCCESSFUL => Ok(()),
        e => bail!("Windows refuse de changer les écrans (code {}).", e.0),
    }
}

/// Ajoute l'écran virtuel au bureau. Renvoie sa taille.
pub fn attach(v: &Virtual, w: u32, h: u32, place: Option<(i32, i32)>) -> Result<(u32, u32)> {
    let n = super::wide(&v.name);
    let (w, h, hz) = choose(&modes(&v.name), w, h).ok_or_else(|| anyhow!("L'écran virtuel ne propose aucune taille. Redémarrez l'ordinateur, puis réessayez."))?;
    let (x, y) = place.unwrap_or_else(|| right_of_all(&v.name));
    let mut m = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        dmFields: DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_BITSPERPEL,
        dmPelsWidth: w,
        dmPelsHeight: h,
        dmDisplayFrequency: hz,
        dmBitsPerPel: 32,
        ..Default::default()
    };
    m.Anonymous1.Anonymous2.dmPosition.x = x;
    m.Anonymous1.Anonymous2.dmPosition.y = y;
    match unsafe { ChangeDisplaySettingsExW(PCWSTR(n.as_ptr()), Some(&m), None, CDS_UPDATEREGISTRY | CDS_NORESET, None) } {
        DISP_CHANGE_SUCCESSFUL => apply()?,
        e => bail!("Windows refuse d'ajouter l'écran virtuel (code {}).", e.0),
    }
    Ok((w, h))
}

/// Retire l'écran virtuel du bureau : ses fenêtres reviennent sur les autres écrans. Renvoie sa place, pour la prochaine fois.
pub fn detach() -> Result<Option<(i32, i32)>> {
    let Some(v) = find().filter(|v| v.active) else { return Ok(None) };
    let n = super::wide(&v.name);
    let place = mode(&n, ENUM_CURRENT_SETTINGS).map(|m| unsafe { (m.Anonymous1.Anonymous2.dmPosition.x, m.Anonymous1.Anonymous2.dmPosition.y) });
    // Une taille nulle signifie « débranché » pour Windows.
    let m = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, dmFields: DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT, ..Default::default() };
    match unsafe { ChangeDisplaySettingsExW(PCWSTR(n.as_ptr()), Some(&m), None, CDS_UPDATEREGISTRY | CDS_NORESET, None) } {
        DISP_CHANGE_SUCCESSFUL => apply()?,
        e => bail!("Windows refuse de retirer l'écran virtuel (code {}).", e.0),
    }
    Ok(place)
}

/// Écran virtuel présent sur le bureau. Il en est retiré quand on le lâche, même après une erreur.
pub struct Attached {
    pub name: String,
    /// Appelé avec la place de l'écran au moment du retrait.
    pub on_leave: Option<Box<dyn FnOnce((i32, i32)) + Send>>,
}

impl Drop for Attached {
    fn drop(&mut self) {
        if let (Ok(Some(p)), Some(f)) = (detach(), self.on_leave.take()) {
            f(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_closest_size() {
        let m = [(1280, 720, 60), (1920, 1080, 60), (1920, 1080, 144), (1920, 1200, 60), (2560, 1440, 60), (2560, 1600, 60), (3840, 2160, 60)];
        assert_eq!(choose(&m, 1920, 1080), Some((1920, 1080, 60)));
        assert_eq!(choose(&m, 1920, 1200), Some((1920, 1200, 60)));
        // Taille inconnue : la plus grande de même forme qui tienne dedans.
        assert_eq!(choose(&m, 2880, 1800), Some((2560, 1600, 60)));
        assert_eq!(choose(&m, 1366, 768), Some((1280, 720, 60)));
        assert_eq!(choose(&m, 3000, 2000), Some((2560, 1600, 60)));
        assert_eq!(choose(&m, 800, 600), Some((1280, 720, 60)));
        assert_eq!(choose(&[], 800, 600), None);
    }
}
