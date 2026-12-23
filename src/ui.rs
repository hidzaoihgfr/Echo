//! La fenêtre d'Écho : choisir le rôle de ce PC, trouver l'autre, taper le code, suivre la séance.
use crate::app::{Phase, Shared};
use crate::canal::tidy_code;
use crate::config::{pc_name, Role};
use crate::decouverte::my_addresses;
use crate::moteur::Engine;
use crate::systeme as system;
use crate::verre;
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Key, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use crate::Order;
use parking_lot::Mutex;
use std::cell::Cell;
use std::net::IpAddr;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

const BACK: Color32 = Color32::from_rgb(8, 9, 11);
/// Texte sur le verre blanc.
const INK: Color32 = Color32::from_rgb(10, 11, 14);
const LINE: Color32 = Color32::from_rgb(44, 45, 50);
const TEXT: Color32 = Color32::from_rgb(244, 245, 247);
const SOFT: Color32 = Color32::from_rgb(160, 162, 168);
const GOOD: Color32 = Color32::from_rgb(126, 226, 184);
const WARN: Color32 = Color32::from_rgb(255, 210, 122);

/// Le pilote d'écran virtuel, sur l'ordinateur principal.
enum Driver {
    Missing,
    Ready,
    /// Installation ou retrait en cours.
    Working(&'static str, Receiver<Result<(), String>>),
}

struct App<'a> {
    engine: Arc<Engine>,
    shared: Arc<Shared>,
    driver: Driver,
    typed: String,
    address: String,
    by_hand: bool,
    /// Écho démarre avec Windows.
    starts: bool,
    orders: &'a Receiver<Order>,
    /// Ce qui a fermé la fenêtre, si ce n'est pas l'utilisateur.
    left: &'a Cell<Option<Order>>,
    #[cfg(windows)]
    dressed: bool,
}

/// Fenêtre ouverte, à réveiller quand une demande arrive d'ailleurs.
static OPEN: Mutex<Option<egui::Context>> = Mutex::new(None);

/// Réveille la fenêtre, si elle est ouverte.
pub fn wake() {
    if let Some(c) = &*OPEN.lock() {
        c.request_repaint();
    }
}

pub fn is_open() -> bool {
    OPEN.lock().is_some()
}

/// Affiche la fenêtre, jusqu'à ce qu'elle soit fermée. Renvoie la demande qui l'a fermée, s'il y en a une.
pub fn run(engine: Arc<Engine>, orders: &Receiver<Order>) -> Option<Order> {
    let left = Cell::new(None);
    let l = &left;
    let viewport = egui::ViewportBuilder::default().with_title("Écho").with_inner_size([480.0, 560.0]).with_min_inner_size([420.0, 500.0]).with_icon(icon());
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    let r = eframe::run_native(
        "Écho",
        options,
        Box::new(move |cc| {
            style(&cc.egui_ctx);
            *OPEN.lock() = Some(cc.egui_ctx.clone());
            Ok(Box::new(App::new(engine, orders, l)))
        }),
    );
    *OPEN.lock() = None;
    if let Err(e) = r {
        crate::journal!("la fenêtre n'a pas pu s'ouvrir : {e}");
    }
    left.get()
}

/// Interrupteur, avec son explication.
fn switch(ui: &mut Ui, on: &mut bool, title: &str, text: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let (r, resp) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
        if resp.clicked() {
            *on = !*on;
            changed = true;
        }
        let how = ui.ctx().animate_bool(resp.id, *on);
        ui.painter().rect_filled(r, CornerRadius::same(11), verre::white(0.10 + 0.84 * how));
        ui.painter().add(verre::rim(r, 11.0, 1.0));
        ui.painter().circle_filled(pos2(egui::lerp(r.left() + 11.0..=r.right() - 11.0, how), r.center().y), 7.5, SOFT.lerp_to_gamma(INK, how));
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(title).size(14.5));
            ui.label(RichText::new(text).color(SOFT).size(12.5));
        });
    });
    changed
}

fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../icone/echo.png")).unwrap_or_default()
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
        v.extreme_bg_color = Color32::from_rgb(16, 17, 20);
        v.selection.bg_fill = verre::white(0.25);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(10);
        }
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, SOFT);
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
    // Le verre passe dessous, mais sa taille n'est connue qu'après son contenu.
    let under = ui.painter().add(egui::Shape::Noop);
    let c = egui::Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        f(ui)
    });
    ui.painter().set(under, egui::Shape::Vec(verre::panel(c.response.rect, 18.0, 0.0)));
    c.inner
}

/// Bouton de verre : blanc pour l'action principale, sombre pour les autres.
fn pill(ui: &mut Ui, text: &str, bright: bool, on: bool) -> bool {
    let color = if bright { INK } else { TEXT };
    let g = ui.painter().layout_no_wrap(text.into(), FontId::new(14.5, FontFamily::Name("gras".into())), color);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 36.0, 36.0), if on { Sense::click() } else { Sense::hover() });
    let how = ui.ctx().animate_bool(resp.id, on && (resp.hovered() || resp.has_focus()));
    let r = if resp.is_pointer_button_down_on() { r.shrink(1.0) } else { r };
    let dim = if on { 1.0 } else { 0.4 };
    ui.painter().extend(if bright { verre::bright(r, how, dim) } else { verre::dark(r, how, dim) });
    ui.painter().galley(r.center() - g.size() / 2.0, g, color);
    on && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
