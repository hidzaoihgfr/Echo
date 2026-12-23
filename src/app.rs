//! Le déroulé côté utilisateur : attendre une liaison ou en lancer une, montrer ou taper le code, suivre la séance.
//! Une coupure du réseau ne termine pas la séance : l'écran virtuel et la fenêtre restent en place un moment.
use crate::canal::{self, Link, Peer, Refusal};
use crate::config::Config;
use crate::decouverte::{self, Card};
use crate::seance::{self, explain, is_cut, End, Kept, Screen, Source, Stats, Stop, View};
use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Temps laissé au réseau pour revenir, avant de rendre l'écran virtuel et la fenêtre.
#[cfg(not(test))]
const PATIENCE: Duration = Duration::from_secs(25);
#[cfg(test)]
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    /// Ordinateur principal : l'autre PC est appelé.
    Calling(String),
    /// Ordinateur principal : le code affiché par l'autre PC est à taper.
    Typing(String),
    /// Deuxième écran : code à montrer, et nom de l'ordinateur qui appelle.
    Showing(String, String),
    Live(String),
    /// Liaison coupée : elle peut encore revenir.
    Back(String),
}

/// Ce qui touche au matériel. Des faux le remplacent dans les essais.
pub trait Machine: Send + Sync {
    /// Taille de l'écran de ce PC.
    fn screen(&self) -> Screen;
    /// À garder pendant toute une séance (Wi-Fi régulier…).
    fn enter(&self) -> Result<Box<dyn std::any::Any>>;
    fn view(&self, title: &str) -> Result<Box<dyn View>>;
    /// Écran virtuel. `left` reçoit sa place au moment du retrait.
    fn source(&self, want: Screen, place: Option<(i32, i32)>, left: Box<dyn FnOnce((i32, i32)) + Send>) -> Result<Box<dyn Source>>;
}

/// État partagé entre les tâches et l'interface.
pub struct Shared {
    pub config: Mutex<Config>,
    pub phase: Mutex<Phase>,
    pub stats: Arc<Mutex<Stats>>,
    /// Dernier message pour l'utilisateur.
    pub note: Mutex<Option<String>>,
    /// Deuxième écran : on peut se connecter à lui sans rien lui demander.
    pub open: AtomicBool,
    /// Numéro du passage en cours : voir `Card::turn`.
    pub turn: AtomicU32,
    pub machine: Box<dyn Machine>,
    pub port: u16,
}

impl Shared {
    pub fn new(config: Config, machine: Box<dyn Machine>, port: u16) -> Arc<Shared> {
        let open = AtomicBool::new(!config.manual);
        Arc::new(Shared { config: Mutex::new(config), phase: Mutex::new(Phase::Idle), stats: Default::default(), note: Mutex::new(None), open, turn: AtomicU32::new(u32::from_le_bytes(canal::random())), machine, port })
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().clone()
    }

    fn set(&self, p: Phase) {
        *self.phase.lock() = p;
    }

    /// `quiet` : liaison lancée par Écho lui-même, un échec ne regarde pas l'utilisateur.
    fn end(&self, r: Result<()>, quiet: bool) {
        if let Err(e) = r {
            crate::journal!("séance terminée : {e:#}");
            if !quiet {
                *self.note.lock() = Some(explain(&e));
            }
        }
        self.set(Phase::Idle);
        *self.stats.lock() = Stats::default();
    }
}

/// Une panne imprévue termine la séance, pas Écho : il tourne des jours entiers sans personne devant.
fn guarded<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err(anyhow!("Une erreur imprévue a arrêté la séance. Le journal en garde la trace.")))
}

// ---------------- Deuxième écran ----------------

/// Qui peut entrer : le premier venu, puis personne, sauf le même PC après une coupure.
enum Door {
    Free,
    Taken,
    Waiting(String, Sender<Link>),
}

