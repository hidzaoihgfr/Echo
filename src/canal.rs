//! Liaison chiffrée entre les deux PC, sur le réseau de la maison.
//!
//! La première fois, un code à six chiffres affiché par le deuxième écran est tapé sur l'ordinateur principal.
//! Il ne circule jamais : les deux PC prouvent qu'ils le connaissent (SPAKE2), et un seul essai est permis par code.
//! Ils gardent ensuite un secret commun, et se reconnaissent sans code. Tout le reste est chiffré (Noise).
use anyhow::{anyhow, bail, Context, Result};
use blake2::{Blake2s256, Digest};
use serde::{Deserialize, Serialize};
use snow::StatelessTransportState;
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

/// À changer dès que deux versions ne se comprennent plus.
pub const VERSION: u32 = 1;
const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
/// Un paquet chiffré tient dans 65 535 octets, sceau de 16 octets compris.
const PACKET: usize = 65_535;
const PIECE: usize = PACKET - 16;
/// Un message plus gros est refusé : une image compressée n'approche jamais cette taille.
const LONGEST: usize = 32 * 1024 * 1024;
const STEP: Duration = Duration::from_secs(10);
/// Temps laissé pour taper le code.
pub const TYPING: Duration = Duration::from_secs(180);

pub type Secret = [u8; 32];

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("le système ne fournit plus de hasard");
    b
}

/// Six chiffres, tous équiprobables.
pub fn new_code() -> String {
    loop {
        let n = u32::from_le_bytes(random::<4>());
        // Écarte la fin de l'intervalle, qui favoriserait certains codes.
        if n < 4_294_000_000 {
            return format!("{:06}", n % 1_000_000);
        }
    }
}

/// Garde les chiffres : « 123 456 » et « 123-456 » conviennent aussi.
pub fn tidy_code(s: &str) -> Option<String> {
    let d: String = s.chars().filter(char::is_ascii_digit).collect();
    (d.len() == 6).then_some(d)
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Hello {
    v: u32,
    id: String,
    name: String,
    /// Première liaison : le code sera demandé.
    pair: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Welcome {
    ok: bool,
    id: String,
    name: String,
    /// inconnu · occupe · version
    why: String,
}

/// L'autre PC, tel qu'il s'est présenté.
#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    pub id: String,
    pub name: String,
}

/// Pourquoi une liaison n'a pas abouti.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// L'autre PC ne nous connaît pas (ou plus) : il faut un code.
    Unknown,
    Busy,
    Version,
    WrongCode,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Refusal::Unknown => "L'autre PC ne reconnaît pas celui-ci. Un code va être demandé.",
            Refusal::Busy => "L'autre PC sert déjà de deuxième écran.",
            Refusal::Version => "Les deux PC n'ont pas la même version d'Écho.",
            Refusal::WrongCode => "Ce code n'est pas le bon. Un nouveau code va s'afficher.",
        })
    }
}
impl std::error::Error for Refusal {}

// ---------------- Avant le chiffrement : petits blocs précédés de leur taille ----------------

fn put(s: &mut TcpStream, b: &[u8]) -> Result<()> {
    let n = u16::try_from(b.len()).context("bloc trop long")?;
    let mut all = n.to_be_bytes().to_vec();
    all.extend_from_slice(b);
    s.write_all(&all)?;
    Ok(())
}

fn take(s: &mut TcpStream, buf: &mut Vec<u8>) -> Result<()> {
    let mut n = [0u8; 2];
    s.read_exact(&mut n)?;
    buf.resize(u16::from_be_bytes(n) as usize, 0);
    s.read_exact(buf)?;
    Ok(())
}

fn put_json(s: &mut TcpStream, v: &impl Serialize) -> Result<()> {
    put(s, &serde_json::to_vec(v)?)
}
fn take_json<T: for<'a> Deserialize<'a>>(s: &mut TcpStream) -> Result<T> {
    let mut b = vec![];
    take(s, &mut b)?;
    serde_json::from_slice(&b).context("réponse incompréhensible : est-ce bien Écho ?")
}

fn key_from(parts: &[&[u8]]) -> Secret {
    let mut h = Blake2s256::new();
    for p in parts {
        h.update((p.len() as u32).to_le_bytes());
        h.update(p);
    }
    h.finalize().into()
}

// ---------------- Poignée de main ----------------

fn prologue(client: &str, server: &str) -> Vec<u8> {
    key_from(&[b"echo-liaison-1", client.as_bytes(), server.as_bytes()]).to_vec()
}

