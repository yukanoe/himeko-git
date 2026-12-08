//! On Windows: the version resource and icon of himeko-git.exe, from windows/himeko-git.rc.

use std::path::{Path, PathBuf};

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../windows");
    let template = root.join("himeko-git.rc");
    let icon = root.join("AppIcon.ico");
    println!("cargo:rerun-if-changed={}", template.display());
    // watched whether or not it exists, so adding it later rebuilds
    println!("cargo:rerun-if-changed={}", icon.display());

    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let nums: Vec<u32> = version.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect();
    let commas = format!("{},{},{},0", nums[0], nums.get(1).unwrap_or(&0), nums.get(2).unwrap_or(&0));
    let mut rc = std::fs::read_to_string(&template)
        .expect("read windows/himeko-git.rc")
        .replace("__VERSION_COMMAS__", &commas)
        .replace("__VERSION__", &version);
    if icon.exists() {
        let path = icon.canonicalize().unwrap().display().to_string();
        let path = path.trim_start_matches(r"\\?\").replace('\\', "/");
        rc.push_str(&format!("\n1 ICON \"{path}\"\n"));
    }

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("himeko-git.rc");
    std::fs::write(&out, rc).expect("write the .rc");
    embed_resource::compile(&out, embed_resource::NONE).manifest_optional().expect("embed the resources");
}
