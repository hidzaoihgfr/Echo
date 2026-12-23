//! La fenêtre d'Écho : choisir le rôle de ce PC, trouver l'autre, taper le code, suivre la séance.
use crate::app::{Call, Host, Phase, Shared};
use crate::canal::tidy_code;
use crate::config::{pc_name, Config, Role};
use crate::decouverte::{my_addresses, Search, PORT};
use crate::seance::Screen;
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Key, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::net::IpAddr;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

const BACK: Color32 = Color32::from_rgb(13, 14, 19);
const CARD: Color32 = Color32::from_rgb(23, 25, 34);
const HOVER: Color32 = Color32::from_rgb(31, 34, 46);
const LINE: Color32 = Color32::from_rgb(44, 48, 63);
const TEXT: Color32 = Color32::from_rgb(238, 240, 246);
const SOFT: Color32 = Color32::from_rgb(154, 160, 176);
const ACCENT: Color32 = Color32::from_rgb(165, 176, 255);
const WARN: Color32 = Color32::from_rgb(255, 196, 120);

/// Le pilote d'écran virtuel, sur l'ordinateur principal.
enum Driver {
    Missing,
    Ready,
    /// Installation ou retrait en cours.
    Working(&'static str, Receiver<Result<(), String>>),
}

struct App {
    shared: Arc<Shared>,
    host: Option<Host>,
    call: Option<Call>,
    search: Option<Search>,
    driver: Driver,
    typed: String,
    address: String,
    by_hand: bool,
}

pub fn run() {
    crate::journal::open(crate::config::folder());
    crate::journal!("Écho {} ouvert sur {}", env!("CARGO_PKG_VERSION"), pc_name());
    let shared = Shared::new(Config::load());
    let viewport = egui::ViewportBuilder::default().with_title("Écho").with_inner_size([480.0, 540.0]).with_min_inner_size([420.0, 480.0]).with_icon(icon());
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    let r = eframe::run_native(
        "Écho",
        options,
        Box::new(move |cc| {
            style(&cc.egui_ctx);
            Ok(Box::new(App::new(shared)))
        }),
    );
    if let Err(e) = r {
        crate::journal!("la fenêtre n'a pas pu s'ouvrir : {e}");
    }
}

/// Icône de la fenêtre : deux écrans, l'un derrière l'autre.
fn icon() -> egui::IconData {
    let n = 64usize;
    let mut rgba = vec![0u8; n * n * 4];
    let mut fill = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32, c: [u8; 4]| {
        for y in 0..n {
            for x in 0..n {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let (dx, dy) = ((x0 + r - px).max(px - (x1 - r)).max(0.0), (y0 + r - py).max(py - (y1 - r)).max(0.0));
                let a = (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0) * c[3] as f32 / 255.0;
                let i = (y * n + x) * 4;
                let old = rgba[i + 3] as f32 / 255.0;
                let sum = a + old * (1.0 - a);
                if sum > 0.0 {
                    for k in 0..3 {
                        rgba[i + k] = ((c[k] as f32 * a + rgba[i + k] as f32 * old * (1.0 - a)) / sum) as u8;
                    }
                }
                rgba[i + 3] = (sum * 255.0) as u8;
            }
        }
    };
    fill(18.0, 8.0, 62.0, 40.0, 7.0, [90, 99, 168, 255]);
    fill(2.0, 20.0, 48.0, 54.0, 7.0, [13, 14, 19, 255]);
    fill(4.0, 22.0, 46.0, 52.0, 6.0, [165, 176, 255, 255]);
    fill(8.0, 26.0, 42.0, 48.0, 3.0, [23, 25, 34, 255]);
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

fn style(ctx: &egui::Context) {
    // Police de Windows, si elle est là.
    let mut fonts = egui::FontDefinitions::default();
    for (name, file, family) in [("segoe", "segoeui.ttf", FontFamily::Proportional), ("segoe-gras", "seguisb.ttf", FontFamily::Name("gras".into()))] {
        let base = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
        let list = fonts.families.entry(family).or_insert(base);
        if let Ok(b) = std::fs::read(format!("C:\\Windows\\Fonts\\{file}")) {
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(b)));
            list.insert(0, name.into());
        }
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|s| {
        let v = &mut s.visuals;
        (v.panel_fill, v.window_fill) = (BACK, BACK);
        v.override_text_color = Some(TEXT);
        v.extreme_bg_color = Color32::from_rgb(18, 20, 27);
        v.selection.bg_fill = Color32::from_rgb(70, 78, 140);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(10);
        }
        v.widgets.inactive.weak_bg_fill = HOVER;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        s.spacing.item_spacing = vec2(10.0, 10.0);
        s.spacing.button_padding = vec2(16.0, 9.0);
        for (k, size) in [(egui::TextStyle::Body, 14.5), (egui::TextStyle::Button, 14.5), (egui::TextStyle::Small, 12.0), (egui::TextStyle::Heading, 26.0)] {
            s.text_styles.insert(k, FontId::proportional(size));
        }
    });
}