/// Ce PC attend qu'un ordinateur principal l'appelle. S'arrête quand on le lâche.
pub struct Host {
    stop: Arc<AtomicBool>,
    /// Séance en cours : chacune a son propre arrêt.
    session: Arc<Mutex<Stop>>,
    door: Arc<Mutex<Door>>,
    _card: decouverte::Running,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.end_session();
        // Le temps de dire au revoir : sinon, l'autre PC croirait à une coupure et attendrait notre retour.
        let until = Instant::now() + Duration::from_secs(2);
        while !matches!(*self.door.lock(), Door::Free) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Host {
    /// Termine la séance sans rien changer d'autre : l'ordinateur principal pourra revenir tout seul.
    pub fn end_session(&self) {
        self.session.lock().now();
    }

    pub fn start(shared: Arc<Shared>) -> Result<Host> {
        let me = shared.config.lock().me();
        let screen = shared.machine.screen();
        let used = "Un autre programme occupe déjà la place d'Écho sur ce PC. Écho est peut-être déjà ouvert.";
        let l = TcpListener::bind((Ipv4Addr::UNSPECIFIED, shared.port)).context(used)?;
        l.set_nonblocking(true)?;
        let (s, p) = (shared.clone(), me.clone());
        let card = decouverte::answer(move || Card { id: p.id.clone(), name: p.name.clone(), w: screen.w, h: screen.h, open: s.open.load(Ordering::Relaxed), turn: s.turn.load(Ordering::Relaxed) }, shared.port).context(used)?;
        let (stop, session) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Stop::default())));
        let (end, current) = (stop.clone(), session.clone());
        let door = Arc::new(Mutex::new(Door::Free));
        let kept = door.clone();
        std::thread::spawn(move || {
            while !end.load(Ordering::Relaxed) {
                let Ok((tcp, from)) = l.accept() else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if tcp.set_nonblocking(false).is_err() {
                    continue;
                }
                let (shared, me, door) = (shared.clone(), me.clone(), door.clone());
                let mut d = door.lock();
                match *d {
                    Door::Free => {
                        *d = Door::Taken;
                        let stop = Stop::default();
                        *current.lock() = stop.clone();
                        drop(d);
                        std::thread::spawn(move || {
                            let r = guarded(|| serve(&shared, &me, tcp, &door, stop));
                            *door.lock() = Door::Free;
                            // Un inconnu refusé, ou un simple test du port, ne regarde pas l'utilisateur.
                            let seen = shared.phase() != Phase::Idle;
                            crate::journal!("liaison de {from} : {}", r.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_else(|| "terminée".into()));
                            shared.end(if seen { r } else { Ok(()) }, false);
                        });
                    }
                    Door::Taken => {
                        drop(d);
                        std::thread::spawn(move || canal::answer(tcp, &me, |_| true, |_| None, |_, _| {}).map(|_| ()));
                    }
                    Door::Waiting(..) => {
                        drop(d);
                        std::thread::spawn(move || welcome_back(&shared, &me, tcp, &door));
                    }
                }
            }
        });
        Ok(Host { stop, session, door: kept, _card: card })
    }
}

/// Une liaison arrive pendant qu'on en attend une : si c'est le même PC, la séance reprend.
fn welcome_back(shared: &Shared, me: &Peer, tcp: TcpStream, door: &Mutex<Door>) -> Result<()> {
    let other = |id: &str| !matches!(&*door.lock(), Door::Waiting(w, _) if w == id);
    let (link, peer, _) = canal::answer(tcp, me, other, |id| shared.config.lock().secret(id), |_, _| {})?;
    let mut d = door.lock();
    if let Door::Waiting(w, _) = &*d {
        if *w == peer.id {
            if let Door::Waiting(_, tx) = std::mem::replace(&mut *d, Door::Taken) {
                let _ = tx.send(link);
            }
        }
    }
    Ok(())
}

