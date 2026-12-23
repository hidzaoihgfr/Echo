//! Une séance : l'ordinateur principal envoie son écran virtuel, le portable l'affiche.
//!
//! Tout est fait pour que le retard ne s'accumule pas. Le portable accuse réception de chaque image ; s'il en manque
//! plusieurs, l'ordinateur principal attend, puis repart de l'image la plus récente. Les images sautées ne sont
//! jamais compressées, donc rien ne se dégrade. Si ça se répète, la qualité baisse un peu ; elle remonte ensuite.
use crate::canal::{Kind, Link, Reader, Writer};
use crate::temps::{now_us, Offset};
use anyhow::{bail, Result};
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Images parties dont le portable n'a pas encore accusé réception.
const FLYING: u32 = 3;
/// Sans nouvelles de l'autre PC depuis ce délai, la séance est perdue.
const SILENCE: Duration = Duration::from_secs(6);
/// Assez souvent pour que le Wi-Fi ne s'assoupisse pas entre deux images.
const PING_EVERY: Duration = Duration::from_millis(100);

/// Débit, en bits par seconde.
pub const START_RATE: u32 = 20_000_000;
const MIN_RATE: u32 = 3_000_000;
pub const MAX_RATE: u32 = 40_000_000;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub w: u32,
    pub h: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Start {
    pub w: u32,
    pub h: u32,
    /// Qui compresse l'image, affiché dans les mesures.
    pub encoder: String,
}

/// Mesures de la dernière seconde.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Stats {
    /// Images affichées.
    pub fps: f32,
    /// Retard moyen et pire retard, de l'affichage sur l'écran virtuel à l'affichage sur le portable, en ms.
    pub delay: Option<f32>,
    pub worst: Option<f32>,
    /// Aller-retour du réseau, en ms.
    pub trip: Option<f32>,
    pub mbps: f32,
    pub encoder: String,
    pub decoder: String,
    pub w: u32,
    pub h: u32,
}

/// Arrête la séance depuis un autre endroit du programme.
#[derive(Clone, Default)]
pub struct Stop {
    own: Arc<AtomicBool>,
    above: Option<Arc<AtomicBool>>,
}
impl Stop {
    pub fn now(&self) {
        self.own.store(true, Ordering::Relaxed);
    }
    pub fn asked(&self) -> bool {
        self.own.load(Ordering::Relaxed) || self.above.as_ref().map(|a| a.load(Ordering::Relaxed)).unwrap_or(false)
    }
    /// Pour une seule liaison : arrêter l'ensemble l'arrête, mais pas l'inverse.
    pub fn child(&self) -> Stop {
        Stop { own: Default::default(), above: Some(self.own.clone()) }
    }
}

/// Qui a mis fin à la séance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// Ce PC : fenêtre fermée, ou arrêt demandé.
    Here,
    /// L'autre PC a dit au revoir.
    There,
}

/// Fin de la lecture. Une coupure qui suit notre propre au revoir n'est pas une erreur.
fn ended(r: Result<()>, stop: &Stop) -> Result<End> {
    let ours = stop.asked();
    stop.now();
    if ours { Ok(End::Here) } else { r.map(|_| End::There) }
}

// ---------------- Ordinateur principal ----------------

pub struct Picture {
    pub data: Vec<u8>,
    /// Date d'affichage sur l'écran virtuel. 0 : image renvoyée sans que rien n'ait bougé, à ne pas mesurer.
    pub shown: i64,
}

pub enum Next {
    /// Rien n'a bougé.
    Still,
    Picture(Picture),
    /// L'écran virtuel a changé de taille : le portable doit s'y préparer.
    Resized,
}

/// L'écran virtuel, capturé et compressé.
pub trait Source {
    fn next(&mut self, wait: Duration, complete: bool) -> Result<Next>;
    fn set_rate(&mut self, bits: u32);
    fn start(&self) -> Start;
}

#[derive(Default)]
struct Arrivals {
    seq: u32,
}