fn bold(t: impl Into<String>, size: f32) -> RichText {
    RichText::new(t).font(FontId::new(size, FontFamily::Name("gras".into())))
}
fn soft(t: impl Into<String>) -> RichText {
    RichText::new(t).color(SOFT).size(13.5)
}

fn card<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            f(ui)
        })
        .inner
}

fn primary(ui: &mut Ui, text: &str, on: bool) -> bool {
    let b = egui::Button::new(bold(text, 14.5).color(BACK)).fill(ACCENT).stroke(Stroke::NONE).corner_radius(CornerRadius::same(10));
    ui.add_enabled(on, b).clicked()
}

fn link(ui: &mut Ui, text: &str) -> bool {
    ui.add(egui::Label::new(RichText::new(text).color(SOFT).size(12.5).underline()).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Dessin d'un écran de bureau ou d'un portable.
fn device(ui: &Ui, at: Pos2, laptop: bool, color: Color32) {
    let p = ui.painter();
    let line = Stroke::new(2.0, color);
    if laptop {
        p.rect_stroke(Rect::from_center_size(at - vec2(0.0, 4.0), vec2(34.0, 22.0)), CornerRadius::same(4), line, StrokeKind::Middle);
        p.line_segment([at + vec2(-24.0, 12.0), at + vec2(24.0, 12.0)], Stroke::new(3.0, color));
    } else {
        p.rect_stroke(Rect::from_center_size(at - vec2(0.0, 5.0), vec2(44.0, 28.0)), CornerRadius::same(4), line, StrokeKind::Middle);
        p.line_segment([at + vec2(0.0, 9.0), at + vec2(0.0, 16.0)], line);
        p.line_segment([at + vec2(-10.0, 16.0), at + vec2(10.0, 16.0)], line);
    }
}

/// Grande carte cliquable : dessin, titre, explication.
fn choice(ui: &mut Ui, laptop: bool, title: &str, text: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 104.0), Sense::click());
    let on = resp.hovered();
    ui.painter().rect(r, CornerRadius::same(16), if on { HOVER } else { CARD }, Stroke::new(1.0, if on { ACCENT } else { LINE }), StrokeKind::Inside);
    device(ui, pos2(r.left() + 52.0, r.center().y), laptop, if on { ACCENT } else { TEXT });
    let left = r.left() + 100.0;
    let width = r.right() - left - 16.0;
    ui.painter().text(pos2(left, r.top() + 24.0), Align2::LEFT_TOP, title, FontId::new(17.0, FontFamily::Name("gras".into())), TEXT);
    let g = ui.painter().layout(text.into(), FontId::proportional(13.5), SOFT, width);
    ui.painter().galley(pos2(left, r.top() + 50.0), g, SOFT);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn figure(ui: &mut Ui, value: String, unit: &str, label: &str) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(bold(value, 30.0));
            ui.with_layout(Layout::left_to_right(Align::BOTTOM), |ui| ui.label(soft(unit)));
        });
        ui.label(soft(label));
    });
}

