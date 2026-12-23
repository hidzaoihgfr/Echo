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
mod seance;
mod temps;
mod ui;
#[cfg(windows)]
mod win;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _task = args.first().map(String::as_str).unwrap_or("");
    #[cfg(windows)]
    if matches!(_task, "--installer-pilote" | "--retirer-pilote") {
        std::process::exit(win::pilote::run(_task));
    }
    #[cfg(all(windows, feature = "essai"))]
    if _task.starts_with("--essai-") {
        std::process::exit(essai::run(_task, args.get(1).and_then(|s| s.parse().ok()).unwrap_or(20)));
    }
    #[cfg(windows)]
    {
        win::init_process();
        win::watch_shutdown();
    }
    ui::run();
}