fn serve(shared: &Shared, me: &Peer, tcp: TcpStream, door: &Mutex<Door>, stop: Stop) -> Result<()> {
    let known = |id: &str| shared.config.lock().secret(id);
    let show = |p: &Peer, code: &str| {
        *shared.note.lock() = None;
        shared.set(Phase::Showing(p.name.clone(), code.into()));
    };
    let (mut link, peer, new) = canal::answer(tcp, me, |_| false, known, show)?;
    if let Some(k) = new {
        shared.config.lock().remember(&peer, &k, None);
    }
    *shared.note.lock() = None;
    // Se connecter à la main lève la pause demandée par « Échap ».
    shared.open.store(!shared.config.lock().manual, Ordering::Relaxed);
    let _all = shared.machine.enter()?;
    let mut view = shared.machine.view(&format!("Écho : écran de {}", peer.name))?;
    loop {
        shared.set(Phase::Live(peer.name.clone()));
        view.say(None);
        let cut = match seance::receive(link, shared.machine.screen(), &mut *view, shared.stats.clone(), stop.child()) {
            Err(e) if is_cut(&e) && !stop.asked() => e,
            Ok(End::Here) if !stop.asked() => {
                // Fermé ici par l'utilisateur : on n'y revient pas sans qu'il le demande.
                shared.open.store(false, Ordering::Relaxed);
                return Ok(());
            }
            r => return r.map(|_| ()),
        };
        crate::journal!("liaison coupée, elle peut revenir : {cut:#}");
        shared.set(Phase::Back(peer.name.clone()));
        view.say(Some("Liaison coupée. Elle reprendra toute seule…"));
        let (tx, back) = channel();
        *door.lock() = Door::Waiting(peer.id.clone(), tx);
        let until = Instant::now() + PATIENCE;
        link = loop {
            if let Ok(l) = back.try_recv() {
                break l;
            }
            let closed = !view.wait(Duration::from_millis(100));
            if closed || stop.asked() || Instant::now() > until {
                *door.lock() = Door::Taken;
                if closed {
                    shared.open.store(false, Ordering::Relaxed);
                }
                return if closed || stop.asked() { Ok(()) } else { Err(cut) };
            }
        };
        crate::journal!("liaison reprise avec {}", peer.name);
    }
}

// ---------------- Ordinateur principal ----------------

/// Comment une liaison lancée d'ici s'est finie.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// Arrêtée ici, par l'utilisateur.
    Stopped,
    /// L'autre PC a dit au revoir.
    Left,
    /// Jamais établie, ou perdue pour de bon.
    Failed,
}

/// Liaison lancée depuis ce PC. S'arrête quand on le lâche.
pub struct Call {
    code: Sender<Option<String>>,
    stop: Stop,
    run: Option<JoinHandle<Outcome>>,
}

/// Où trouver l'autre PC : son adresse peut changer après une coupure.
pub type Where = Box<dyn Fn() -> Option<IpAddr> + Send>;

impl Call {
    /// Appelle un deuxième écran. `id` : son identifiant, s'il a été trouvé sur le réseau. `quiet` : sans rien montrer en cas d'échec.
    pub fn start(shared: Arc<Shared>, ip: IpAddr, id: Option<String>, name: String, seen: Where, quiet: bool) -> Call {
        let (code, typed) = channel();
        let stop = Stop::default();
        let s = stop.clone();
        *shared.note.lock() = None;
        shared.set(Phase::Calling(name));
        let run = std::thread::spawn(move || {
            let r = guarded(|| call(&shared, ip, id, typed, seen, &s, quiet));
            let how = match &r {
                _ if s.asked() => Outcome::Stopped,
                Ok(End::There) => Outcome::Left,
                Ok(End::Here) => Outcome::Stopped,
                Err(_) => Outcome::Failed,
            };
            shared.end(r.map(|_| ()), quiet);
            how
        });
        Call { code, stop, run: Some(run) }
    }

    /// Code tapé par l'utilisateur, ou `None` s'il abandonne.
    pub fn code(&self, code: Option<String>) {
        let _ = self.code.send(code);
    }

    pub fn stop(&self) {
        let _ = self.code.send(None);
        self.stop.now();
    }

    pub fn done(&self) -> bool {
        self.run.as_ref().map(|r| r.is_finished()).unwrap_or(true)
    }