#[cfg(windows)]
mod system {
    pub fn ready() -> bool {
        crate::win::pilote::is_installed()
    }
    /// Une séance coupée net (panne de courant…) a pu laisser l'écran virtuel allumé.
    pub fn tidy() {
        if let Err(e) = crate::win::display::detach() {
            crate::journal!("écran virtuel : {e:#}");
        }
    }
    pub fn install() -> anyhow::Result<()> {
        crate::win::pilote::ask_install()
    }
    pub fn remove() -> anyhow::Result<()> {
        crate::win::pilote::ask_remove()
    }
    pub fn screen() -> crate::seance::Screen {
        crate::win::view::screen()
    }
}
#[cfg(not(windows))]
mod system {
    pub fn ready() -> bool {
        std::env::var_os("ECHO_SANS_PILOTE").is_none()
    }
    pub fn tidy() {}
    pub fn install() -> anyhow::Result<()> {
        anyhow::bail!("Écho ne fonctionne que sous Windows.")
    }
    pub fn remove() -> anyhow::Result<()> {
        install()
    }
    pub fn screen() -> crate::seance::Screen {
        crate::seance::Screen { w: 1920, h: 1080 }
    }
}

impl App {
    fn new(shared: Arc<Shared>) -> App {
        let role = shared.config.lock().role;
        let mut a = App { shared, host: None, call: None, search: None, driver: Driver::Missing, typed: String::new(), address: String::new(), by_hand: false };
        a.enter(role);
        #[cfg(not(windows))]
        a.demo();
        a
    }

    /// Machine de développement : montre un état sans deuxième PC (ECHO_DEMO=code, tape ou direct).
    #[cfg(not(windows))]
    fn demo(&mut self) {
        let phase = match std::env::var("ECHO_DEMO").as_deref() {
            Ok("code") => Phase::Showing("PC-FIXE".into(), "482915".into()),
            Ok("tape") => Phase::Typing("PORTABLE".into()),
            Ok("direct") => Phase::Live("PORTABLE".into()),
            _ => return,
        };
        *self.shared.phase.lock() = phase;
        *self.shared.stats.lock() = crate::seance::Stats { fps: 58.7, delay: Some(21.3), worst: Some(38.0), trip: Some(3.2), mbps: 14.6, encoder: "carte NVIDIA".into(), decoder: "carte graphique".into(), w: 1920, h: 1080 };
    }

    /// Prend un rôle, ou revient au choix.
    fn enter(&mut self, role: Option<Role>) {
        (self.host, self.call, self.search) = (None, None, None);
        (self.by_hand, *self.shared.note.lock()) = (false, None);
        {
            let mut c = self.shared.config.lock();
            if c.role != role {
                c.role = role;
                c.save();
            }
        }
        let r = match role {
            None => Ok(()),
            Some(Role::Main) => {
                system::tidy();
                self.driver = if system::ready() { Driver::Ready } else { Driver::Missing };
                Search::start(PORT).map(|s| self.search = Some(s)).map_err(Into::into)
            }
            Some(Role::Screen) => {
                let Screen { w, h } = system::screen();
                Host::start(self.shared.clone(), Screen { w, h }, true).map(|h| self.host = Some(h))
            }
        };
        if let Err(e) = r {
            *self.shared.note.lock() = Some(format!("{e:#}"));
        }
    }

    fn work(&mut self, what: &'static str, job: fn() -> anyhow::Result<()>) {
        let (tx, rx) = channel();
        *self.shared.note.lock() = None;
        std::thread::spawn(move || {
            let _ = tx.send(job().map_err(|e| format!("{e:#}")));
        });
        self.driver = Driver::Working(what, rx);
    }

    fn connect(&mut self, ip: IpAddr, id: Option<String>, name: String) {
        self.typed.clear();
        self.call = Some(Call::start(self.shared.clone(), ip, id, name));
    }

    // ---------------- Pages ----------------

    fn home(&mut self, ui: &mut Ui) {
        ui.label(soft("Votre portable devient un deuxième écran. Ouvrez Écho sur les deux PC, et choisissez le rôle de chacun."));
        ui.add_space(8.0);
        if choice(ui, false, "Ordinateur principal", "Ce PC gagne un écran de plus. Vous y glissez vos fenêtres.") {
            self.enter(Some(Role::Main));
        }
        if choice(ui, true, "Deuxième écran", "Ce PC affiche l'image envoyée par l'autre.") {
            self.enter(Some(Role::Screen));
        }
    }

    fn driver_card(&mut self, ui: &mut Ui) {
        let mut go = false;
        card(ui, |ui| {
            ui.label(bold("Installer l'écran virtuel", 17.0));
            ui.label(soft("Windows a besoin d'un petit pilote pour croire qu'un écran est branché. À faire une seule fois, sur ce PC."));
            ui.label(soft("Windows demandera votre accord : d'abord pour Écho, puis peut-être pour le pilote, dont l'éditeur est « SignPath Foundation »."));
            ui.add_space(4.0);
            go = primary(ui, "Installer", true);
        });
        if go {
            self.work("Installation en cours… Répondez à Windows s'il vous pose une question.", system::install);
        }
    }

