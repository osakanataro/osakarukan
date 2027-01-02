//! 使う部品を、Windowsのフォルダーだけから読むようにする。

#[path = "../../icons/embed.rs"]
#[allow(dead_code)]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=../../icons/embed.rs");
    icon::load_from_system("bins");
}