/// Écran virtuel gardé d'une liaison à l'autre : une coupure du Wi-Fi ne renvoie pas les fenêtres sur l'autre écran.
#[derive(Default)]
pub struct Kept(Option<(Screen, Box<dyn Source>)>);

/// Envoie l'écran jusqu'à la fin de la séance. L'écran virtuel reste dans `kept`.
pub fn send(link: Link, kept: &mut Kept, open: impl FnOnce(Screen) -> Result<Box<dyn Source>>, live: Arc<Mutex<Stats>>, stop: Stop) -> Result<End> {
    let Link { mut reader, writer } = link;
    reader.set_timeout(Some(SILENCE))?;
    let (kind, body) = reader.next()?;
    if kind != Kind::Screen {
        bail!("Le deuxième écran n'a pas donné sa taille.");
    }
    let want: Screen = serde_json::from_slice(&body)?;
    if kept.0.as_ref().map(|(s, _)| *s == want).unwrap_or(false) {
        kept.0.as_mut().unwrap().1.set_rate(START_RATE);
    } else {
        // L'ancien écran est retiré avant d'en ouvrir un autre.
        kept.0 = None;
        kept.0 = Some((want, open(want)?));
    }
    let source = &mut *kept.0.as_mut().unwrap().1;
    let writer = Arc::new(Mutex::new(writer));
    writer.lock().json(Kind::Start, &source.start())?;

    let complete = Arc::new(AtomicBool::new(true));
    let arrived = Arc::new((Mutex::new(Arrivals::default()), Condvar::new()));
    let (w, c, a, l, s) = (writer.clone(), complete.clone(), arrived.clone(), live.clone(), stop.clone());
    let ears = std::thread::spawn(move || {
        let r = ended(listen(reader, &w, &c, &a, &l), &s);
        a.1.notify_all();
        r
    });

    let r = pump(source, &writer, &complete, &arrived, &stop);
    stop.now();
    writer.lock().goodbye();
    let heard = ears.join().unwrap_or(Ok(End::Here));
    // La raison de la coupure est chez celui qui l'a vue en premier.
    r.and(heard)
}

fn listen(mut reader: Reader, writer: &Mutex<Writer>, complete: &AtomicBool, arrived: &(Mutex<Arrivals>, Condvar), live: &Mutex<Stats>) -> Result<()> {
    loop {
        let (kind, body) = reader.next()?;
        match kind {
            Kind::Ping => writer.lock().send(Kind::Pong, &[&body, &now_us().to_le_bytes()])?,
            Kind::Ack if body.len() == 4 => {
                arrived.0.lock().seq = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
                arrived.1.notify_all();
            }
            Kind::Refresh => complete.store(true, Ordering::Relaxed),
            Kind::Stats => *live.lock() = serde_json::from_slice(&body)?,
            Kind::Bye => return Ok(()),
            _ => {}
        }
    }
}

fn pump(source: &mut dyn Source, writer: &Mutex<Writer>, complete: &AtomicBool, arrived: &(Mutex<Arrivals>, Condvar), stop: &Stop) -> Result<()> {
    let mut seq = 0u32;
    let mut rate = Rate::default();
    while !stop.asked() {
        // Le réseau est en retard : on attend, la prochaine image sera la plus récente.
        let mut waited = false;
        {
            let mut a = arrived.0.lock();
            while seq.wrapping_sub(a.seq) >= FLYING && !stop.asked() {
                waited = true;
                arrived.1.wait_for(&mut a, Duration::from_millis(100));
            }
        }
        if let Some(bits) = rate.seen(waited, Instant::now()) {
            source.set_rate(bits);
        }
        let whole = complete.swap(false, Ordering::Relaxed);
        match source.next(Duration::from_millis(100), whole)? {
            Next::Still => {
                if whole {
                    complete.store(true, Ordering::Relaxed);
                }
            }
            Next::Resized => {
                writer.lock().json(Kind::Start, &source.start())?;
                complete.store(true, Ordering::Relaxed);
            }
            Next::Picture(p) => {
                seq = seq.wrapping_add(1);
                writer.lock().send(Kind::Frame, &[&seq.to_le_bytes(), &p.shown.to_le_bytes(), &p.data])?;
            }
        }
    }
    Ok(())
}