fn primary(ui: &mut Ui, text: &str, on: bool) -> bool {
    pill(ui, text, true, on)
}
fn plain(ui: &mut Ui, text: &str) -> bool {
    pill(ui, text, false, true)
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
    let how = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    ui.painter().extend(verre::panel(r, 18.0, how));
    device(ui, pos2(r.left() + 52.0, r.center().y), laptop, TEXT);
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

impl<'a> App<'a> {
    fn new(engine: Arc<Engine>, orders: &'a Receiver<Order>, left: &'a Cell<Option<Order>>) -> App<'a> {
        let shared = engine.shared.clone();
        let mut a = App { engine, shared, driver: Driver::Missing, typed: String::new(), address: String::new(), by_hand: false, starts: system::starts(), orders, left, #[cfg(windows)] dressed: false };
        a.check_driver();
        #[cfg(not(windows))]
        a.demo();
        a
    }

    fn check_driver(&mut self) {
        let ready = system::ready();
        self.engine.ready.store(ready, Ordering::Relaxed);
        self.driver = if ready { Driver::Ready } else { Driver::Missing };
    }

    /// Machine de développement : montre un état sans deuxième PC (ECHO_DEMO=code, tape, direct, retour ou pause).
    #[cfg(not(windows))]
    fn demo(&mut self) {
        let phase = match std::env::var("ECHO_DEMO").as_deref() {
            Ok("code") => Phase::Showing("PC-FIXE".into(), "482915".into()),
            Ok("tape") => Phase::Typing("PORTABLE".into()),
            Ok("direct") => Phase::Live("PORTABLE".into()),
            Ok("retour") => Phase::Back("PORTABLE".into()),
            Ok("pause") => return self.shared.open.store(false, Ordering::Relaxed),
            _ => return,
        };
        *self.shared.phase.lock() = phase;
        *self.shared.stats.lock() = crate::seance::Stats { fps: 58.7, delay: Some(21.3), worst: Some(38.0), trip: Some(3.2), mbps: 14.6, encoder: "carte NVIDIA".into(), decoder: "carte graphique".into(), w: 1920, h: 1080 };
    }

    /// Prend un rôle, ou revient au choix.
    fn enter(&mut self, role: Option<Role>) {
        self.by_hand = false;
        self.engine.enter(role);
        self.check_driver();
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
        self.engine.connect(ip, id, name);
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
        let found = self.engine.found();
        let mut chosen = None;
        for f in &found {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(52.0, 40.0), Sense::hover());
                    device(ui, r.center(), true, TEXT);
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
                    ui.add(egui::Spinner::new().size(18.0).color(TEXT));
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
                if plain(ui, "Annuler") {
                    done = Some(None);
                }
            });
        });
        if let Some(code) = done {
            self.engine.code(code);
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
                ui.painter().circle_filled(r.center(), 5.0, GOOD);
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
            stop = plain(ui, "Arrêter");
        });
        if stop {
            self.engine.disconnect();
        }
    }

    fn main_role(&mut self, ui: &mut Ui) {
        if let Driver::Working(what, rx) = &self.driver {
            let what = *what;
            if let Ok(r) = rx.try_recv() {
                *self.shared.note.lock() = r.err();
                self.check_driver();
            }
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(TEXT));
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
                        ui.add(egui::Spinner::new().size(18.0).color(TEXT));
                        ui.label(format!("Liaison avec {name}…"));
                    });
                    stop = plain(ui, "Annuler");
                });
                if stop {
                    self.engine.disconnect();
                }
            }
            Phase::Back(name) => {
                let mut stop = false;
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(18.0).color(TEXT));
                        ui.label(bold(format!("Reconnexion à {name}…"), 16.0));
                    });
                    ui.label(soft("La liaison a été coupée. Vos fenêtres restent en place un moment."));
                    stop = plain(ui, "Arrêter");
                });
                if stop {
                    self.engine.disconnect();
                }
            }
            Phase::Typing(name) => self.typing(ui, &name),
            Phase::Live(name) => self.live(ui, &name),
        }
    }

    /// Nouvelle version prête, ou nouveautés de celle qui vient d'arriver. `true` : les nouveautés prennent la place du reste.
    fn version_card(&mut self, ui: &mut Ui) -> bool {
        if let Some(v) = crate::maj::ready().filter(|_| self.shared.phase() == Phase::Idle) {
            let mut go = false;
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold(format!("Version {v} prête"), 15.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| go = primary(ui, "Redémarrer Écho", true));
                });
            });
            if go {
                self.left.set(Some(Order::Update));
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return false;
        }
        let mine = env!("CARGO_PKG_VERSION");
        if self.shared.config.lock().news == mine {
            return false;
        }
        let mut seen = false;
        card(ui, |ui| {
            ui.label(bold(format!("Nouveautés de la {mine}"), 15.0));
            for l in crate::maj::news(mine) {
                ui.label(soft(format!("•  {l}")));
            }
            seen = link(ui, "Compris");
        });
        if seen {
            let mut c = self.shared.config.lock();
            c.news = mine.into();
            c.save();
        }
        true
    }

    fn settings(&mut self, ui: &mut Ui, role: Role) {
        let mut auto = !self.shared.config.lock().manual;
        let (mut starts, mut error) = (self.starts, None);
        let mut pressed = (false, false);
        card(ui, |ui| {
            let text = if role == Role::Main { "Dès que le portable est là, il redevient un écran" } else { "L'ordinateur principal peut se connecter sans rien demander" };
            pressed.0 = switch(ui, &mut auto, "Connexion automatique", text);
            ui.add_space(6.0);
            pressed.1 = switch(ui, &mut starts, "Démarrer avec Windows", "Sans fenêtre : Écho attend près de l'horloge");
        });
        if pressed.0 {
            let mut c = self.shared.config.lock();
            c.manual = !auto;
            c.save();
            self.shared.open.store(auto, Ordering::Relaxed);
        }
        if pressed.1 {
            error = system::set_starts(starts).err();
            self.starts = system::starts();
        }
        if let Some(e) = error {
            *self.shared.note.lock() = Some(format!("{e:#}"));
        }
    }

    fn screen_role(&mut self, ui: &mut Ui) {
        let mut stop = false;
        match self.shared.phase() {
            Phase::Showing(name, code) => card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(soft(format!("Tapez ce code sur {name}")));
                    ui.label(bold(format!("{} {}", &code[..3], &code[3..]), 52.0).color(TEXT));
                    ui.label(soft("Il ne sert qu'une fois."));
                });
            }),
            Phase::Live(name) => card(ui, |ui| {
                ui.label(bold(format!("Connecté à {name}"), 16.0));
                ui.label(soft("L'image s'affiche en plein écran. Échap pour arrêter."));
                ui.add_space(4.0);
                stop = plain(ui, "Arrêter");
            }),
            Phase::Back(name) => card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(TEXT));
                    ui.label(bold(format!("En attente de {name}…"), 16.0));
                });
                ui.label(soft("La liaison a été coupée, elle reprendra toute seule."));
                ui.add_space(4.0);
                stop = plain(ui, "Arrêter");
            }),
            _ if self.engine.is_waiting() && !self.shared.open.load(Ordering::Relaxed) && !self.shared.config.lock().manual => {
                let mut again = false;
                card(ui, |ui| {
                    ui.label(bold("En pause", 16.0));
                    ui.label(soft("Vous avez arrêté l'affichage : l'ordinateur principal ne se reconnectera pas tout seul."));
                    ui.add_space(4.0);
                    again = primary(ui, "Reprendre", true);
                });
                if again {
                    self.shared.open.store(true, Ordering::Relaxed);
                }
            }
            _ if self.engine.is_waiting() => card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(TEXT));
                    ui.label(bold("En attente de l'ordinateur principal", 16.0));
                });
                let c = self.shared.config.lock();
                if c.paired() && !c.manual {
                    ui.label(soft("Il se connectera tout seul dès qu'il sera là."));
                } else {
                    ui.label(soft(format!("Sur l'autre PC, ouvrez Écho, choisissez « Ordinateur principal », puis connectez-vous à « {} ».", pc_name())));
                }
                let a = my_addresses().iter().take(3).map(|a| a.to_string()).collect::<Vec<_>>();
                if !a.is_empty() {
                    ui.label(soft(format!("Adresse de ce PC : {}", a.join("  ou  "))));
                }
            }),
            _ => {}
        }
        if stop {
            self.engine.disconnect();
        }
    }
}

