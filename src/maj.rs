//! Mises à jour : un petit fichier en ligne annonce la dernière version d'Écho. Elle est téléchargée, vérifiée,
//! puis mise en place quand Écho ne sert pas. Rien n'est envoyé : ni nom, ni adresse, ni réglage.
use anyhow::{bail, Context, Result};
use parking_lot::Mutex;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const FEED: &str = "https://github.com/hidzaoihgfr/echo/releases/latest/download/version.json";
/// Pages d'Écho. Le projet s'est appelé « echo-ecran » : la version 0.2.0 ne connaît que cette adresse, que GitHub redirige.
const PAGES: [&str; 2] = ["https://github.com/hidzaoihgfr/echo/releases/download/", "https://github.com/hidzaoihgfr/echo-ecran/releases/download/"];

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Latest {
    pub version: String,
    url: String,
    sha256: String,
}

/// Version téléchargée et vérifiée, prête à être mise en place.
static READY: Mutex<Option<String>> = Mutex::new(None);
pub fn ready() -> Option<String> {
    READY.lock().clone()
}

/// Nouveautés d'une version, une par ligne. Écrites dans NOUVEAUTES.md.
pub fn news(version: &str) -> Vec<&'static str> {
    include_str!("../NOUVEAUTES.md").split("\n## ").find(|p| p.starts_with(&format!("{version} | "))).map(|p| p.lines().filter_map(|l| l.strip_prefix("- ")).collect()).unwrap_or_default()
}

/// « 1.10.0 » est plus récente que « 1.9.2 ».
pub fn newer(a: &str, b: &str) -> bool {
    let n = |s: &str| s.split('.').map(|x| x.trim().parse::<u32>().unwrap_or(0)).chain([0, 0, 0]).take(3).collect::<Vec<_>>();
    n(a) > n(b)
}

/// Lit l'annonce. `None` : rien de plus récent.
fn read(feed: &[u8], mine: &str) -> Result<Option<Latest>> {
    let l: Latest = serde_json::from_slice(feed).context("annonce illisible")?;
    if !newer(&l.version, mine) {
        return Ok(None);
    }
    // Seulement depuis les pages d'Écho : une annonce trafiquée ne peut pas envoyer ailleurs.
    if !PAGES.iter().any(|p| l.url.starts_with(p)) || l.sha256.len() != 64 {
        bail!("annonce inattendue : {}", l.url);
    }
    Ok(Some(l))
}

fn check(data: &[u8], l: &Latest) -> Result<()> {
    if hex::encode(Sha256::digest(data)) != l.sha256.to_lowercase() {
        bail!("le fichier reçu n'est pas celui annoncé");
    }
    if !data.starts_with(b"MZ") {
        bail!("le fichier reçu n'est pas un programme");
    }
    Ok(())
}

#[cfg(windows)]
pub use self::real::*;

#[cfg(windows)]
mod real {
    use super::*;
    use crate::app::Phase;
    use crate::config::Config;
    use crate::moteur::Engine;
    use crate::win::depot;
    use crate::win::wide;
    use crate::Order;
    use std::path::PathBuf;
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use std::time::Duration;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Networking::WinHttp::*;

    const FIRST: Duration = Duration::from_secs(20);
    const EVERY: Duration = Duration::from_secs(3 * 3600);
    /// Écho pèse une quinzaine de mégaoctets.
    const MOST: usize = 80 << 20;

