//! Ce qui tourne tant qu'Écho est ouvert, que sa fenêtre soit affichée ou non : attendre, chercher, se connecter tout seul.
use crate::app::{Call, Host, Outcome, Phase, Shared};
use crate::config::Role;
use crate::decouverte::{Found, Search};
use anyhow::Result;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(250);
/// Place déjà prise à l'ouverture : nouvel essai après ce délai.
const AGAIN: Duration = Duration::from_secs(3);

/// Pourquoi un écran connu n'est pas rappelé tout de suite.
enum Hold {
    /// L'utilisateur a arrêté : on attend que cet écran s'en aille puis revienne, ou qu'il redise qu'il est prêt.
    Stopped { closed: bool, turn: u32 },
    /// La liaison a échoué : nouvel essai plus tard, de moins en moins souvent.
    Failed { until: Instant, times: u32 },
}

#[derive(Default)]
struct State {
    host: Option<Host>,
    search: Option<Arc<Search>>,
    call: Option<(Call, Option<String>)>,
    hold: HashMap<String, Hold>,
    /// Dernière prise de rôle.
    opened: Option<Instant>,
}

pub struct Engine {
    pub shared: Arc<Shared>,
    state: Mutex<State>,
    /// Le pilote d'écran virtuel est installé.
    pub ready: AtomicBool,
    end: AtomicBool,
}

impl Engine {
    pub fn start(shared: Arc<Shared>, ready: bool) -> Arc<Engine> {
        let role = shared.config.lock().role;
        let e = Arc::new(Engine { shared, state: Default::default(), ready: AtomicBool::new(ready), end: AtomicBool::new(false) });
        e.enter(role);
        let me = Arc::downgrade(&e);
        std::thread::spawn(move || {
            while let Some(e) = me.upgrade().filter(|e| !e.end.load(Ordering::Relaxed)) {
                e.tick();
                drop(e);
                std::thread::sleep(TICK);
            }
        });
        e
    }

    /// Prend un rôle, ou revient au choix.
    pub fn enter(&self, role: Option<Role>) {
        let mut s = self.state.lock();
        *s = State::default();
        {
            let mut c = self.shared.config.lock();
            if c.role != role {
                c.role = role;
                c.save();
            }
        }
        self.open(&mut s, role);
    }

    fn open(&self, s: &mut State, role: Option<Role>) {
        let r: Result<()> = match role {
            None => Ok(()),
            Some(Role::Main) => Search::start(self.shared.port).map(|x| s.search = Some(Arc::new(x))).map_err(Into::into),
            Some(Role::Screen) => {
                self.awake();
                Host::start(self.shared.clone()).map(|h| s.host = Some(h))
            }
        };
        s.opened = Some(Instant::now());
        *self.shared.note.lock() = r.err().map(|e| format!("{e:#}"));
    }

    /// Deuxième écran : attend-il vraiment ?
    pub fn is_waiting(&self) -> bool {
        self.state.lock().host.is_some()
    }

    pub fn found(&self) -> Vec<Found> {
        let me = self.shared.config.lock().id.clone();
        self.state.lock().search.as_ref().map(|s| s.found()).unwrap_or_default().into_iter().filter(|f| f.card.id != me).collect()
    }

    pub fn is_calling(&self) -> bool {
        self.state.lock().call.is_some()
    }

    /// Connexion demandée par l'utilisateur.
    pub fn connect(&self, ip: IpAddr, id: Option<String>, name: String) {
        let mut s = self.state.lock();
        if let Some(i) = &id {
            s.hold.remove(i);
        }
        self.launch(&mut s, ip, id, name, false);
    }

    fn launch(&self, s: &mut State, ip: IpAddr, id: Option<String>, name: String, quiet: bool) {
        let (search, who) = (s.search.clone(), id.clone());
        let seen = Box::new(move || {
            let (s, who) = (search.as_ref()?, who.as_ref()?);
            s.found().into_iter().find(|f| f.card.id == *who).map(|f| f.ip)
        });
        // Une seule liaison à la fois : l'ancienne est finie avant que la nouvelle commence.
        s.call = None;
        s.call = Some((Call::start(self.shared.clone(), ip, id.clone(), name, seen, quiet), id));
    }

    pub fn code(&self, code: Option<String>) {
        if let Some((c, _)) = &self.state.lock().call {
            match code {
                Some(_) => c.code(code),
                None => c.stop(),
            }
        }
    }