/// Adapte le débit au réseau : baisse vite, remonte doucement.
struct Rate {
    bits: u32,
    /// Images qui ont dû attendre le réseau, et images en tout, depuis `since`.
    late: u32,
    all: u32,
    since: Instant,
    calm: u32,
}

impl Default for Rate {
    fn default() -> Self {
        Rate { bits: START_RATE, late: 0, all: 0, since: Instant::now(), calm: 0 }
    }
}

impl Rate {
    fn seen(&mut self, late: bool, now: Instant) -> Option<u32> {
        self.all += 1;
        self.late += late as u32;
        if now.duration_since(self.since) < Duration::from_secs(1) {
            return None;
        }
        let (late, all) = (self.late, self.all);
        (self.late, self.all, self.since) = (0, 0, now);
        let old = self.bits;
        // Une attente isolée est normale en Wi-Fi.
        if late >= 3 && late * 5 >= all {
            self.bits = (self.bits / 4 * 3).max(MIN_RATE);
            self.calm = 0;
        } else if late == 0 {
            self.calm += 1;
            if self.calm >= 5 {
                self.bits = (self.bits / 8 * 9).min(MAX_RATE);
                self.calm = 3;
            }
        }
        (self.bits != old).then_some(self.bits)
    }
}

// ---------------- Deuxième écran ----------------

/// Réveille la fenêtre quand une image arrive.
pub trait Bell: Send + Sync {
    fn ring(&self);
}

/// Fenêtre qui affiche les images.
pub trait View {
    /// Attend une image ou un événement de la fenêtre. `false` : l'utilisateur a fermé.
    fn wait(&mut self, time: Duration) -> bool;
    fn bell(&self) -> Arc<dyn Bell>;
    /// Prépare une nouvelle taille d'image.
    fn start(&mut self, s: &Start) -> Result<()>;
    /// Qui décompresse, pour les mesures.
    fn decoder(&self) -> String;
    /// Message par-dessus la dernière image (liaison coupée…). `None` : tout va bien.
    fn say(&mut self, text: Option<&str>);
    /// Décompresse, et affiche si `visible`. Renvoie l'âge de l'image affichée, en images : 0 si c'est bien celle-ci,
    /// 1 si le décompresseur en retient une… `None` si rien n'a été affiché.
    fn show(&mut self, data: &[u8], visible: bool) -> Result<Option<usize>>;
    fn stats(&mut self, s: &Stats);
}

enum Item {
    Start(Start),
    /// (numéro, date d'affichage sur l'écran virtuel, image compressée)
    Frame([u8; 4], i64, Vec<u8>),
}

#[derive(Default)]
struct Inbox {
    items: VecDeque<Item>,
    bytes: u64,
    offset: Offset,
}

/// Affiche l'écran de l'autre PC jusqu'à la fin de la séance.
pub fn receive(link: Link, screen: Screen, view: &mut dyn View, live: Arc<Mutex<Stats>>, stop: Stop) -> Result<End> {
    let Link { reader, mut writer } = link;
    reader.set_timeout(Some(SILENCE))?;
    writer.json(Kind::Screen, &screen)?;
    let writer = Arc::new(Mutex::new(writer));
    let inbox = Arc::new(Mutex::new(Inbox::default()));
    let (i, bell, s) = (inbox.clone(), view.bell(), stop.clone());
    let ears = std::thread::spawn(move || {
        let r = ended(collect(reader, &i, &*bell), &s);
        bell.ring();
        r
    });

    let r = display(view, &writer, &inbox, &live, &stop);
    stop.now();
    writer.lock().goodbye();
    let heard = ears.join().unwrap_or(Ok(End::Here));
    r.and(heard)
}