    /// Attend la fin : l'écran virtuel doit être retiré avant que le programme ne se ferme.
    pub fn wait(mut self) -> Outcome {
        self.run.take().and_then(|r| r.join().ok()).unwrap_or(Outcome::Failed)
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.stop();
        if let Some(r) = self.run.take() {
            let _ = r.join();
        }
    }
}

/// Établit la liaison, code compris s'il le faut. `quiet` : personne n'attend devant l'écran pour le taper.
fn reach(shared: &Shared, ip: IpAddr, id: &Option<String>, typed: &Receiver<Option<String>>, stop: &Stop, quiet: bool) -> Result<(Link, Peer)> {
    let me = shared.config.lock().me();
    // Adresse tapée à la main : c'est peut-être un PC déjà connu.
    let id = id.clone().or_else(|| shared.config.lock().at(ip));
    let mut secret = id.as_deref().and_then(|i| shared.config.lock().secret(i));
    loop {
        let tcp = TcpStream::connect_timeout(&SocketAddr::new(ip, shared.port), Duration::from_secs(5))?;
        let ask = |p: &Peer| {
            shared.set(Phase::Typing(p.name.clone()));
            let code = typed.recv_timeout(canal::TYPING).ok().flatten();
            if code.is_some() {
                shared.set(Phase::Calling(p.name.clone()));
            }
            code
        };
        match canal::call(tcp, &me, secret, ask) {
            Ok((link, peer, new)) => {
                if let Some(k) = new {
                    shared.config.lock().remember(&peer, &k, Some(ip));
                }
                return Ok((link, peer));
            }
            // L'autre PC nous a oubliés, ou a été réinstallé : on reprend avec un code.
            Err(e) if secret.is_some() && !quiet && !stop.asked() && matches!(e.downcast_ref(), Some(Refusal::Unknown | Refusal::WrongCode)) => {
                if let Some(i) = &id {
                    shared.config.lock().forget(i);
                }
                secret = None;
            }
            Err(e) => return Err(e),
        }
    }
}

fn call(shared: &Arc<Shared>, mut ip: IpAddr, id: Option<String>, typed: Receiver<Option<String>>, seen: Where, stop: &Stop, quiet: bool) -> Result<End> {
    // Rendu en dernier, une fois la capture fermée et la séance vraiment finie.
    let mut kept = Kept::default();
    let _all = shared.machine.enter()?;
    let (mut link, peer) = match reach(shared, ip, &id, &typed, stop, quiet) {
        // Abandon volontaire : rien à expliquer.
        Err(_) if stop.asked() => return Ok(End::Here),
        r => r?,
    };
    let id = Some(peer.id.clone());
    loop {
        shared.set(Phase::Live(peer.name.clone()));
        *shared.note.lock() = None;
        let place = shared.config.lock().place;
        let keep = shared.clone();
        let left = Box::new(move |at| {
            let mut c = keep.config.lock();
            c.place = Some(at);
            c.save();
        });
        let cut = match seance::send(link, &mut kept, |want| shared.machine.source(want, place, left), shared.stats.clone(), stop.child()) {
            Err(e) if is_cut(&e) && !stop.asked() => e,
            r => return r,
        };
        crate::journal!("liaison coupée, elle peut revenir : {cut:#}");
        shared.set(Phase::Back(peer.name.clone()));
        *shared.stats.lock() = Stats::default();
        let until = Instant::now() + PATIENCE;
        let mut told = false;
        link = loop {
            std::thread::sleep(Duration::from_millis(300));
            if stop.asked() {
                return Ok(End::Here);
            }
            if Instant::now() > until {
                return Err(cut);
            }
            ip = seen().unwrap_or(ip);
            match reach(shared, ip, &id, &typed, stop, true) {
                Ok((l, _)) => break l,
                Err(e) if !std::mem::replace(&mut told, true) => crate::journal!("pas encore revenue : {e:#}"),
                Err(_) => {}
            }
        };
        crate::journal!("liaison reprise avec {}", peer.name);
    }
}
