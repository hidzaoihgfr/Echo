//! Réglages gardés sur ce PC. Les secrets de liaison y sont protégés par Windows : seul ce compte peut les relire.
use crate::canal::{random, Peer, Secret};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Ordinateur principal : il gagne un écran.
    Main,
    /// Deuxième écran.
    Screen,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Known {
    id: String,
    name: String,
    secret: String,
    /// Dernière adresse connue.
    #[serde(default)]
    ip: Option<IpAddr>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Config {
    pub id: String,
    pub role: Option<Role>,
    known: Vec<Known>,
    /// Place de l'écran virtuel à côté des autres, si l'utilisateur l'a déplacé.
    pub place: Option<(i32, i32)>,
    /// Ne jamais se connecter sans un clic.
    pub manual: bool,
    /// L'utilisateur sait qu'Écho reste ouvert près de l'horloge.
    pub told: bool,
    /// Dernière version dont les nouveautés ont été lues.
    pub news: String,
    /// Version téléchargée qui attend sa mise en place, et son empreinte.
    pub waiting: Option<(String, String)>,
    /// Dernière version mise en place toute seule : jamais deux fois la même, même si elle s'annonce mal.
    updated: String,
    /// Mise en place ratée : version, et nombre d'essais.
    failed: (String, u8),
    #[serde(skip)]
    path: PathBuf,
}

/// Nom de ce PC sur le réseau.
pub fn pc_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"].iter().find_map(|k| std::env::var(k).ok()).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "Ce PC".into())
}

pub fn folder() -> PathBuf {
    // Essais : deux Écho sur la même machine, chacun ses réglages.
    #[cfg(any(test, feature = "essai"))]
    if let Some(d) = std::env::var_os("ECHO_REGLAGES") {
        return d.into();
    }
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
    base.join("Echo")
}

/// Au démarrage de Windows, un antivirus peut tenir le fichier un instant : le croire absent ferait oublier l'autre PC.
fn read(path: &std::path::Path) -> Option<Vec<u8>> {
    for _ in 0..30 {
        match std::fs::read(path) {
            Ok(b) => return Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
    None
}

impl Config {
    pub fn load() -> Config {
        Self::from(folder().join("reglages.json"))
    }

    pub fn from(path: PathBuf) -> Config {
        let mut c: Config = read(&path).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        c.path = path;
        if c.id.len() != 32 {
            // Première ouverture : rien n'est nouveau pour quelqu'un qui découvre Écho.
            (c.id, c.news) = (hex::encode(random::<16>()), env!("CARGO_PKG_VERSION").into());
            c.save();
        }
        c
    }

    pub fn save(&self) {
        if let Some(d) = self.path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // Écrit à côté puis remplace : une coupure de courant ne laisse pas un fichier à moitié écrit.
        let tmp = self.path.with_extension("tmp");
        if serde_json::to_vec_pretty(self).ok().and_then(|b| std::fs::write(&tmp, b).ok()).is_some() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    /// Cette version mérite-t-elle un essai ? Jamais une fois en place, et trois échecs au plus.
    pub fn wants(&self, version: &str) -> bool {
        self.updated != version && !(self.failed.0 == version && self.failed.1 >= 3)
    }

    /// Résultat d'une mise en place.
    pub fn tried(&mut self, version: String, ok: bool) {
        if ok {
            self.updated = version;
        } else if self.failed.0 == version {
            self.failed.1 += 1;
        } else {
            self.failed = (version, 1);
        }
        self.save();
    }

    pub fn me(&self) -> Peer {
        Peer { id: self.id.clone(), name: pc_name() }
    }

    pub fn secret(&self, id: &str) -> Option<Secret> {
        let k = self.known.iter().find(|k| k.id == id)?;
        protect::open(&hex::decode(&k.secret).ok()?)?.try_into().ok()
    }

    /// Une première liaison a déjà eu lieu.
    pub fn paired(&self) -> bool {
        !self.known.is_empty()
    }

    pub fn knows(&self, id: &str) -> bool {
        self.known.iter().any(|k| k.id == id)
    }

    /// PC connu joint la dernière fois à cette adresse.
    pub fn at(&self, ip: IpAddr) -> Option<String> {
        self.known.iter().rev().find(|k| k.ip == Some(ip)).map(|k| k.id.clone())
    }

    pub fn remember(&mut self, peer: &Peer, secret: &Secret, ip: Option<IpAddr>) {
        self.known.retain(|k| k.id != peer.id);
        if let Some(s) = protect::seal(secret) {
            self.known.push(Known { id: peer.id.clone(), name: peer.name.clone(), secret: hex::encode(s), ip });
        }
        self.save();
    }

    pub fn forget(&mut self, id: &str) {
        self.known.retain(|k| k.id != id);
        self.save();
    }
}

#[cfg(windows)]
mod protect {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

    fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 }
    }
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        v
    }
    pub fn seal(b: &[u8]) -> Option<Vec<u8>> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(&blob(b), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            Some(take(out))
        }
    }
    pub fn open(b: &[u8]) -> Option<Vec<u8>> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&blob(b), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            Some(take(out))
        }
    }
}

/// Machine de développement : aucune protection, aucun vrai secret.
#[cfg(not(windows))]
mod protect {
    pub fn seal(b: &[u8]) -> Option<Vec<u8>> {
        Some(b.to_vec())
    }
    pub fn open(b: &[u8]) -> Option<Vec<u8>> {
        Some(b.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_up_on_a_bad_update() {
        let path = std::env::temp_dir().join(format!("echo-{}", hex::encode(random::<8>()))).join("r.json");
        let mut c = Config::from(path.clone());
        assert!(c.wants("0.3.0"));
        c.tried("0.3.0".into(), false);
        c.tried("0.3.0".into(), false);
        assert!(c.wants("0.3.0"));
        c.tried("0.3.0".into(), false);
        assert!(!c.wants("0.3.0") && c.wants("0.3.1"));
        c.tried("0.3.1".into(), true);
        assert!(!Config::from(path.clone()).wants("0.3.1"));
        // Réglages de la première version : rien n'est perdu.
        std::fs::write(&path, r#"{"id":"0123456789abcdef0123456789abcdef","role":"screen","known":[{"id":"b","name":"Fixe","secret":"00","ip":null}],"place":null}"#).unwrap();
        let old = Config::from(path.clone());
        assert!(old.role == Some(Role::Screen) && old.knows("b") && old.news.is_empty() && !old.manual && old.wants("0.2.0"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn remembers_a_pc() {
        let dir = std::env::temp_dir().join(format!("echo-{}", hex::encode(random::<8>())));
        let path = dir.join("r.json");
        let mut c = Config::from(path.clone());
        let p = Peer { id: "b".into(), name: "Portable".into() };
        let ip: IpAddr = "192.168.1.20".parse().unwrap();
        c.remember(&p, &[7; 32], Some(ip));
        c.role = Some(Role::Main);
        c.save();
        let mut d = Config::from(path);
        assert_eq!((d.id.clone(), d.role, d.secret("b"), d.secret("c")), (c.id, Some(Role::Main), Some([7; 32]), None));
        assert_eq!((d.at(ip).as_deref(), d.at("10.0.0.1".parse().unwrap())), (Some("b"), None));
        d.forget("b");
        assert!(d.secret("b").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