fn seal(mut s: TcpStream, client: bool, secret: &Secret, prologue: &[u8]) -> Result<Link> {
    let b = snow::Builder::new(PATTERN.parse().expect("motif connu")).psk(0, secret)?.prologue(prologue)?;
    let mut hs = if client { b.build_initiator()? } else { b.build_responder()? };
    let (mut out, mut inp) = (vec![0u8; PACKET], vec![]);
    if client {
        let n = hs.write_message(&[], &mut out)?;
        put(&mut s, &out[..n])?;
        // L'autre PC raccroche s'il n'a pas le même secret.
        take(&mut s, &mut inp).map_err(|_| Refusal::WrongCode)?;
        hs.read_message(&inp, &mut out).map_err(|_| Refusal::WrongCode)?;
    } else {
        take(&mut s, &mut inp)?;
        hs.read_message(&inp, &mut out).map_err(|_| Refusal::WrongCode)?;
        let n = hs.write_message(&[], &mut out)?;
        put(&mut s, &out[..n])?;
    }
    s.set_read_timeout(None)?;
    let noise = Arc::new(hs.into_stateless_transport_mode()?);
    Ok(Link { reader: Reader { s: s.try_clone()?, noise: noise.clone(), nonce: 0, packet: vec![], plain: vec![], at: 0 }, writer: Writer { s, noise, nonce: 0, packet: vec![0; PACKET + 2], bytes: 0 } })
}

/// Côté ordinateur principal. `secret` : celui gardé pour ce PC, s'il est déjà connu.
/// `ask_code` : demande à l'utilisateur le code affiché par l'autre PC ; `None` s'il abandonne.
pub fn call(mut s: TcpStream, me: &Peer, secret: Option<Secret>, ask_code: impl FnOnce(&Peer) -> Option<String>) -> Result<(Link, Peer, Option<Secret>)> {
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(STEP))?;
    put_json(&mut s, &Hello { v: VERSION, id: me.id.clone(), name: me.name.clone(), pair: secret.is_none() })?;
    let w: Welcome = take_json(&mut s)?;
    if !w.ok {
        return Err(match w.why.as_str() {
            "inconnu" => Refusal::Unknown,
            "version" => Refusal::Version,
            _ => Refusal::Busy,
        }
        .into());
    }
    let peer = Peer { id: w.id, name: w.name };
    let pro = prologue(&me.id, &peer.id);
    if let Some(k) = secret {
        let link = seal(s, true, &k, &pro)?;
        return Ok((link, peer, None));
    }
    let code = ask_code(&peer).ok_or_else(|| anyhow!("Liaison abandonnée."))?;
    let (state, mine) = Spake2::<Ed25519Group>::start_a(&Password::new(code.as_bytes()), &Identity::new(me.id.as_bytes()), &Identity::new(peer.id.as_bytes()));
    put(&mut s, &mine)?;
    let mut theirs = vec![];
    take(&mut s, &mut theirs)?;
    let shared = state.finish(&theirs).map_err(|_| Refusal::WrongCode)?;
    let mut link = seal(s, true, &key_from(&[b"echo-code-1", &shared]), &pro)?;
    // Le secret gardé est tiré au hasard : il ne doit rien au code, qui est court.
    let k: Secret = random();
    link.writer.send(Kind::Secret, &[&k])?;
    Ok((link, peer, Some(k)))
}

