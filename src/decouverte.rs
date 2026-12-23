//! Les deux PC se trouvent tout seuls : l'ordinateur principal appelle sur le réseau, les deuxièmes écrans répondent.
//! Dans ce sens, seul le portable a besoin d'une autorisation du pare-feu de Windows.
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PORT: u16 = 47800;
const CALL: &[u8] = b"echo?1";
const EVERY: Duration = Duration::from_secs(1);
/// Sans nouvelles depuis ce délai, un PC disparaît de la liste.
const GONE: Duration = Duration::from_secs(5);

/// Ce qu'un deuxième écran dit de lui.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Card {
    pub id: String,
    pub name: String,
    pub w: u32,
    pub h: u32,
    /// Accepte qu'on se connecte sans rien lui demander. Faux après « Échap », jusqu'à ce que l'utilisateur reprenne.
    #[serde(default = "yes")]
    pub open: bool,
    /// Change à chaque ouverture d'Écho et à chaque réveil : même parti une seconde, il est « revenu ».
    #[serde(default)]
    pub turn: u32,
}

/// La première version d'Écho ne le disait pas.
fn yes() -> bool {
    true
}

/// S'arrête quand on le lâche.
pub struct Running(Arc<AtomicBool>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Répond aux appels, tant que la valeur renvoyée existe.
pub fn answer(card: impl Fn() -> Card + Send + 'static, port: u16) -> std::io::Result<Running> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))?;
    s.set_read_timeout(Some(Duration::from_millis(400)))?;
    let stop = Arc::new(AtomicBool::new(false));
    let end = stop.clone();
    std::thread::spawn(move || {
        let mut b = [0u8; 64];
        while !end.load(Ordering::Relaxed) {
            match s.recv_from(&mut b) {
                Ok((n, from)) if &b[..n] == CALL => {
                    let _ = s.send_to(&serde_json::to_vec(&card()).unwrap_or_default(), from);
                }
                // Windows signale ainsi qu'une réponse précédente n'a trouvé personne.
                Err(e) if !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => std::thread::sleep(Duration::from_millis(50)),
                _ => {}
            }
        }
    });
    Ok(Running(stop))
}

#[derive(Clone, Debug)]
pub struct Found {
    pub card: Card,
    pub ip: IpAddr,
    seen: Instant,
}

/// Recherche en cours : la liste se met à jour toute seule.
pub struct Search {
    list: Arc<Mutex<Vec<Found>>>,
    _run: Running,
}

/// Adresses de diffusion de chaque carte réseau : le PC peut en avoir plusieurs (câble, Wi-Fi, VPN…).
fn everywhere() -> Vec<Ipv4Addr> {
    let mut all = vec![Ipv4Addr::BROADCAST, Ipv4Addr::LOCALHOST];
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        if let if_addrs::IfAddr::V4(a) = i.addr {
            let b = Ipv4Addr::from(u32::from(a.ip) | !u32::from(a.netmask));
            if !a.ip.is_loopback() && !all.contains(&b) {
                all.push(b);
            }
        }
    }
    all
}

impl Search {
    pub fn start(port: u16) -> std::io::Result<Search> {
        let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        s.set_broadcast(true)?;
        s.set_read_timeout(Some(Duration::from_millis(200)))?;
        let (stop, list) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::<Found>::new())));
        let (end, found) = (stop.clone(), list.clone());
        std::thread::spawn(move || {
            let mut b = [0u8; 1024];
            let mut called: Option<Instant> = None;
            while !end.load(Ordering::Relaxed) {
                if called.map(|t| t.elapsed() >= EVERY).unwrap_or(true) {
                    called = Some(Instant::now());
                    for to in everywhere() {
                        let _ = s.send_to(CALL, SocketAddr::from((to, port)));
                    }
                    found.lock().retain(|f| f.seen.elapsed() < GONE);
                }
                let (n, from) = match s.recv_from(&mut b) {
                    Ok(x) => x,
                    // Une erreur qui dure (réseau coupé) ne doit pas faire tourner cette boucle à vide.
                    Err(e) if !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    Err(_) => continue,
                };
                let Ok(card) = serde_json::from_slice::<Card>(&b[..n]) else { continue };
                let mut l = found.lock();
                let new = Found { card, ip: from.ip(), seen: Instant::now() };
                match l.iter_mut().find(|f| f.card.id == new.card.id) {
                    // Joint par deux chemins : on garde la première adresse, sauf si elle ne répond plus.
                    Some(old) if old.ip != new.ip && old.seen.elapsed() < EVERY * 2 => {}
                    Some(old) => *old = new,
                    None => l.push(new),
                }
            }
        });
        Ok(Search { list, _run: Running(stop) })
    }

    pub fn found(&self) -> Vec<Found> {
        let mut l = self.list.lock().clone();
        l.sort_by(|a, b| a.card.name.cmp(&b.card.name));
        l
    }
}

/// Adresses de ce PC sur le réseau, à taper sur l'autre s'il ne le trouve pas.
pub fn my_addresses() -> Vec<Ipv4Addr> {
    let mut v: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) if !a.ip.is_loopback() && !a.ip.is_link_local() => Some(a.ip),
            _ => None,
        })
        .collect();
    // Les box donnent presque toujours une adresse en 192.168 : elle passe avant celles des réseaux virtuels.
    v.sort_by_key(|a| (a.octets()[0] != 192, a.octets()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_other_pc() {
        let card = Card { id: "b".into(), name: "Portable".into(), w: 1920, h: 1080, open: true, turn: 3 };
        let port = 47923;
        let c = card.clone();
        let run = answer(move || c.clone(), port).unwrap();
        let s = Search::start(port).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while s.found().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(s.found().into_iter().map(|f| f.card).collect::<Vec<_>>(), [card]);
        drop(run);
        // Réponse de la première version.
        let old = serde_json::from_str::<Card>(r#"{"id":"b","name":"P","w":1,"h":1}"#).unwrap();
        assert!(old.open && old.turn == 0);
    }
}
