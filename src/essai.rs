//! Essai automatique : deux Écho sur la même machine Windows, reliés par un code, avec un vrai écran virtuel.
//!
//!   echo --essai-ecran <secondes>             deuxième écran, dans une petite fenêtre
//!   echo --essai-principal <secondes>         ordinateur principal, qui appelle cette machine
//!
//! Le code passe par le fichier ECHO_CODE ; la dernière image de chaque séance est écrite dans le dossier ECHO_PHOTOS.
//! Le deuxième écran s'arrête après ECHO_SEANCES séances.
use crate::app::{Call, Host, Phase, Shared};
use crate::config::Config;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

fn file(name: &str) -> std::path::PathBuf {
    std::env::var_os(name).unwrap_or_else(|| panic!("{name} manque")).into()
}

pub fn run(task: &str, seconds: u64) -> i32 {
    crate::journal::open(file("ECHO_REGLAGES"));
    crate::win::init_process();
    let shared = Shared::new(Config::load());
    let until = Instant::now() + Duration::from_secs(seconds);
    let r = if task == "--essai-ecran" { screen(shared, until) } else { main(shared, until) };
    match r {
        Ok(()) => 0,
        Err(e) => {
            println!("ÉCHEC | {e}");
            1
        }
    }
}

fn screen(shared: std::sync::Arc<Shared>, until: Instant) -> Result<(), String> {
    let want = crate::seance::Screen { w: 1920, h: 1080 };
    let host = Host::start(shared.clone(), want, false).map_err(|e| format!("{e:#}"))?;
    println!("en attente");
    let wanted: u32 = std::env::var("ECHO_SEANCES").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let (mut done, mut live, mut last) = (0, false, Default::default());
    let mut told = String::new();
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
        match shared.phase() {
            Phase::Showing(_, code) if code != told => {
                std::fs::write(file("ECHO_CODE"), &code).map_err(|e| e.to_string())?;
                told = code;
            }
            Phase::Live(_) => {
                live = true;
                let s = shared.stats.lock().clone();
                if s != last && s.w > 0 {
                    println!("MESURE | {}", serde_json::to_string(&s).unwrap_or_default());
                    last = s;
                }
            }
            Phase::Idle if live => {
                (live, done) = (false, done + 1);
                println!("séance {done} terminée : {}", shared.note.lock().take().unwrap_or_else(|| "sans problème".into()));
                if done == wanted {
                    break;
                }
            }
            _ => {}
        }
    }
    drop(host);
    std::thread::sleep(Duration::from_millis(1500));
    if done == wanted { Ok(()) } else { Err(format!("{done} séance(s) sur {wanted}. {}", shared.note.lock().clone().unwrap_or_default())) }
}

fn main(shared: std::sync::Arc<Shared>, until: Instant) -> Result<(), String> {
    let call = Call::start(shared.clone(), Ipv4Addr::LOCALHOST.into(), std::env::var("ECHO_ID").ok(), "essai".into());
    let mut live = false;
    while Instant::now() < until && !call.done() {
        std::thread::sleep(Duration::from_millis(100));
        match shared.phase() {
            Phase::Typing(_) => {
                if let Ok(c) = std::fs::read_to_string(file("ECHO_CODE")) {
                    let _ = std::fs::remove_file(file("ECHO_CODE"));
                    println!("code tapé");
                    call.code(crate::canal::tidy_code(&c));
                }
            }
            Phase::Live(_) => live = true,
            _ => {}
        }
    }
    drop(call);
    let left = crate::win::display::find();
    println!("écran virtuel après la séance : {left:?}");
    match shared.note.lock().clone() {
        Some(n) => Err(n),
        None if !live => Err("aucune séance".into()),
        None if left.map(|v| v.active).unwrap_or(false) => Err("l'écran virtuel est resté allumé".into()),
        None => Ok(()),
    }
}

/// Écrit l'image affichée dans un fichier BMP, lisible partout sans bibliothèque.
pub fn keep_photo(view: &crate::win::view::Window) {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let Some(p) = std::env::var_os("ECHO_PHOTOS") else { return };
    let p = std::path::PathBuf::from(p).join(format!("photo{}.bmp", COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    match view.photo() {
        Ok((w, h, px)) => {
            let mut b = Vec::with_capacity(54 + px.len());
            b.extend_from_slice(b"BM");
            b.extend_from_slice(&(54 + px.len() as u32).to_le_bytes());
            b.extend_from_slice(&[0; 4]);
            b.extend_from_slice(&54u32.to_le_bytes());
            b.extend_from_slice(&40u32.to_le_bytes());
            b.extend_from_slice(&(w as i32).to_le_bytes());
            // Hauteur négative : première ligne en haut.
            b.extend_from_slice(&(-(h as i32)).to_le_bytes());
            b.extend_from_slice(&[1, 0, 32, 0]);
            b.extend_from_slice(&[0; 24]);
            b.extend_from_slice(&px);
            let _ = std::fs::write(p, b);
            println!("photo : {w} × {h}");
        }
        Err(e) => println!("ÉCHEC | photo : {e:#}"),
    }
}
