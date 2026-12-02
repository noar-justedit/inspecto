//! Icône de l'exécutable Windows (sans effet sur les autres systèmes).
//! En compilation croisée depuis le Mac, winresource utilise le windres de mingw-w64.
fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon/inspecto.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon/inspecto.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icône Windows non intégrée : {e}");
        }
    }
}
