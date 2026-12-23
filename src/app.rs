//! Le déroulé côté utilisateur : attendre une liaison ou en lancer une, montrer ou taper le code, suivre la séance.
use crate::canal::{self, Peer, Refusal};
use crate::config::Config;
use crate::decouverte::{self, Card, PORT};
use crate::seance::{explain, Screen, Stats, Stop};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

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
}

/// État partagé entre les tâches et l'interface.
pub struct Shared {
    pub config: Mutex<Config>,
    pub phase: Mutex<Phase>,
    pub stats: Arc<Mutex<Stats>>,
    /// Dernier message pour l'utilisateur.
    pub note: Mutex<Option<String>>,
}

impl Shared {
    pub fn new(config: Config) -> Arc<Shared> {
        Arc::new(Shared { config: Mutex::new(config), phase: Mutex::new(Phase::Idle), stats: Default::default(), note: Mutex::new(None) })
    }

    pub fn phase(&self) -> Phase {
        self.phase.lock().clone()
    }

    fn set(&self, p: Phase) {
        *self.phase.lock() = p;
    }

    fn end(&self, r: Result<()>) {
        if let Err(e) = r {
            crate::journal!("séance terminée : {e:#}");
            *self.note.lock() = Some(explain(&e));
        }
        self.set(Phase::Idle);
        *self.stats.lock() = Stats::default();
    }
}

// ---------------- Deuxième écran ----------------

/// Ce PC attend qu'un ordinateur principal l'appelle. S'arrête quand on le lâche.
pub struct Host {
    stop: Arc<AtomicBool>,
    /// Séance en cours : chacune a son propre arrêt.
    session: Arc<Mutex<Stop>>,
    _card: decouverte::Running,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.session.lock().now();
    }
}

impl Host {
    /// `full` : affichage en plein écran.
    pub fn start(shared: Arc<Shared>, screen: Screen, full: bool) -> Result<Host> {
        let me = shared.config.lock().me();
        let used = "Un autre programme occupe déjà la place d'Écho sur ce PC. Écho est peut-être déjà ouvert.";
        let l = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)).context(used)?;
        l.set_nonblocking(true)?;
        let card = decouverte::answer(Card { id: me.id.clone(), name: me.name.clone(), w: screen.w, h: screen.h }, PORT).context(used)?;
        let (stop, session) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Stop::default())));
        let (end, s) = (stop.clone(), session.clone());
        let busy = Arc::new(AtomicBool::new(false));
        std::thread::spawn(move || {
            while !end.load(Ordering::Relaxed) {
                let Ok((tcp, from)) = l.accept() else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let (shared, me, busy) = (shared.clone(), me.clone(), busy.clone());
                let taken = busy.swap(true, Ordering::SeqCst);
                let stop = Stop::default();
                if !taken {
                    *s.lock() = stop.clone();
                }
                std::thread::spawn(move || {
                    let r = tcp.set_nonblocking(false).map_err(Into::into).and_then(|_| serve(&shared, &me, tcp, taken, screen, full, stop));
                    if !taken {
                        busy.store(false, Ordering::SeqCst);
                        // Un inconnu refusé, ou un simple test du port, ne regarde pas l'utilisateur.
                        let seen = shared.phase() != Phase::Idle;
                        crate::journal!("liaison de {from} : {}", r.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_else(|| "terminée".into()));
                        shared.end(if seen { r } else { Ok(()) });
                    }
                });
            }
        });
        Ok(Host { stop, session, _card: card })
    }
}

fn serve(shared: &Shared, me: &Peer, tcp: TcpStream, busy: bool, screen: Screen, full: bool, stop: Stop) -> Result<()> {
    let known = |id: &str| shared.config.lock().secret(id);
    let show = |p: &Peer, code: &str| {
        *shared.note.lock() = None;
        shared.set(Phase::Showing(p.name.clone(), code.into()));
    };
    let (link, peer, new) = canal::answer(tcp, me, busy, known, show)?;
    if let Some(k) = new {
        shared.config.lock().remember(&peer, &k, None);
    }
    shared.set(Phase::Live(peer.name.clone()));
    show_session(shared, link, &peer, screen, full, stop)
}

