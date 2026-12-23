fn main() {
    println!("cargo:rustc-check-cfg=cfg(pilote)");
    println!("cargo:rerun-if-changed=pilote");
    println!("cargo:rerun-if-changed=icone/echo.ico");
    // Le pilote est téléchargé et vérifié par la compilation automatique (pilote/obtenir.ps1).
    if ["inf", "cat", "dll"].iter().all(|e| std::path::Path::new(&format!("pilote/MttVDD.{e}")).exists()) {
        println!("cargo:rustc-cfg=pilote");
    }
}