impl eframe::App for App<'_> {
    /// Appelé aussi quand la fenêtre est réduite.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        while let Ok(o) = self.orders.try_recv() {
            match o {
                Order::Open => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                // La mise à jour attend que la fenêtre soit fermée ; le bouton, lui, passe par `left`.
                Order::Update => {}
                Order::Quit => {
                    self.left.set(Some(o));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    #[cfg_attr(not(windows), allow(unused_variables))]
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        // La barre de titre de Windows 11 se fond dans le verre.
        #[cfg(windows)]
        if let Some(w) = frame.winit_window().filter(|_| !std::mem::replace(&mut self.dressed, true)) {
            use winit::platform::windows::{Color, WindowExtWindows};
            let [r, g, b] = verre::TOP;
            w.set_title_background_color(Some(Color::from_rgb(r, g, b)));
            w.set_border_color(Some(Color::from_rgb(38, 39, 43)));
        }
        ui.painter().add(verre::backdrop(ui.ctx().content_rect()));
        let role = self.shared.config.lock().role;
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(Margin::symmetric(26, 24))).show(ui, |ui| {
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
            let news = self.version_card(ui);
            match role {
                None => self.home(ui),
                Some(Role::Main) => self.main_role(ui),
                Some(Role::Screen) => self.screen_role(ui),
            }
            // Pas pendant la première liaison : une seule chose à la fois.
            let calm = !news && matches!(self.shared.phase(), Phase::Idle | Phase::Live(_) | Phase::Back(_)) && (role == Some(Role::Screen) || matches!(self.driver, Driver::Ready));
            if let Some(r) = role.filter(|_| calm) {
                self.settings(ui, r);
            }
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    ui.label(soft(format!("Version {}", env!("CARGO_PKG_VERSION"))));
                    if let Some(j) = crate::journal::path().filter(|_| link(ui, "Journal")) {
                        let _ = std::process::Command::new(if cfg!(windows) { "notepad" } else { "xdg-open" }).arg(j).spawn();
                    }
                    let idle = role == Some(Role::Main) && matches!(self.driver, Driver::Ready) && !self.engine.is_calling();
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
