use std::env::var;

fn main() {
    let c = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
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
