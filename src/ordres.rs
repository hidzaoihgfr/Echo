//! Les ordres reçus de Pulse : « connecte le deuxième écran », dit à Jarvis. Un petit message de Windows, sans réseau.
use crate::config::Role;
use crate::moteur::Engine;
use std::sync::atomic::Ordering;

/// Signature des ordres, la même dans Pulse.
pub const MARK: usize = 0x4A52_5631;
pub const DONE: isize = 1;
pub const UNKNOWN: isize = 2;
pub const UNABLE: isize = 3;

/// Exécute un ordre et dit ce qu'il en est.
pub fn obey(e: &Engine, order: &str) -> isize {
    let role = e.shared.config.lock().role;
    let busy = e.is_calling() || e.shared.phase() != crate::app::Phase::Idle;
    match order.lines().next().unwrap_or("").trim() {
        "la" => DONE,
        "arreter" => {
            e.disconnect();
            DONE
        }
        "connecter" if role == Some(Role::Screen) => {
            // Le portable se remet à attendre ; c'est l'ordinateur principal qui l'appelle.
            e.shared.open.store(true, Ordering::Relaxed);
            e.awake();
            DONE
        }
        "connecter" if busy => DONE,
        "connecter" if role == Some(Role::Main) => {
            let known = e.found().into_iter().find(|f| e.shared.config.lock().knows(&f.card.id));
            match known {
                Some(f) => {
                    e.connect(f.ip, Some(f.card.id), f.card.name);
                    DONE
                }
                None => UNABLE,
            }
        }
        "connecter" => UNABLE,
        _ => UNKNOWN,
    }
}
