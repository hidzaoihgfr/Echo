//! Ce que la fenêtre et le moteur demandent à Windows. Hors de Windows, de quoi montrer l'interface pendant le développement.
#[cfg(windows)]
pub use self::real::*;
#[cfg(not(windows))]
pub use self::none::*;

#[cfg(windows)]
mod real {
    use crate::app::Machine;
    use crate::seance::{Screen, Source, View};
    use anyhow::Result;

    pub fn ready() -> bool {
        crate::win::pilote::is_installed()
    }
    /// Une séance coupée net (panne de courant…) a pu laisser l'écran virtuel allumé.
    pub fn tidy() {
        if let Err(e) = crate::win::display::detach() {
            crate::journal!("écran virtuel : {e:#}");
        }
    }
    pub fn starts() -> bool {
        crate::win::depot::starts()
    }
    pub fn set_starts(on: bool) -> Result<()> {
        crate::win::depot::set_starts(on)
    }
    pub fn install() -> Result<()> {
        crate::win::pilote::ask_install()
    }
    pub fn remove() -> Result<()> {
        crate::win::pilote::ask_remove()
    }

    /// Le vrai matériel. `full` : affichage en plein écran.
    pub struct Pc {
        pub full: bool,
    }
    impl Machine for Pc {
        fn screen(&self) -> Screen {
            if self.full { crate::win::view::screen() } else { Screen { w: 1920, h: 1080 } }
        }
        fn enter(&self) -> Result<Box<dyn std::any::Any>> {
            crate::win::init_thread()?;
            Ok(Box::new(crate::win::wifi::Smooth::start()))
        }
        fn view(&self, title: &str) -> Result<Box<dyn View>> {
            Ok(Box::new(crate::win::view::Window::open(title, self.full)?))
        }
        fn source(&self, want: Screen, place: Option<(i32, i32)>, left: Box<dyn FnOnce((i32, i32)) + Send>) -> Result<Box<dyn Source>> {
            Ok(Box::new(crate::win::source::VirtualScreen::open(want, place, left)?))
        }
    }
    pub fn machine() -> Box<dyn Machine> {
        Box::new(Pc { full: true })
    }
}

#[cfg(not(windows))]
mod none {
    use crate::app::Machine;
    use crate::seance::{Screen, Source, View};
    use anyhow::{bail, Result};

    pub fn ready() -> bool {
        std::env::var_os("ECHO_SANS_PILOTE").is_none()
    }
    pub fn tidy() {}
    pub fn starts() -> bool {
        true
    }
    pub fn set_starts(_: bool) -> Result<()> {
        bail!("Écho ne fonctionne que sous Windows.")
    }
    pub fn install() -> Result<()> {
        bail!("Écho ne fonctionne que sous Windows.")
    }
    pub fn remove() -> Result<()> {
        install()
    }
    struct Nothing;
    impl Machine for Nothing {
        fn screen(&self) -> Screen {
            Screen { w: 1920, h: 1080 }
        }
        fn enter(&self) -> Result<Box<dyn std::any::Any>> {
            bail!("Écho ne fonctionne que sous Windows.")
        }
        fn view(&self, _: &str) -> Result<Box<dyn View>> {
            bail!("Écho ne fonctionne que sous Windows.")
        }
        fn source(&self, _: Screen, _: Option<(i32, i32)>, _: Box<dyn FnOnce((i32, i32)) + Send>) -> Result<Box<dyn Source>> {
            bail!("Écho ne fonctionne que sous Windows.")
        }
    }
    pub fn machine() -> Box<dyn Machine> {
        Box::new(Nothing)
    }
}