/// Côté deuxième écran. `busy` : ce PC doit-il attendre ? `known` : secret gardé pour lui, s'il y en a un.
/// `show_code` : affiche le code à taper sur l'autre PC.
pub fn answer(mut s: TcpStream, me: &Peer, busy: impl FnOnce(&str) -> bool, known: impl FnOnce(&str) -> Option<Secret>, show_code: impl FnOnce(&Peer, &str)) -> Result<(Link, Peer, Option<Secret>)> {
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(STEP))?;
    let h: Hello = take_json(&mut s)?;
    let peer = Peer { id: h.id, name: h.name.chars().filter(|c| !c.is_control()).take(40).collect() };
    let secret = if h.pair { None } else { known(&peer.id) };
    let why = if h.v != VERSION {
        "version"
    } else if busy(&peer.id) {
        "occupe"
    } else if !h.pair && secret.is_none() {
        "inconnu"
    } else {
        ""
    };
    put_json(&mut s, &Welcome { ok: why.is_empty(), id: me.id.clone(), name: me.name.clone(), why: why.into() })?;
    if !why.is_empty() {
        bail!("liaison refusée : {why}");
    }
    let pro = prologue(&peer.id, &me.id);
    if let Some(k) = secret {
        let link = seal(s, false, &k, &pro)?;
        return Ok((link, peer, None));
    }
    let code = new_code();
    show_code(&peer, &code);
    let (state, mine) = Spake2::<Ed25519Group>::start_b(&Password::new(code.as_bytes()), &Identity::new(peer.id.as_bytes()), &Identity::new(me.id.as_bytes()));
    s.set_read_timeout(Some(TYPING))?;
    let mut theirs = vec![];
    take(&mut s, &mut theirs)?;
    s.set_read_timeout(Some(STEP))?;
    put(&mut s, &mine)?;
    let shared = state.finish(&theirs).map_err(|_| Refusal::WrongCode)?;
    let mut link = seal(s, false, &key_from(&[b"echo-code-1", &shared]), &pro)?;
    link.reader.set_timeout(Some(STEP))?;
    let (kind, body) = link.reader.next()?;
    let k: Secret = body.try_into().ok().filter(|_| kind == Kind::Secret).ok_or_else(|| anyhow!("secret attendu"))?;
    link.reader.set_timeout(None)?;
    Ok((link, peer, Some(k)))
}

// ---------------- Messages chiffrés ----------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Secret = 1,
    /// Deuxième écran → principal : sa taille.
    Screen = 2,
    /// Principal → deuxième écran : taille et compression choisies.
    Start = 3,
    Frame = 4,
    Ping = 5,
    Pong = 6,
    Stats = 7,
    /// Le deuxième écran a besoin d'une image complète.
    Refresh = 8,
    Bye = 9,
    /// Le deuxième écran a reçu cette image.
    Ack = 10,
}

impl Kind {
    fn from(b: u8) -> Option<Kind> {
        use Kind::*;
        [Secret, Screen, Start, Frame, Ping, Pong, Stats, Refresh, Bye, Ack].into_iter().find(|k| *k as u8 == b)
    }
}

pub struct Link {
    pub reader: Reader,
    pub writer: Writer,
}

pub struct Writer {
    s: TcpStream,
    noise: Arc<StatelessTransportState>,
    nonce: u64,
    packet: Vec<u8>,
    /// Octets envoyés depuis le début.
    pub bytes: u64,
}

impl Writer {
    /// Envoie un message, fait de plusieurs morceaux mis bout à bout.
    pub fn send(&mut self, kind: Kind, parts: &[&[u8]]) -> Result<()> {
        let total: usize = parts.iter().map(|p| p.len()).sum();
        if total > LONGEST {
            bail!("message trop long");
        }
        let mut plain = Vec::with_capacity(total + 5);
        plain.extend_from_slice(&(total as u32).to_le_bytes());
        plain.push(kind as u8);
        parts.iter().for_each(|p| plain.extend_from_slice(p));
        for piece in plain.chunks(PIECE) {
            let n = self.noise.write_message(self.nonce, piece, &mut self.packet[2..])?;
            self.nonce += 1;
            self.packet[..2].copy_from_slice(&(n as u16).to_be_bytes());
            self.s.write_all(&self.packet[..n + 2])?;
            self.bytes += n as u64 + 2;
        }
        Ok(())
    }

    pub fn json(&mut self, kind: Kind, v: &impl Serialize) -> Result<()> {
        self.send(kind, &[&serde_json::to_vec(v)?])
    }

    /// Dit au revoir. Le lecteur continue un instant : l'autre PC peut ainsi finir proprement, lui aussi.
    pub fn goodbye(&mut self) {
        let _ = self.s.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = self.send(Kind::Bye, &[]);
        let _ = self.s.shutdown(std::net::Shutdown::Write);
        let _ = self.s.set_read_timeout(Some(Duration::from_secs(1)));
    }
}

pub struct Reader {
    s: TcpStream,
    noise: Arc<StatelessTransportState>,
    nonce: u64,
    packet: Vec<u8>,
    plain: Vec<u8>,
    at: usize,
}

impl Reader {
    pub fn set_timeout(&self, t: Option<Duration>) -> Result<()> {
        Ok(self.s.set_read_timeout(t)?)
    }

    fn fill(&mut self) -> Result<()> {
        take(&mut self.s, &mut self.packet)?;
        if self.at > 0 {
            self.plain.drain(..self.at);
            self.at = 0;
        }
        let from = self.plain.len();
        self.plain.resize(from + self.packet.len(), 0);
        let n = self.noise.read_message(self.nonce, &self.packet, &mut self.plain[from..])?;
        self.nonce += 1;
        self.plain.truncate(from + n);
        Ok(())
    }