#[cfg(windows)]
fn show_session(shared: &Shared, link: canal::Link, peer: &Peer, screen: Screen, full: bool, stop: Stop) -> Result<()> {
    crate::win::init_thread()?;
    let _smooth = crate::win::wifi::Smooth::start();
    let mut view = crate::win::view::Window::open(&format!("Écho : écran de {}", peer.name), full)?;
    let r = crate::seance::receive(link, screen, &mut view, shared.stats.clone(), stop);
    #[cfg(feature = "essai")]
    crate::essai::keep_photo(&view);
    r
}
#[cfg(not(windows))]
fn show_session(_: &Shared, _: canal::Link, _: &Peer, _: Screen, _: bool, _: Stop) -> Result<()> {
    anyhow::bail!("Écho ne fonctionne que sous Windows.")
}

// ---------------- Ordinateur principal ----------------

/// Liaison lancée depuis ce PC. S'arrête quand on le lâche.
pub struct Call {
    code: Sender<Option<String>>,
    stop: Stop,
    run: Option<JoinHandle<()>>,
}

impl Call {
    /// Appelle un deuxième écran. `id` : son identifiant, s'il a été trouvé sur le réseau.
    pub fn start(shared: Arc<Shared>, ip: IpAddr, id: Option<String>, name: String) -> Call {
        let (code, typed) = channel();
        let stop = Stop::default();
        let s = stop.clone();
        *shared.note.lock() = None;
        shared.set(Phase::Calling(name));
        let run = std::thread::spawn(move || {
            let r = call(&shared, ip, id, typed, s);
            shared.end(r);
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
}

impl Drop for Call {
    /// Attend la fin : l'écran virtuel doit être retiré avant que le programme ne se ferme.
    fn drop(&mut self) {
        self.stop();
        if let Some(r) = self.run.take() {
            let _ = r.join();
        }
    }
}

fn call(shared: &Arc<Shared>, ip: IpAddr, id: Option<String>, typed: Receiver<Option<String>>, stop: Stop) -> Result<()> {
    let me = shared.config.lock().me();
    // Adresse tapée à la main : c'est peut-être un PC déjà connu.
    let id = id.or_else(|| shared.config.lock().at(ip));
    let mut secret = id.as_deref().and_then(|i| shared.config.lock().secret(i));
    loop {
        let tcp = TcpStream::connect_timeout(&SocketAddr::new(ip, PORT), Duration::from_secs(5))?;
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
                shared.set(Phase::Live(peer.name.clone()));
                return send_session(shared, link, stop);
            }
            // L'autre PC nous a oubliés, ou a été réinstallé : on reprend avec un code.
            Err(e) if secret.is_some() && matches!(e.downcast_ref(), Some(Refusal::Unknown | Refusal::WrongCode)) => {
                if let Some(i) = &id {
                    shared.config.lock().forget(i);
                }
                secret = None;
            }
            // Abandon volontaire : rien à expliquer.
            Err(_) if stop.asked() => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

#[cfg(windows)]
fn send_session(shared: &Arc<Shared>, link: canal::Link, stop: Stop) -> Result<()> {
    crate::win::init_thread()?;
    let _smooth = crate::win::wifi::Smooth::start();
    let place = shared.config.lock().place;
    let keep = shared.clone();
    let open = move |want: Screen| {
        let s = crate::win::source::VirtualScreen::open(want, place, move |at| {
            let mut c = keep.config.lock();
            c.place = Some(at);
            c.save();
        })?;
        Ok(Box::new(s) as Box<dyn crate::seance::Source>)
    };
    crate::seance::send(link, open, shared.stats.clone(), stop)
}
#[cfg(not(windows))]
fn send_session(_: &Arc<Shared>, _: canal::Link, _: Stop) -> Result<()> {
    anyhow::bail!("Écho ne fonctionne que sous Windows.")
}