    fn list(&mut self, ui: &mut Ui) {
        let me = self.shared.config.lock().id.clone();
        let found: Vec<_> = self.search.as_ref().map(|s| s.found()).unwrap_or_default().into_iter().filter(|f| f.card.id != me).collect();
        let mut chosen = None;
        for f in &found {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(52.0, 40.0), Sense::hover());
                    device(ui, r.center(), true, ACCENT);
                    ui.vertical(|ui| {
                        ui.label(bold(&f.card.name, 16.0));
                        ui.label(soft(format!("{} × {}  ·  {}", f.card.w, f.card.h, f.ip)));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary(ui, "Connecter", true) {
                            chosen = Some((f.ip, Some(f.card.id.clone()), f.card.name.clone()));
                        }
                    });
                });
            });
        }
        if found.is_empty() {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                    ui.label(bold("Recherche du deuxième écran…", 16.0));
                });
                ui.label(soft("Sur le portable, ouvrez Écho et choisissez « Deuxième écran ». S'il vous demande une autorisation pour le réseau, acceptez."));
            });
        }
        if !self.by_hand {
            self.by_hand = link(ui, "Le portable n'apparaît pas ?");
        } else {
            card(ui, |ui| {
                ui.label(soft("Tapez l'adresse affichée par Écho sur le portable :"));
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.address).hint_text("192.168.1.20").desired_width(190.0).margin(Margin::symmetric(10, 8)));
                    let ip = self.address.trim().parse::<IpAddr>().ok();
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if let (true, Some(ip)) = (primary(ui, "Connecter", ip.is_some()) || enter, ip) {
                        chosen = Some((ip, None, ip.to_string()));
                    }
                });
            });
        }
        if let Some((ip, id, name)) = chosen {
            self.connect(ip, id, name);
        }
    }

    fn typing(&mut self, ui: &mut Ui, name: &str) {
        let mut done = None;
        card(ui, |ui| {
            ui.label(bold("Tapez le code", 17.0));
            ui.label(soft(format!("Il est affiché sur {name}. Ce n'est demandé que la première fois.")));
            ui.add_space(4.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.typed)
                    .hint_text("000 000")
                    .font(FontId::new(34.0, FontFamily::Name("gras".into())))
                    .align(Align2::CENTER_CENTER)
                    .desired_width(ui.available_width())
                    .char_limit(9)
                    .margin(Margin::symmetric(12, 10)),
            );
            if !r.has_focus() && self.typed.is_empty() {
                r.request_focus();
            }
            let code = tidy_code(&self.typed);
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            ui.horizontal(|ui| {
                if primary(ui, "Valider", code.is_some()) || (enter && code.is_some()) {
                    done = Some(code);
                }
                if ui.button("Annuler").clicked() {
                    done = Some(None);
                }
            });
        });
        if let (Some(code), Some(c)) = (done, &self.call) {
            match code {
                Some(code) => c.code(Some(code)),
                None => c.stop(),
            }
            self.typed.clear();
        }
    }

    fn live(&mut self, ui: &mut Ui, name: &str) {
        let s = self.shared.stats.lock().clone();
        let ms = |v: Option<f32>| v.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into());
        let mut stop = false;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, Color32::from_rgb(110, 220, 160));
                ui.label(bold(format!("Connecté à {name}"), 16.0));
            });
            ui.add_space(6.0);
            ui.columns(2, |c| {
                figure(&mut c[0], format!("{:.0}", s.fps), "images/s", "quand l'image bouge");
                figure(&mut c[1], ms(s.delay), "ms", &format!("de retard, {} au pire", ms(s.worst)));
            });
            ui.add_space(6.0);
            ui.label(soft(format!("{} × {}  ·  {:.1} Mb/s  ·  réseau {} ms", s.w, s.h, s.mbps, ms(s.trip)).replace('.', ",")));
            ui.label(soft(format!("Compression : {}  ·  Affichage : {}", s.encoder, s.decoder)));
            if s.encoder == "processeur" {
                ui.label(RichText::new("La carte NVIDIA n'est pas utilisée : l'image est compressée par le processeur, ce qui peut ralentir vos jeux.").color(WARN).size(13.0));
            }
            ui.add_space(6.0);
            stop = ui.button("Arrêter").clicked();
        });
        if stop {
            self.call = None;
        }
    }

    fn main_role(&mut self, ui: &mut Ui) {
        if let Driver::Working(what, rx) = &self.driver {
            let what = *what;
            if let Ok(r) = rx.try_recv() {
                *self.shared.note.lock() = r.err();
                self.driver = if system::ready() { Driver::Ready } else { Driver::Missing };
            }
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                    ui.label(soft(what));
                });
            });
            return;
        }
        if matches!(self.driver, Driver::Missing) {
            return self.driver_card(ui);
        }
        match self.shared.phase() {
            Phase::Idle | Phase::Showing(..) => self.list(ui),
            Phase::Calling(name) => {
                let mut stop = false;
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                        ui.label(format!("Liaison avec {name}…"));
                    });
                    stop = ui.button("Annuler").clicked();
                });
                if let (true, Some(c)) = (stop, &self.call) {
                    c.stop();
                }
            }
            Phase::Typing(name) => self.typing(ui, &name),
            Phase::Live(name) => self.live(ui, &name),
        }
    }

    fn screen_role(&mut self, ui: &mut Ui) {
        match self.shared.phase() {
            Phase::Showing(name, code) => card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(soft(format!("Tapez ce code sur {name}")));
                    ui.label(bold(format!("{} {}", &code[..3], &code[3..]), 52.0).color(ACCENT));
                    ui.label(soft("Il ne sert qu'une fois."));
                });
            }),
            Phase::Live(name) => card(ui, |ui| {
                ui.label(bold(format!("Connecté à {name}"), 16.0));
                ui.label(soft("L'image s'affiche en plein écran. Échap pour arrêter."));
            }),
            _ if self.host.is_some() => card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                    ui.label(bold("En attente de l'ordinateur principal", 16.0));
                });
                ui.label(soft(format!("Sur l'autre PC, ouvrez Écho, choisissez « Ordinateur principal », puis connectez-vous à « {} ».", pc_name())));
                let a = my_addresses().iter().take(3).map(|a| a.to_string()).collect::<Vec<_>>();
                if !a.is_empty() {
                    ui.label(soft(format!("Adresse de ce PC : {}", a.join("  ou  "))));
                }
            }),
            _ => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let role = self.shared.config.lock().role;
        if self.call.as_ref().map(|c| c.done()).unwrap_or(false) {
            self.call = None;
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BACK).inner_margin(Margin::symmetric(26, 24))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(bold("Écho", 26.0));
                if let Some(r) = role {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link(ui, "Changer de rôle") {
                            self.enter(None);
                        }
                        ui.label(soft(if r == Role::Main { "Ordinateur principal" } else { "Deuxième écran" }));
                    });
                }
            });
            ui.add_space(6.0);
            let note = self.shared.note.lock().clone();
            if let Some(n) = note {
                let close = card(ui, |ui| {
                    ui.label(RichText::new(n).color(WARN));
                    link(ui, "Compris")
                });
                if close {
                    *self.shared.note.lock() = None;
                }
            }
            match role {
                None => self.home(ui),
                Some(Role::Main) => self.main_role(ui),
                Some(Role::Screen) => self.screen_role(ui),
            }
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    ui.label(soft(format!("Version {}", env!("CARGO_PKG_VERSION"))));
                    if let Some(j) = crate::journal::path().filter(|_| link(ui, "Journal")) {
                        let _ = std::process::Command::new(if cfg!(windows) { "notepad" } else { "xdg-open" }).arg(j).spawn();
                    }
                    let idle = role == Some(Role::Main) && matches!(self.driver, Driver::Ready) && self.call.is_none();
                    if idle && link(ui, "Retirer l'écran virtuel") {
                        self.work("Retrait en cours…", system::remove);
                    }
                });
            });
        });
        // Les mesures changent une fois par seconde : inutile de redessiner plus souvent pendant une séance.
        let live = matches!(self.shared.phase(), Phase::Live(_));
        ui.ctx().request_repaint_after(Duration::from_millis(if live { 1000 } else { 250 }));
    }
}