    /// Message suivant. Une erreur est définitive : la liaison est à refaire.
    pub fn next(&mut self) -> Result<(Kind, Vec<u8>)> {
        while self.plain.len() - self.at < 5 {
            self.fill()?;
        }
        let head = &self.plain[self.at..];
        let total = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind = Kind::from(head[4]).ok_or_else(|| anyhow!("message inconnu"))?;
        if total > LONGEST {
            bail!("message trop long");
        }
        while self.plain.len() - self.at < 5 + total {
            self.fill()?;
        }
        let body = self.plain[self.at + 5..self.at + 5 + total].to_vec();
        self.at += 5 + total;
        Ok((kind, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    fn peer(id: &str) -> Peer {
        Peer { id: id.into(), name: format!("PC {id}") }
    }

    type Done = Result<(Link, Peer, Option<Secret>)>;

    /// Deux PC sur cette machine. `typed` reçoit le code affiché et renvoie celui qui est tapé.
    fn meet(secrets: (Option<Secret>, Option<Secret>), busy: bool, typed: fn(String) -> Option<String>) -> (Done, Done) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || answer(l.accept().unwrap().0, &peer("b"), move |_| busy, |id| secrets.1.filter(|_| id == "a"), move |_, code| tx.send(code.to_string()).unwrap()));
        let client = call(TcpStream::connect(at).unwrap(), &peer("a"), secrets.0, |_| typed(rx.recv().unwrap()));
        (client, server.join().unwrap())
    }

    fn talk(a: &mut Link, b: &mut Link) {
        // Assez gros pour demander plusieurs paquets, avec un petit message juste derrière.
        let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let copy = big.clone();
        thread::scope(|s| {
            s.spawn(|| {
                a.writer.send(Kind::Frame, &[&[1, 2], &big]).unwrap();
                a.writer.send(Kind::Bye, &[]).unwrap();
            });
            let (k, body) = b.reader.next().unwrap();
            assert!(k == Kind::Frame && body[..2] == [1, 2] && body[2..] == copy[..]);
            assert_eq!(b.reader.next().unwrap(), (Kind::Bye, vec![]));
        });
        b.writer.send(Kind::Pong, &[b"ok"]).unwrap();
        assert_eq!(a.reader.next().unwrap(), (Kind::Pong, b"ok".to_vec()));
    }

    #[test]
    fn pairs_with_the_code_then_without() {
        let (c, s) = meet((None, None), false, |code| tidy_code(&format!("{} {}", &code[..3], &code[3..])));
        let ((mut c, pc, kc), (mut s, ps, ks)) = (c.unwrap(), s.unwrap());
        assert_eq!((pc, ps), (peer("b"), peer("a")));
        assert!(kc.is_some() && kc == ks);
        talk(&mut c, &mut s);

        let (c, s) = meet((kc, ks), false, |_| panic!("aucun code attendu"));
        let ((mut c, _, a), (mut s, _, b)) = (c.unwrap(), s.unwrap());
        assert!(a.is_none() && b.is_none());
        talk(&mut c, &mut s);
        talk(&mut s, &mut c);
    }

    fn why(r: Done) -> Refusal {
        r.map(|_| ()).unwrap_err().downcast::<Refusal>().unwrap()
    }

    #[test]
    fn refuses_a_wrong_code_and_strangers() {
        let (c, s) = meet((None, None), false, |code| Some(if code == "000000" { "000001".into() } else { "000000".into() }));
        assert_eq!((why(c), why(s)), (Refusal::WrongCode, Refusal::WrongCode));
        // Secrets différents : l'un des deux a été réinstallé.
        let (c, s) = meet((Some([1; 32]), Some([2; 32])), false, |_| None);
        assert_eq!((why(c), why(s)), (Refusal::WrongCode, Refusal::WrongCode));
        let (c, _) = meet((Some([1; 32]), None), false, |_| None);
        assert_eq!(why(c), Refusal::Unknown);
        let (c, _) = meet((None, None), true, |_| None);
        assert_eq!(why(c), Refusal::Busy);
    }

    #[test]
    fn codes_have_six_digits() {
        assert!((0..200).all(|_| tidy_code(&new_code()).is_some()));
        assert_eq!(tidy_code(" 12 34-56 ").as_deref(), Some("123456"));
        assert!(tidy_code("12345").is_none() && tidy_code("1234567").is_none());
    }
}
