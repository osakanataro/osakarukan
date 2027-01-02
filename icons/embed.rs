//! ICOをプログラムに埋め込む。各クレートの`build.rs`から使う。
//!
//! リンカーが読める形（.res）に直して渡す。Windows SDKの`rc.exe`を探さなくて済む。

use std::path::Path;

const ICON: u16 = 3;
const GROUP_ICON: u16 = 14;
/// アイコンの番号。
const ID: u16 = 1;

/// `name`は`icons`フォルダーの中のICOの名前、`target`は渡す先（`bins`か`cdylib`）。
pub fn embed(name: &str, target: &str) {
    let source = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../icons")
        .join(name);
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed=../../icons/embed.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let output = Path::new(&std::env::var("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&output, resources(&std::fs::read(source).unwrap())).unwrap();
    println!("cargo:rustc-link-arg-{target}={}", output.display());
}

/// `VCRUNTIME140.dll`など、使う部品をWindowsのフォルダーだけから読む。`target`は`embed`と同じ。
///
/// 指定しないと、読み込んだアプリのフォルダーにある、古い版や偽物が使われることがある。
pub fn load_from_system(target: &str) {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-{target}=/DEPENDENTLOADFLAG:0x800");
    }
}

fn resources(icon: &[u8]) -> Vec<u8> {
    let number = |at: usize| u32::from_le_bytes(icon[at..at + 4].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes([icon[4], icon[5]]);
    let mut output = Vec::new();
    // 32ビット用の.resであることを示す、空の項目
    add(&mut output, 0, 0, &[]);
    let mut group = icon[..6].to_vec();
    for id in 1..=count {
        let entry = 6 + 16 * (usize::from(id) - 1);
        let (size, offset) = (number(entry + 8), number(entry + 12));
        add(&mut output, ICON, id, &icon[offset..offset + size]);
        // ファイルの中の位置の代わりに、画像の番号を書く
        group.extend(&icon[entry..entry + 12]);
        group.extend(id.to_le_bytes());
    }
    add(&mut output, GROUP_ICON, ID, &group);
    output
}

fn add(output: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    const HEADER: u32 = 32;
    output.extend((data.len() as u32).to_le_bytes());
    output.extend(HEADER.to_le_bytes());
    for value in [0xffff, kind, 0xffff, id] {
        output.extend(value.to_le_bytes());
    }
    // 版、メモリーの扱い、言語など。どれも指定しない
    output.extend([0; 16]);
    output.extend(data);
    output.resize(output.len().next_multiple_of(4), 0);
}
