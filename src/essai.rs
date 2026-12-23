//! Essai automatique : deux Écho sur la même machine Windows, reliés par un code, avec un vrai écran virtuel.
//!
//!   echo --essai-ecran <secondes>             deuxième écran, dans une petite fenêtre
//!   echo --essai-principal <secondes>         ordinateur principal, qui appelle cette machine
//!
//! ECHO_COUPURE=<s> : le réseau lâche à cette seconde, pendant trois secondes. L'écran virtuel et la fenêtre doivent rester.
//! Le code passe par le fichier ECHO_CODE ; la dernière image de chaque séance est écrite dans le dossier ECHO_PHOTOS.
//! Le deuxième écran s'arrête après ECHO_SEANCES séances.
use crate::app::{Call, Host, Phase, Shared};
use crate::config::Config;
use crate::decouverte::PORT;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn file(name: &str) -> std::path::PathBuf {
    std::env::var_os(name).unwrap_or_else(|| panic!("{name} manque")).into()
}

pub fn run(task: &str, seconds: u64) -> i32 {
    crate::journal::open(file("ECHO_REGLAGES"));
    crate::win::init_process();
    let cut = std::env::var("ECHO_COUPURE").ok().and_then(|s| s.parse().ok()).filter(|_| task != "--essai-ecran");
    if let Some(at) = cut {
        cable(Duration::from_secs(at));
    }
    let shared = Shared::new(Config::load(), Box::new(crate::systeme::Pc { full: false }), if cut.is_some() { PORT + 1 } else { PORT });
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

/// Relais vers le deuxième écran, qui lâche comme un mauvais Wi-Fi.
fn cable(at: Duration) {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT + 1)).expect("relais");
    let (cut, socks) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::<TcpStream>::new())));
    let (c, s) = (cut.clone(), socks.clone());
    std::thread::spawn(move || {
        for a in l.incoming().flatten() {
            if c.load(Ordering::SeqCst) {
                continue;
            }
            let Ok(b) = TcpStream::connect((Ipv4Addr::LOCALHOST, PORT)) else { continue };
            let _ = (a.set_nodelay(true), b.set_nodelay(true));
            let two = |x: &TcpStream| x.try_clone().expect("relais");
            s.lock().unwrap().extend([two(&a), two(&b)]);
            for (mut x, mut y) in [(two(&a), two(&b)), (b, a)] {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut x, &mut y);
                    let _ = y.shutdown(Shutdown::Both);
                });
            }
        }
    });
    std::thread::spawn(move || {
        std::thread::sleep(at);
        cut.store(true, Ordering::SeqCst);
        socks.lock().unwrap().drain(..).for_each(|s| drop(s.shutdown(Shutdown::Both)));
        println!("coupure");
        std::thread::sleep(Duration::from_secs(3));
        println!("pendant la coupure : {:?}", crate::win::display::find());
        cut.store(false, Ordering::SeqCst);
    });
}

fn screen(shared: Arc<Shared>, until: Instant) -> Result<(), String> {
    let host = Host::start(shared.clone()).map_err(|e| format!("{e:#}"))?;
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

fn main(shared: Arc<Shared>, until: Instant) -> Result<(), String> {
    let call = Call::start(shared.clone(), Ipv4Addr::LOCALHOST.into(), std::env::var("ECHO_ID").ok(), "essai".into(), Box::new(|| None), false);
    let (mut live, mut last) = (false, Phase::Idle);
    while Instant::now() < until && !call.done() {
        std::thread::sleep(Duration::from_millis(100));
        let now = shared.phase();
        if now != last {
            println!("{now:?}");
            last = now.clone();
        }
        match now {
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
pub fn keep_photo(photo: anyhow::Result<(u32, u32, Vec<u8>)>) {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let Some(p) = std::env::var_os("ECHO_PHOTOS") else { return };
    let p = std::path::PathBuf::from(p).join(format!("photo{}.bmp", COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    match photo {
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
