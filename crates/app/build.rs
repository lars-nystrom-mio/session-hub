mod drawn;

use std::collections::HashMap;
use std::env::var;
use std::path::{Path, PathBuf};

fn main() {
    let modules = modules();
    let built_in = format!("#[path = {:?}]\nmod built_in;\n", modules.join("mod.rs"));
    let out = PathBuf::from(var("OUT_DIR").unwrap());
    std::fs::write(out.join("built_in.rs"), built_in).unwrap();

    // What a module draws over the list is optional, and it must leave the mouse and the keys to the app.
    println!("cargo:rerun-if-changed=drawn.rs");
    let slots = modules.join("slots.slint");
    let (drawn, wrong) = drawn::look_into(&slots, ["Over", "OnRow"]);
    assert!(wrong.is_empty(), "\n{}\n", wrong.join("\n"));
    let drawn_by = |name| {
        if drawn.contains(&name) {
            slots.clone()
        } else {
            modules.with_file_name("none").join("slots.slint")
        }
    };

    let c = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_library_paths(HashMap::from([
            ("over".into(), drawn_by("Over")),
            ("on-row".into(), drawn_by("OnRow")),
            ("modules".into(), modules),
        ]));
    slint_build::compile_with_config("ui/app.slint", c).unwrap();

    println!("cargo:rerun-if-changed=icon/session-hub.ico");
    // Checking the Windows code from Linux has no resource compiler for MSVC, and needs none.
    let windows = var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let gnu = var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "gnu");
    if windows && (cfg!(windows) || gnu) {
        let mut resources = winresource::WindowsResource::new();
        // The number is the one in src/icon.rs. Explorer shows the icon with the lowest.
        resources.set_icon_with_id("icon/session-hub.ico", "1");
        resources.set("FileDescription", "Session hub");
        resources.set("ProductName", "Session hub");
        resources.compile().unwrap();
    }
}

/// The folder with the modules to build in. See `modules/README.md`.
fn modules() -> PathBuf {
    let all = Path::new(&var("CARGO_MANIFEST_DIR").unwrap()).join("modules");
    // Also when `own` appears or goes away.
    println!("cargo:rerun-if-changed=modules");
    println!("cargo:rerun-if-env-changed=SESSION_HUB_MODULES");
    let own = || {
        let there = all.join("own/mod.rs").exists();
        if there { "own" } else { "none" }.into()
    };
    let chosen = all.join(var("SESSION_HUB_MODULES").unwrap_or_else(|_| own()));
    let file = chosen.join("mod.rs");
    assert!(file.exists(), "there is no {}", file.display());
    chosen
}