    struct Handle(*mut core::ffi::c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
    fn open(h: *mut core::ffi::c_void) -> Result<Handle> {
        if h.is_null() {
            return Err(windows::core::Error::from_thread()).context("internet est injoignable");
        }
        Ok(Handle(h))
    }

    /// Lit une adresse en « https ».
    pub fn get(url: &str) -> Result<Vec<u8>> {
        let (host, path) = url.strip_prefix("https://").and_then(|u| u.split_once('/')).context("adresse inattendue")?;
        let (host, path) = (wide(host), wide(&format!("/{path}")));
        unsafe {
            let s = open(WinHttpOpen(w!("Echo"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            WinHttpSetTimeouts(s.0, 10_000, 10_000, 15_000, 30_000)?;
            let c = open(WinHttpConnect(s.0, PCWSTR(host.as_ptr()), 443, 0))?;
            let r = open(WinHttpOpenRequest(c.0, w!("GET"), PCWSTR(path.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE))?;
            WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
            let (mut code, mut n) = (0u32, 4u32);
            WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut code as *mut _ as *mut _), &mut n, std::ptr::null_mut())?;
            if code != 200 {
                bail!("réponse {code}");
            }
            let mut out = vec![];
            let mut b = vec![0u8; 64 * 1024];
            loop {
                let mut got = 0u32;
                WinHttpReadData(r.0, b.as_mut_ptr() as *mut _, b.len() as u32, &mut got)?;
                if got == 0 {
                    return Ok(out);
                }
                out.extend_from_slice(&b[..got as usize]);
                if out.len() > MOST {
                    bail!("fichier trop gros");
                }
            }
        }
    }

    fn waiting() -> Result<PathBuf> {
        Ok(depot::home()?.join("Echo.nouveau.exe"))
    }

    /// Essais : l'annonce et le programme viennent d'un dossier.
    #[cfg(feature = "essai")]
    fn fetch(url: &str) -> Result<Vec<u8>> {
        match std::env::var_os("ECHO_ANNONCE") {
            Some(d) => Ok(std::fs::read(PathBuf::from(d).join(url.rsplit('/').next().unwrap_or("")))?),
            None => get(url),
        }
    }
    #[cfg(not(feature = "essai"))]
    use self::get as fetch;

    /// Cherche une version plus récente, la télécharge et la vérifie.
    fn look(engine: &Engine) -> Result<Option<String>> {
        let Some(l) = read(&fetch(FEED)?, depot::version())? else { return Ok(None) };
        if READY.lock().as_ref() == Some(&l.version) || !engine.shared.config.lock().wants(&l.version) {
            return Ok(None);
        }
        let data = fetch(&l.url)?;
        check(&data, &l)?;
        depot::write(&waiting()?, &data)?;
        {
            let mut c = engine.shared.config.lock();
            c.waiting = Some((l.version.clone(), l.sha256.to_lowercase()));
            c.save();
        }
        *READY.lock() = Some(l.version.clone());
        Ok(Some(l.version))
    }

    /// Surveille les nouvelles versions, et prévient quand le moment est bon : aucune séance, aucune fenêtre ouverte.
    pub fn start(engine: Arc<Engine>, tell: Sender<Order>) {
        if !depot::is_home() {
            return;
        }
        std::thread::spawn(move || {
            std::thread::sleep(FIRST);
            let mut told = false;
            loop {
                match look(&engine) {
                    Ok(Some(v)) => crate::journal!("version {v} téléchargée et vérifiée"),
                    Ok(None) => {}
                    // Une fois suffit : hors ligne, le journal se remplirait.
                    Err(e) if !std::mem::replace(&mut told, true) => crate::journal!("mises à jour : {e:#}"),
                    Err(_) => {}
                }
                let mut left = EVERY;
                while !left.is_zero() {
                    std::thread::sleep(Duration::from_secs(20));
                    left = left.saturating_sub(Duration::from_secs(20));
                    if ready().is_some() && engine.shared.phase() == Phase::Idle && !crate::ui::is_open() {
                        let _ = tell.send(Order::Update);
                        break;
                    }
                }
            }
        });
    }

    /// Met en place la version qui attend, s'il y en a une. Fait quand Écho ne sert pas, quand il se ferme, et au lancement :
    /// un PC toujours connecté, puis éteint, n'offre pas d'autre moment.
    pub fn place(c: &mut Config) -> Result<bool> {
        if !depot::is_home() {
            return Ok(false);
        }
        let Some((v, sum)) = c.waiting.take() else { return Ok(false) };
        let r = swap(&v, &sum).with_context(|| format!("version {v}"));
        c.tried(v, r.is_ok());
        r.map(|_| true)
    }

    /// Windows permet de renommer un programme ouvert, pas de l'écraser.
    fn swap(version: &str, sum: &str) -> Result<()> {
        let (exe, new, old) = (depot::exe()?, waiting()?, depot::home()?.join("Echo.ancien.exe"));
        if !newer(version, depot::version()) {
            bail!("celle-ci est aussi récente");
        }
        if hex::encode(Sha256::digest(std::fs::read(&new).context("elle n'est plus là")?)) != sum {
            bail!("son fichier a changé depuis sa vérification");
        }
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&exe, &old).context("l'ancienne version n'a pas pu être mise de côté")?;
        if let Err(e) = std::fs::rename(&new, &exe) {
            let _ = std::fs::rename(&old, &exe);
            return Err(e).context("la nouvelle version n'a pas pu être mise en place");
        }
        Ok(())
    }

    /// Au lancement : efface ce que la mise à jour a laissé.
    pub fn tidy() {
        let (Ok(new), Ok(h)) = (waiting(), depot::home()) else { return };
        let _ = std::fs::remove_file(new);
        let old = h.join("Echo.ancien.exe");
        // L'ancien programme finit peut-être de se fermer.
        std::thread::spawn(move || {
            for _ in 0..30 {
                if !old.exists() || std::fs::remove_file(&old).is_ok() {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reads_the_web() {
            // Une page qui existe, avec une redirection ; une autre qui n'existe pas.
            let b = get("https://github.com/hidzaoihgfr/pulse/releases/latest/download/latest.json").unwrap();
            assert!(serde_json::from_slice::<serde_json::Value>(&b).unwrap()["version"].is_string());
            assert!(get("https://github.com/hidzaoihgfr/pulse/releases/latest/download/rien.json").unwrap_err().to_string().contains("404"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(newer("0.10.0", "0.9.2") && newer("1.0", "0.9.9") && !newer("0.2.0", "0.2.0") && !newer("", "0.1.0") && !newer("0.1.9", "0.2.0"));
    }

    #[test]
    fn trusts_only_its_own_page() {
        let sum = hex::encode(Sha256::digest(b"MZ programme"));
        let feed = |v: &str, url: &str| format!(r#"{{"version":"{v}","url":"{url}","sha256":"{sum}"}}"#).into_bytes();
        let ours = "https://github.com/hidzaoihgfr/echo-ecran/releases/download/v0.3.0/Echo.exe";
        assert_eq!(read(&feed("0.2.0", ours), "0.2.0").unwrap(), None);
        let l = read(&feed("0.3.0", ours), "0.2.0").unwrap().unwrap();
        assert!(check(b"MZ programme", &l).is_ok() && check(b"MZ autre", &l).is_err());
        assert!(read(&feed("0.3.0", "https://github.com/hidzaoihgfr/echo/releases/download/v0.3.0/Echo.exe"), "0.2.0").is_ok());
        for bad in ["http://github.com/hidzaoihgfr/echo/releases/download/v0.3.0/Echo.exe", "https://exemple.fr/Echo.exe"] {
            assert!(read(&feed("0.3.0", bad), "0.2.0").is_err());
        }
        assert!(read(b"<html>", "0.2.0").is_err());
    }

    /// Chaque version explique ce qu'elle change.
    #[test]
    fn tells_what_is_new() {
        assert!(!news(env!("CARGO_PKG_VERSION")).is_empty());
    }
}
