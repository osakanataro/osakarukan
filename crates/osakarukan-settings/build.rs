//! 今のWindowsの見た目と、画面の拡大率に対応するためのマニフェストと、アイコンを埋め込む。

#[path = "../../icons/embed.rs"]
mod icon;

fn main() {
    icon::embed("app.ico", "bins");
    icon::load_from_system("bins");
    println!("cargo:rerun-if-changed=settings.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{folder}\\settings.manifest");
    }
}
