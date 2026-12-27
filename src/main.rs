//! Écho : un PC portable comme deuxième écran, sur le réseau de la maison.
#![cfg_attr(all(windows, not(feature = "essai")), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod app;
mod canal;
mod config;
mod decouverte;
#[cfg(all(windows, feature = "essai"))]
mod essai;
mod journal;
mod maj;
mod moteur;
#[cfg_attr(not(windows), allow(dead_code))]
mod ordres;
mod seance;
mod systeme;
mod temps;
mod ui;
mod verre;
#[cfg(windows)]
mod win;

use std::sync::mpsc::channel;
#[cfg(windows)]
use std::time::Duration;

/// Demandes venues de l'icône près de l'horloge, d'un autre Écho ou d'une mise à jour.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Order {
    Open,
    Quit,
    /// Une nouvelle version est prête.
    Update,
}

fn main() {
    #[cfg(windows)]
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if let Some(code) = task(&args) {
        std::process::exit(code);
    }
    journal::open(config::folder());
    #[cfg(windows)]
    let only = {
        win::init_process();
        let quiet = args.iter().any(|a| a == win::depot::QUIET);
        match win::depot::settle() {
            Ok(true) => return,
            Ok(false) => {}
            // Mieux vaut fonctionner depuis les téléchargements que pas du tout.
            Err(e) => journal!("installation impossible : {e:#}"),
        }
        let leaving = args.iter().any(|a| a == win::depot::AFTER);
        let Some(o) = win::zone::only(quiet, Duration::from_secs(if leaving { 15 } else { 0 })) else { return };
        o
    };
    journal!("Écho {} ouvert sur {}", env!("CARGO_PKG_VERSION"), config::pc_name());
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut settings = config::Config::load();
    // Une version prise pendant la dernière séance passe devant, avant que tout commence.
    #[cfg(windows)]
    match maj::place(&mut settings) {
        Ok(true) => {
            drop(only);
            return again(!args.iter().any(|a| a == win::depot::QUIET));
        }
        Ok(false) => {}
        Err(e) => journal!("mise à jour : {e:#}"),
    }
    systeme::tidy();
    let shared = app::Shared::new(settings, systeme::machine(), decouverte::PORT);
    let engine = moteur::Engine::start(shared.clone(), systeme::ready());
    let (_tell, orders) = channel::<Order>();

    #[cfg(windows)]
    let (zone, last, seen) = {
        maj::tidy();
        maj::start(engine.clone(), _tell.clone());
        let zone = win::zone::Zone::start(engine.clone(), _tell).map_err(|e| journal!("icône près de l'horloge : {e:#}")).ok();
        let mut open = !args.iter().any(|a| a == win::depot::QUIET);
        loop {
            let left = if open { ui::run(engine.clone(), &orders) } else { None };
            if let Some(o) = left {
                break (zone, o, open);
            }
            let Some(z) = &zone else { break (zone, Order::Quit, open) };
            if open {
                let mut c = shared.config.lock();
                if !std::mem::replace(&mut c.told, true) {
                    c.save();
                    z.tell();
                }
            }
            match orders.recv() {
                Ok(Order::Open) => open = true,
                Ok(o) => break (zone, o, false),
                Err(_) => break (zone, Order::Quit, false),
            }
        }
    };
    #[cfg(not(windows))]
    ui::run(engine.clone(), &orders);
    engine.close();
    journal!("Écho fermé");
    #[cfg(windows)]
    {
        drop((zone, only));
        // En quittant aussi, une version prête prend sa place : elle servira la prochaine fois.
        if let Err(e) = maj::place(&mut shared.config.lock()) {
            journal!("mise à jour : {e:#}");
        }
        // Même ratée, une mise à jour ne laisse pas ce PC sans Écho.
        if last == Order::Update {
            again(seen);
        }
    }
}

/// Relance l'Écho installé, qui attendra que celui-ci ait fini de partir.
#[cfg(windows)]
fn again(seen: bool) {
    let args: &[&str] = if seen { &[win::depot::AFTER] } else { &[win::depot::AFTER, win::depot::QUIET] };
    if let Err(e) = win::depot::launch(args) {
        journal!("{e:#}");
    }
}

/// Tâches lancées sans fenêtre. Renvoie le code de sortie, ou `None` pour un lancement ordinaire.
#[cfg(windows)]
fn task(args: &[String]) -> Option<i32> {
    let first = args.first().map(String::as_str).unwrap_or("");
    match first {
        "--installer-pilote" | "--retirer-pilote" => Some(win::pilote::run(first)),
        "--desinstaller" => Some(match win::depot::remove() {
            Ok(()) => {
                if !args.iter().any(|a| a == win::depot::QUIET) {
                    win::zone::say("Écho a été retiré de ce PC.");
                }
                0
            }
            Err(e) => {
                win::zone::say(&format!("Écho n'a pas pu être retiré.\n\n{e:#}"));
                1
            }
        }),
        #[cfg(feature = "essai")]
        _ if first.starts_with("--essai-") => Some(essai::run(first, args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20))),
        _ => None,
    }
}