fn collect(mut reader: Reader, inbox: &Mutex<Inbox>, bell: &dyn Bell) -> Result<()> {
    loop {
        let (kind, mut body) = reader.next()?;
        match kind {
            Kind::Start => inbox.lock().items.push_back(Item::Start(serde_json::from_slice(&body)?)),
            Kind::Frame => {
                if body.len() < 12 {
                    bail!("image incomplète");
                }
                let seq = [body[0], body[1], body[2], body[3]];
                let shown = i64::from_le_bytes(body[4..12].try_into().unwrap());
                let mut b = inbox.lock();
                b.bytes += body.len() as u64;
                b.items.push_back(Item::Frame(seq, shown, body.split_off(12)));
            }
            Kind::Pong if body.len() == 16 => {
                let at = |i: usize| i64::from_le_bytes(body[i..i + 8].try_into().unwrap());
                inbox.lock().offset.add(at(0), at(8), now_us());
                continue;
            }
            Kind::Bye => return Ok(()),
            _ => continue,
        }
        bell.ring();
    }
}

fn display(view: &mut dyn View, writer: &Mutex<Writer>, inbox: &Mutex<Inbox>, live: &Mutex<Stats>, stop: &Stop) -> Result<()> {
    let mut stats = Stats::default();
    let mut pinged = Instant::now() - PING_EVERY;
    let mut since = Instant::now();
    let (mut shown, mut delays) = (0u32, Vec::<f32>::new());
    // Dates des dernières images reçues, la plus récente en premier.
    let mut dates = VecDeque::<i64>::new();
    let mut asked = Instant::now() - Duration::from_secs(1);
    let mut ready = false;
    while !stop.asked() {
        if !view.wait(Duration::from_millis(100)) {
            return Ok(());
        }
        if pinged.elapsed() >= PING_EVERY {
            pinged = Instant::now();
            writer.lock().send(Kind::Ping, &[&now_us().to_le_bytes()])?;
        }
        // Ce qui est arrivé jusqu'ici, et pas plus : la fenêtre doit rester réactive même si les images s'enchaînent.
        let mut batch = std::mem::take(&mut inbox.lock().items);
        while let Some(item) = batch.pop_front() {
            // Tout est décompressé, mais seule la dernière image reçue est affichée : le retard se rattrape.
            let last = batch.is_empty();
            match item {
                Item::Start(s) => {
                    view.start(&s)?;
                    (stats.encoder, stats.w, stats.h) = (s.encoder, s.w, s.h);
                    ready = true;
                }
                Item::Frame(seq, at, data) => {
                    dates.push_front(at);
                    dates.truncate(32);
                    match if ready { view.show(&data, last) } else { Ok(None) } {
                        Ok(Some(age)) => {
                            shown += 1;
                            let now = now_us();
                            let at = dates.get(age).copied().unwrap_or(0);
                            if let Some(o) = inbox.lock().offset.get().filter(|_| at != 0) {
                                delays.push(((now + o - at) as f32 / 1000.0).max(0.0));
                            }
                        }
                        Ok(None) => {}
                        Err(e) => {
                            // Une image abîmée : une image complète remet tout d'aplomb.
                            if asked.elapsed() > Duration::from_millis(500) {
                                asked = Instant::now();
                                crate::journal!("image illisible : {e:#}");
                                writer.lock().send(Kind::Refresh, &[])?;
                            }
                        }
                    }
                    // Une fois l'image traitée, et pas seulement reçue : un portable trop lent freine aussi l'envoi.
                    writer.lock().send(Kind::Ack, &[&seq])?;
                }
            }
        }
        let t = since.elapsed().as_secs_f32();
        if t >= 1.0 {
            let (bytes, trip) = {
                let mut b = inbox.lock();
                (std::mem::take(&mut b.bytes), b.offset.trip())
            };
            stats.decoder = view.decoder();
            stats.fps = shown as f32 / t;
            stats.mbps = bytes as f32 * 8.0 / 1e6 / t;
            stats.trip = trip.map(|t| t as f32 / 1000.0);
            stats.delay = (!delays.is_empty()).then(|| delays.iter().sum::<f32>() / delays.len() as f32);
            stats.worst = delays.iter().copied().reduce(f32::max);
            (since, shown) = (Instant::now(), 0);
            delays.clear();
            view.stats(&stats);
            *live.lock() = stats.clone();
            writer.lock().json(Kind::Stats, &stats)?;
        }
    }
    Ok(())
}

