//! Journal d'Écho : quelques lignes par séance, sur ce PC seulement. Il sert à comprendre un essai qui se passe mal.
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

static FILE: OnceLock<PathBuf> = OnceLock::new();

pub fn open(folder: PathBuf) {
    let _ = std::fs::create_dir_all(&folder);
    let f = folder.join("journal.txt");
    let _ = FILE.set(f);
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        line(&format!("ARRÊT INATTENDU {i}"));
        before(i);
    }));
}

pub fn path() -> Option<PathBuf> {
    FILE.get().cloned()
}

pub fn line(s: &str) {
    eprintln!("{s}");
    let Some(p) = FILE.get() else { return };
    // Écho tourne des semaines : au-delà de 300 Ko, le journal repart de zéro et l'ancien reste à côté.
    if std::fs::metadata(p).map(|m| m.len() > 300_000).unwrap_or(false) {
        let _ = std::fs::rename(p, p.with_file_name("journal-ancien.txt"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {s}", clock());
    }
}

/// Date et heure universelles, sans bibliothèque de plus.
fn clock() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, t) = ((s / 86_400) as i64, s % 86_400);
    // Calendrier grégorien (algorithme de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y}-{m:02}-{d:02} {:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
}

#[macro_export]
macro_rules! journal {
    ($($a:tt)*) => { $crate::journal::line(&format!($($a)*)) };
}
