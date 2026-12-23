fn main() {
    println!("cargo:rustc-check-cfg=cfg(pilote)");
    println!("cargo:rerun-if-changed=pilote");
    println!("cargo:rerun-if-changed=icone/echo.ico");
    // Le pilote est téléchargé et vérifié par la compilation automatique (pilote/obtenir.ps1).
    if ["inf", "cat", "dll"].iter().all(|e| std::path::Path::new(&format!("pilote/MttVDD.{e}")).exists()) {
        println!("cargo:rustc-cfg=pilote");
    }
    // Icône et nom du programme, tels que Windows les montre.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("icone/echo.ico").set_language(0x040c);
        for (k, v) in [("ProductName", "Écho"), ("FileDescription", "Écho"), ("OriginalFilename", "Echo.exe"), ("LegalCopyright", "")] {
            r.set(k, v);
        }
        if let Err(e) = r.compile() {
            println!("cargo:warning=icône absente : {e}");
        }
    }
}