fn io_kind(e: &anyhow::Error) -> Option<std::io::ErrorKind> {
    e.chain().find_map(|c| c.downcast_ref::<std::io::Error>()).map(|e| e.kind())
}

/// Le réseau a lâché, et rien d'autre : il peut revenir.
pub fn is_cut(e: &anyhow::Error) -> bool {
    io_kind(e).is_some()
}

/// Message clair pour l'utilisateur quand une séance s'arrête toute seule.
pub fn explain(e: &anyhow::Error) -> String {
    match io_kind(e) {
        Some(std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => "L'autre PC ne répond plus.".into(),
        Some(std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::BrokenPipe) => "La liaison avec l'autre PC a été coupée.".into(),
        Some(std::io::ErrorKind::ConnectionRefused) => "Écho n'est pas ouvert sur l'autre PC, ou n'y attend pas de liaison.".into(),
        _ => format!("{e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canal::{answer, call, Peer};
    use anyhow::anyhow;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicU32;

    type Count = Arc<AtomicU32>;

    #[derive(Default)]
    struct Flag(Mutex<bool>, Condvar);
    impl Bell for Flag {
        fn ring(&self) {
            *self.0.lock() = true;
            self.1.notify_all();
        }
    }

    /// Faux écran : une image toutes les 10 ms, numérotée, puis change de taille.
    struct Fake {
        n: u32,
        rates: Arc<Mutex<Vec<u32>>>,
        whole: Count,
        size: usize,
    }
    impl Source for Fake {
        fn next(&mut self, _: Duration, complete: bool) -> Result<Next> {
            std::thread::sleep(Duration::from_millis(10));
            self.n += 1;
            if complete {
                self.whole.fetch_add(1, Ordering::Relaxed);
            }
            if self.n == 40 {
                return Ok(Next::Resized);
            }
            let mut data = vec![complete as u8; self.size];
            data[..4].copy_from_slice(&self.n.to_le_bytes());
            Ok(Next::Picture(Picture { data, shown: now_us() }))
        }
        fn set_rate(&mut self, bits: u32) {
            self.rates.lock().push(bits);
        }
        fn start(&self) -> Start {
            Start { w: 1920, h: if self.n < 40 { 1080 } else { 1200 }, encoder: "faux".into() }
        }
    }

    struct Eyes {
        bell: Arc<Flag>,
        starts: Vec<u32>,
        seen: Vec<u32>,
        slow: Duration,
        until: Instant,
        broken: bool,
        last: Stats,
    }
    impl View for Eyes {
        fn wait(&mut self, time: Duration) -> bool {
            let mut b = self.bell.0.lock();
            if !*b {
                self.bell.1.wait_for(&mut b, time);
            }
            *b = false;
            Instant::now() < self.until
        }
        fn bell(&self) -> Arc<dyn Bell> {
            self.bell.clone()
        }
        fn start(&mut self, s: &Start) -> Result<()> {
            self.starts.push(s.h);
            Ok(())
        }
        fn decoder(&self) -> String {
            "faux".into()
        }
        fn say(&mut self, _: Option<&str>) {}
        fn show(&mut self, data: &[u8], visible: bool) -> Result<Option<usize>> {
            std::thread::sleep(self.slow);
            self.seen.push(u32::from_le_bytes(data[..4].try_into().unwrap()));
            if std::mem::take(&mut self.broken) {
                bail!("abîmée");
            }
            Ok(visible.then_some(0))
        }
        fn stats(&mut self, s: &Stats) {
            self.last = s.clone();
        }
    }

    fn links() -> (Link, Link) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let p = |id: &str| Peer { id: id.into(), name: id.into() };
        let s = std::thread::spawn(move || answer(l.accept().unwrap().0, &p("b"), |_| false, |_| Some([9; 32]), |_, _| {}).unwrap().0);
        let c = call(TcpStream::connect(at).unwrap(), &p("a"), Some([9; 32]), |_| None).unwrap().0;
        (c, s.join().unwrap())
    }

    #[test]
    fn shows_every_picture_and_measures_the_delay() {
        let (c, s) = links();
        let (rates, whole, live) = (Arc::new(Mutex::new(vec![])), Count::default(), Arc::new(Mutex::new(Stats::default())));
        let fake = Fake { n: 0, rates: rates.clone(), whole: whole.clone(), size: 60_000 };
        let l = live.clone();
        let main = std::thread::spawn(move || {
            send(c, &mut Kept::default(), |s| {
                assert_eq!(s, Screen { w: 1920, h: 1200 });
                Ok(Box::new(fake))
            }, l, Stop::default())
        });
        let mut eyes = Eyes { bell: Default::default(), starts: vec![], seen: vec![], slow: Duration::ZERO, until: Instant::now() + Duration::from_millis(2600), broken: true, last: Stats::default() };
        assert_eq!(receive(s, Screen { w: 1920, h: 1200 }, &mut eyes, Default::default(), Stop::default()).unwrap(), End::Here);
        assert_eq!(main.join().unwrap().unwrap(), End::There);
        assert_eq!(eyes.starts, [1080, 1200]);
        // Aucune image perdue ni dans le désordre : la numéro 40 était le changement de taille.
        assert!(eyes.seen.windows(2).all(|w| w[1] == w[0] + 1 || (w[0], w[1]) == (39, 41)), "{:?}", eyes.seen);
        assert!(eyes.seen.len() > 150, "{}", eyes.seen.len());
        // Complètes : la première, après l'image abîmée, après le changement de taille.
        assert_eq!(whole.load(Ordering::Relaxed), 3);
        let got = live.lock().clone();
        assert!(got.fps > 50.0 && got.delay.unwrap() < 20.0 && got.mbps > 20.0 && got.h == 1200, "{got:?}");
        assert!(rates.lock().is_empty());
    }

    #[test]
    fn a_slow_screen_never_piles_up_delay() {
        let (c, s) = links();
        let fake = Fake { n: 41, rates: Default::default(), whole: Default::default(), size: 2_000_000 };
        let main = std::thread::spawn(move || send(c, &mut Kept::default(), |_| Ok(Box::new(fake)), Default::default(), Stop::default()));
        // Chaque image demande 40 ms ici alors qu'il en naît une toutes les 10 ms.
        let mut eyes = Eyes { bell: Default::default(), starts: vec![], seen: vec![], slow: Duration::from_millis(40), until: Instant::now() + Duration::from_millis(3200), broken: false, last: Stats::default() };
        receive(s, Screen { w: 1, h: 1 }, &mut eyes, Default::default(), Stop::default()).unwrap();
        main.join().unwrap().unwrap();
        assert!(eyes.last.delay.is_none() || eyes.last.delay.unwrap() < 1500.0, "{:?}", eyes.last);
    }

    /// Mauvais Wi-Fi : débit limité, et une coupure de 150 ms à chaque seconde.
    fn bad_wifi(from: TcpStream, to: TcpStream, bits: f64) {
        use std::io::{Read, Write};
        let pipe = move |mut a: TcpStream, mut b: TcpStream| {
            std::thread::spawn(move || {
                let (t0, mut free) = (Instant::now(), Instant::now());
                let mut buf = [0u8; 4096];
                while let Ok(n) = a.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    free = free.max(Instant::now()) + Duration::from_secs_f64(n as f64 * 8.0 / bits);
                    let in_second = t0.elapsed().subsec_millis();
                    if in_second < 150 {
                        free += Duration::from_millis(150 - in_second as u64);
                    }
                    std::thread::sleep(free.saturating_duration_since(Instant::now()));
                    if b.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = b.shutdown(std::net::Shutdown::Write);
            });
        };
        pipe(from.try_clone().unwrap(), to.try_clone().unwrap());
        pipe(to, from);
    }

    /// Faux écran très animé : ses images pèsent exactement ce que permet le débit choisi, à 60 par seconde.
    struct Busy {
        bits: Arc<AtomicU32>,
        next: Instant,
    }
    impl Source for Busy {
        fn next(&mut self, _: Duration, _: bool) -> Result<Next> {
            std::thread::sleep(self.next.saturating_duration_since(Instant::now()));
            // Après une attente, on repart de maintenant : pas de rattrapage, comme pour un vrai écran.
            self.next = self.next.max(Instant::now()) + Duration::from_micros(16_667);
            Ok(Next::Picture(Picture { data: vec![7; (self.bits.load(Ordering::Relaxed) / 8 / 60) as usize], shown: now_us() }))
        }
        fn set_rate(&mut self, bits: u32) {
            self.bits.store(bits, Ordering::Relaxed);
        }
        fn start(&self) -> Start {
            Start { w: 1920, h: 1080, encoder: "faux".into() }
        }
    }

    #[test]
    fn stays_fluid_on_a_bad_network() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = TcpListener::bind("127.0.0.1:0").unwrap();
        let (at, via) = (l.local_addr().unwrap(), relay.local_addr().unwrap());
        std::thread::spawn(move || {
            let a = relay.accept().unwrap().0;
            let b = TcpStream::connect(at).unwrap();
            a.set_nodelay(true).unwrap();
            b.set_nodelay(true).unwrap();
            // 12 Mb/s, alors que la séance démarre à 20.
            bad_wifi(a, b, 12e6);
        });
        let p = |id: &str| Peer { id: id.into(), name: id.into() };
        let server = std::thread::spawn(move || answer(l.accept().unwrap().0, &p("b"), |_| false, |_| Some([9; 32]), |_, _| {}).unwrap().0);
        let c = call(TcpStream::connect(via).unwrap(), &p("a"), Some([9; 32]), |_| None).unwrap().0;
        let s = server.join().unwrap();

        let bits = Arc::new(AtomicU32::new(START_RATE));
        let busy = Busy { bits: bits.clone(), next: Instant::now() };
        let main = std::thread::spawn(move || send(c, &mut Kept::default(), |_| Ok(Box::new(busy)), Default::default(), Stop::default()));
        let mut eyes = Eyes { bell: Default::default(), starts: vec![], seen: vec![], slow: Duration::ZERO, until: Instant::now() + Duration::from_millis(9200), broken: false, last: Stats::default() };
        receive(s, Screen { w: 1, h: 1 }, &mut eyes, Default::default(), Stop::default()).unwrap();
        main.join().unwrap().unwrap();
        let (last, bits) = (eyes.last, bits.load(Ordering::Relaxed));
        println!("mauvais Wi-Fi : {last:?}, débit choisi {:.1} Mb/s", bits as f32 / 1e6);
        assert!(bits < 12_000_000, "le débit doit passer sous celui du réseau : {bits}");
        assert!(last.fps > 35.0 && last.delay.unwrap() < 90.0, "{last:?}");
    }

    #[test]
    fn lowers_the_rate_when_the_network_is_late() {
        let mut r = Rate::default();
        let mut now = r.since;
        // Une seconde à 60 images, dont `late` ont attendu le réseau.
        let mut second = |r: &mut Rate, late: u32| {
            let mut out = None;
            for i in 0..60 {
                now += Duration::from_micros(16_667);
                out = r.seen(i < late, now).or(out);
            }
            out
        };
        assert_eq!(second(&mut r, 30), Some(START_RATE / 4 * 3));
        assert!(second(&mut r, 1).is_none(), "une attente isolée ne compte pas");
        let up = (0..40).filter(|_| second(&mut r, 0).is_some()).count();
        assert!(up > 5 && r.bits == MAX_RATE, "{up} {}", r.bits);
        for _ in 0..40 {
            second(&mut r, 60);
        }
        assert_eq!(r.bits, MIN_RATE);
    }

    #[test]
    fn explains_a_cut() {
        let e = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
        assert_eq!(explain(&e), "La liaison avec l'autre PC a été coupée.");
        assert_eq!(explain(&anyhow!("Voilà")), "Voilà");
        assert!(is_cut(&e) && is_cut(&e.context("en route")) && !is_cut(&anyhow!("Voilà")));
    }
}