    /// Arrêt demandé par l'utilisateur, sur ce PC.
    pub fn disconnect(&self) {
        let s = self.state.lock();
        if let Some((c, _)) = &s.call {
            c.stop();
        }
        if let Some(h) = &s.host {
            // Comme « Échap » : l'ordinateur principal ne revient pas tant qu'on n'a pas repris.
            self.shared.open.store(false, Ordering::Relaxed);
            h.end_session();
        }
    }

    /// Ce PC s'endort : la séance se termine proprement, et reviendra au réveil.
    pub fn asleep(&self) {
        let s = self.state.lock();
        if let Some(h) = &s.host {
            h.end_session();
        }
    }

    /// Ce PC se réveille, ou reprend son rôle : l'ordinateur principal peut le rappeler, même s'il ne l'a pas vu partir.
    pub fn awake(&self) {
        self.shared.turn.fetch_add(1, Ordering::Relaxed);
    }

    fn tick(&self) {
        let mut s = self.state.lock();
        let role = self.shared.config.lock().role;
        if role.is_some() && s.host.is_none() && s.search.is_none() && s.opened.map(|t| t.elapsed() > AGAIN).unwrap_or(false) {
            // Un ancien Écho était peut-être encore ouvert : il finira par laisser la place.
            self.open(&mut s, role);
        }
        let found = s.search.as_ref().map(|x| x.found()).unwrap_or_default();
        if s.call.as_ref().map(|(c, _)| c.done()).unwrap_or(false) {
            if let Some((c, id)) = s.call.take() {
                let how = c.wait();
                if let Some(id) = id {
                    let turn = found.iter().find(|f| f.card.id == id).map(|f| f.card.turn).unwrap_or(0);
                    let times = match s.hold.get(&id) {
                        Some(Hold::Failed { times, .. }) => times + 1,
                        _ => 0,
                    };
                    s.hold.insert(id, match how {
                        Outcome::Stopped | Outcome::Left => Hold::Stopped { closed: false, turn },
                        Outcome::Failed => Hold::Failed { until: Instant::now() + Duration::from_secs(2 << times.min(5)), times },
                    });
                }
            }
        }
        // Un écran parti du réseau repart de zéro à son retour.
        s.hold.retain(|id, _| found.iter().any(|f| f.card.id == *id));
        for f in &found {
            if let Some(Hold::Stopped { closed, turn }) = s.hold.get_mut(&f.card.id) {
                if !f.card.open {
                    *closed = true;
                } else if *closed || *turn != f.card.turn {
                    s.hold.remove(&f.card.id);
                }
            }
        }
        let auto = self.ready.load(Ordering::Relaxed) && !self.shared.config.lock().manual;
        if !auto || s.call.is_some() || self.shared.phase() != Phase::Idle {
            return;
        }
        let next = found.into_iter().find(|f| {
            let free = match s.hold.get(&f.card.id) {
                None => true,
                Some(Hold::Stopped { .. }) => false,
                Some(Hold::Failed { until, .. }) => Instant::now() >= *until,
            };
            free && f.card.open && self.shared.config.lock().knows(&f.card.id)
        });
        if let Some(f) = next {
            crate::journal!("{} est là : connexion automatique", f.card.name);
            self.launch(&mut s, f.ip, Some(f.card.id), f.card.name, true);
        }
    }

    /// Termine tout : l'écran virtuel est retiré avant de rendre la main.
    pub fn close(&self) {
        self.end.store(true, Ordering::Relaxed);
        *self.state.lock() = State::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Machine;
    use crate::config::Config;
    use crate::seance::{Bell, Next, Picture, Screen, Source, Start, Stats, View};
    use std::sync::atomic::AtomicU32;

    #[derive(Default)]
    struct Flag(Mutex<bool>, parking_lot::Condvar);
    impl Bell for Flag {
        fn ring(&self) {
            *self.0.lock() = true;
            self.1.notify_all();
        }
    }

    /// Faux matériel : compte les écrans ouverts et les images vues.
    #[derive(Default)]
    struct Counts {
        views: AtomicU32,
        sources: AtomicU32,
        alive: AtomicU32,
        seen: AtomicU32,
        /// L'utilisateur du portable appuie sur Échap.
        escape: AtomicBool,
        /// La prochaine ouverture plante, comme un pilote graphique en panne.
        boom: AtomicBool,
        said: Mutex<Vec<String>>,
    }
    struct Fake(Arc<Counts>);
    struct Eyes(Arc<Counts>, Arc<Flag>);
    struct Lens(Arc<Counts>);
    impl Drop for Lens {
        fn drop(&mut self) {
            self.0.alive.fetch_sub(1, Ordering::SeqCst);
        }
    }
    impl View for Eyes {
        fn wait(&mut self, time: Duration) -> bool {
            let mut b = self.1 .0.lock();
            if !*b {
                self.1 .1.wait_for(&mut b, time);
            }
            *b = false;
            !self.0.escape.swap(false, Ordering::SeqCst)
        }
        fn bell(&self) -> Arc<dyn Bell> {
            self.1.clone()
        }
        fn start(&mut self, _: &Start) -> Result<()> {
            Ok(())
        }
        fn decoder(&self) -> String {
            "faux".into()
        }
        fn say(&mut self, text: Option<&str>) {
            self.0.said.lock().extend(text.map(String::from));
        }
        fn show(&mut self, _: &[u8], _: bool) -> Result<Option<usize>> {
            self.0.seen.fetch_add(1, Ordering::SeqCst);
            Ok(Some(0))
        }
        fn stats(&mut self, _: &Stats) {}
    }
    impl Source for Lens {
        fn next(&mut self, _: Duration, _: bool) -> Result<Next> {
            std::thread::sleep(Duration::from_millis(15));
            Ok(Next::Picture(Picture { data: vec![1; 2000], shown: crate::temps::now_us() }))
        }
        fn set_rate(&mut self, _: u32) {}
        fn start(&self) -> Start {
            Start { w: 1920, h: 1080, encoder: "faux".into() }
        }
    }
    impl Machine for Fake {
        fn screen(&self) -> Screen {
            Screen { w: 1920, h: 1080 }
        }
        fn enter(&self) -> Result<Box<dyn std::any::Any>> {
            Ok(Box::new(()))
        }
        fn view(&self, _: &str) -> Result<Box<dyn View>> {
            assert!(!self.0.boom.swap(false, Ordering::SeqCst), "panne d'essai");
            self.0.views.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Eyes(self.0.clone(), Default::default())))
        }
        fn source(&self, _: Screen, _: Option<(i32, i32)>, _: Box<dyn FnOnce((i32, i32)) + Send>) -> Result<Box<dyn Source>> {
            assert!(!self.0.boom.swap(false, Ordering::SeqCst), "panne d'essai");
            self.0.sources.fetch_add(1, Ordering::SeqCst);
            self.0.alive.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Lens(self.0.clone())))
        }
    }

    struct Pc {
        engine: Arc<Engine>,
        counts: Arc<Counts>,
    }

    fn pc(role: Role, port: u16) -> Pc {
        let dir = std::env::temp_dir().join(format!("echo-{}", hex::encode(crate::canal::random::<8>())));
        let mut c = Config::from(dir.join("r.json"));
        c.role = Some(role);
        let counts = Arc::new(Counts::default());
        Pc { engine: Engine::start(Shared::new(c, Box::new(Fake(counts.clone())), port), true), counts }
    }

    fn until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(12);
        while !ok() {
            assert!(Instant::now() < end, "jamais arrivé : {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    impl Pc {
        fn phase(&self) -> Phase {
            self.engine.shared.phase()
        }
        fn live(&self) -> bool {
            matches!(self.phase(), Phase::Live(_))
        }
        fn count(&self, f: fn(&Counts) -> &AtomicU32) -> u32 {
            f(&self.counts).load(Ordering::SeqCst)
        }
    }

    /// Première liaison, avec le code.
    fn pair(main: &Pc, screen: &Pc) {
        until("l'écran est trouvé", || !main.engine.found().is_empty());
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(main.phase(), Phase::Idle, "un inconnu n'est jamais appelé tout seul");
        let f = main.engine.found().remove(0);
        main.engine.connect(f.ip, Some(f.card.id), f.card.name);
        until("le code s'affiche", || matches!(screen.phase(), Phase::Showing(..)) && matches!(main.phase(), Phase::Typing(_)));
        let Phase::Showing(_, code) = screen.phase() else { panic!() };
        main.engine.code(Some(code));
        until("première séance", || main.live() && screen.live() && screen.count(|c| &c.seen) > 5);
    }

    #[test]
    fn comes_back_by_itself() {
        let port = 47931;
        let (main, screen) = (pc(Role::Main, port), pc(Role::Screen, port));
        pair(&main, &screen);

        // Échap sur le portable : la séance s'arrête, et ne revient pas toute seule.
        screen.counts.escape.store(true, Ordering::SeqCst);
        until("arrêt des deux côtés", || main.phase() == Phase::Idle && screen.phase() == Phase::Idle);
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!((main.phase(), main.count(|c| &c.alive)), (Phase::Idle, 0));

        // « Reprendre » sur le portable.
        screen.engine.shared.open.store(true, Ordering::Relaxed);
        until("reprise", || main.live() && screen.live());

        // Arrêt depuis le PC fixe : il ne rappelle pas non plus…
        main.engine.disconnect();
        until("arrêt", || main.phase() == Phase::Idle && screen.phase() == Phase::Idle);
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(main.phase(), Phase::Idle);
        // … jusqu'à ce que le portable s'en aille et revienne.
        screen.engine.enter(None);
        until("le portable a disparu", || main.engine.found().is_empty());
        screen.engine.enter(Some(Role::Screen));
        until("connexion automatique au retour", || main.live() && screen.live());
        assert!(main.engine.shared.note.lock().is_none());

        // Le portable s'endort : fin immédiate, sans attendre une coupure. Il revient dès son réveil.
        screen.engine.asleep();
        until("fin immédiate", || main.phase() == Phase::Idle && screen.phase() == Phase::Idle);
        assert!(screen.engine.shared.open.load(Ordering::Relaxed));
        screen.engine.enter(None);
        until("endormi", || main.engine.found().is_empty());
        screen.engine.enter(Some(Role::Screen));
        until("réveillé", || main.live() && screen.live());

        // Écho quitté sur le portable pendant une séance : le PC fixe le sait tout de suite.
        let t = Instant::now();
        screen.engine.enter(None);
        until("au revoir", || main.phase() == Phase::Idle);
        assert!(t.elapsed() < Duration::from_millis(1500), "{:?}", t.elapsed());
        until("parti", || main.engine.found().is_empty());
        screen.engine.enter(Some(Role::Screen));
        until("de retour", || main.live() && screen.live());

        // Réglage « à la main » : plus rien d'automatique.
        main.engine.shared.config.lock().manual = true;
        screen.engine.enter(None);
        until("arrêt", || main.phase() == Phase::Idle && main.engine.found().is_empty());
        screen.engine.enter(Some(Role::Screen));
        until("le portable revient", || !main.engine.found().is_empty());
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(main.phase(), Phase::Idle);
        main.engine.close();
        assert_eq!(main.count(|c| &c.alive), 0);
    }

    /// Un ancien Écho encore ouvert, un réveil éclair, un arrêt depuis le portable, une panne : tout finit par revenir.
    #[test]
    fn recovers_from_everything() {
        let port = 47934;
        // La place est prise : le portable le dit, puis s'ouvre dès qu'elle se libère.
        let old = std::net::TcpListener::bind(("0.0.0.0", port)).unwrap();
        let (main, screen) = (pc(Role::Main, port), pc(Role::Screen, port));
        assert!(!screen.engine.is_waiting() && screen.engine.shared.note.lock().as_deref().unwrap_or("").contains("déjà ouvert"));
        drop(old);
        until("le portable s'ouvre", || screen.engine.is_waiting());
        assert!(screen.engine.shared.note.lock().is_none());
        pair(&main, &screen);

        // Veille d'une seconde : trop courte pour que le PC fixe ait vu le portable partir.
        screen.engine.asleep();
        until("endormi", || main.phase() == Phase::Idle && screen.phase() == Phase::Idle);
        std::thread::sleep(Duration::from_millis(700));
        assert!(!main.engine.found().is_empty() && main.phase() == Phase::Idle);
        screen.engine.awake();
        until("réveillé", || main.live() && screen.live());

        // Arrêt depuis l'icône ou la fenêtre du portable : une pause, comme « Échap ».
        screen.engine.disconnect();
        until("arrêt", || main.phase() == Phase::Idle && screen.phase() == Phase::Idle);
        std::thread::sleep(Duration::from_millis(1800));
        assert_eq!((main.phase(), screen.engine.shared.open.load(Ordering::Relaxed)), (Phase::Idle, false));

        // Une panne au moment d'ouvrir, d'un côté puis de l'autre : un nouvel essai suffit.
        for broken in [&screen, &main] {
            broken.counts.boom.store(true, Ordering::SeqCst);
            screen.engine.shared.open.store(true, Ordering::Relaxed);
            until("remis de la panne", || !broken.counts.boom.load(Ordering::SeqCst) && main.live() && screen.live());
            let n = screen.count(|c| &c.seen);
            until("les images arrivent", || screen.count(|c| &c.seen) > n + 5);
            assert_eq!(main.count(|c| &c.alive), 1);
            screen.engine.disconnect();
            until("arrêt", || main.phase() == Phase::Idle && screen.phase() == Phase::Idle && main.count(|c| &c.alive) == 0);
            std::thread::sleep(Duration::from_millis(1300));
        }
    }

    /// « Coupe le deuxième écran », puis « connecte-le », dits à Jarvis sur l'ordinateur principal.
    #[test]
    fn obeys_pulse() {
        use crate::ordres::{obey, DONE, UNABLE, UNKNOWN};
        let port = 47936;
        let (main, screen) = (pc(Role::Main, port), pc(Role::Screen, port));
        until("l'écran est trouvé", || !main.engine.found().is_empty());
        assert_eq!(obey(&main.engine, "connecter"), UNABLE, "un portable jamais relié n'est pas appelé");
        pair(&main, &screen);
        assert_eq!(obey(&main.engine, "connecter"), DONE, "déjà fait");
        assert_eq!(obey(&main.engine, "arreter"), DONE);
        until("arrêt", || main.phase() == Phase::Idle && screen.phase() == Phase::Idle);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(main.phase(), Phase::Idle, "il ne revient pas tout seul");
        assert_eq!(obey(&main.engine, "connecter"), DONE);
        until("de retour", || main.live() && screen.live());
        assert_eq!((obey(&main.engine, "danse"), obey(&main.engine, "la")), (UNKNOWN, DONE));
    }

    /// Relais entre les deux PC, que l'essai peut couper comme un Wi-Fi qui lâche.
    struct Cable {
        cut: Arc<AtomicBool>,
        socks: Arc<Mutex<Vec<std::net::TcpStream>>>,
    }
    impl Cable {
        fn new(from: u16, to: u16) -> Cable {
            let l = std::net::TcpListener::bind(("127.0.0.1", from)).unwrap();
            let c = Cable { cut: Default::default(), socks: Default::default() };
            let (cut, socks) = (c.cut.clone(), c.socks.clone());
            std::thread::spawn(move || {
                for a in l.incoming().flatten() {
                    if cut.load(Ordering::SeqCst) {
                        continue;
                    }
                    let Ok(b) = std::net::TcpStream::connect(("127.0.0.1", to)) else { continue };
                    let _ = (a.set_nodelay(true), b.set_nodelay(true));
                    socks.lock().extend([a.try_clone().unwrap(), b.try_clone().unwrap()]);
                    for (mut x, mut y) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
                        std::thread::spawn(move || {
                            let _ = std::io::copy(&mut x, &mut y);
                            let _ = y.shutdown(std::net::Shutdown::Both);
                        });
                    }
                }
            });
            c
        }
        fn set(&self, cut: bool) {
            self.cut.store(cut, Ordering::SeqCst);
            if cut {
                self.socks.lock().drain(..).for_each(|s| drop(s.shutdown(std::net::Shutdown::Both)));
            }
        }
    }

    #[test]
    fn survives_a_short_cut() {
        // Le PC fixe passe par le relais : il ne voit pas le portable sur le réseau, on lui donne son adresse.
        let (near, far) = (47932, 47933);
        let cable = Cable::new(near, far);
        let (main, screen) = (pc(Role::Main, near), pc(Role::Screen, far));
        main.engine.connect("127.0.0.1".parse().unwrap(), None, "portable".into());
        until("le code s'affiche", || matches!(screen.phase(), Phase::Showing(..)) && matches!(main.phase(), Phase::Typing(_)));
        let Phase::Showing(_, code) = screen.phase() else { panic!() };
        main.engine.code(Some(code));
        until("séance", || screen.count(|c| &c.seen) > 5);

        // Coupure d'une seconde : ni l'écran virtuel ni la fenêtre ne sont refaits.
        cable.set(true);
        until("coupure vue des deux côtés", || matches!(main.phase(), Phase::Back(_)) && matches!(screen.phase(), Phase::Back(_)));
        std::thread::sleep(Duration::from_millis(900));
        cable.set(false);
        until("reprise", || main.live() && screen.live());
        let n = screen.count(|c| &c.seen);
        until("les images reprennent", || screen.count(|c| &c.seen) > n + 5);
        assert_eq!((main.count(|c| &c.sources), main.count(|c| &c.alive), screen.count(|c| &c.views)), (1, 1, 1));
        assert_eq!(screen.counts.said.lock().len(), 1);

        // Coupure trop longue : tout est rendu, et l'utilisateur sait pourquoi.
        cable.set(true);
        until("abandon", || main.phase() == Phase::Idle && screen.phase() == Phase::Idle);
        assert_eq!(main.count(|c| &c.alive), 0);
        assert!(main.engine.shared.note.lock().as_deref().unwrap_or("").contains("coupée"), "{:?}", main.engine.shared.note.lock());
    }
}
