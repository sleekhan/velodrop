fn main() {
    // Embed the app icon (.ico) into the Windows executable.
    // (The GUI subsystem itself is set via the `windows_subsystem` crate
    // attribute in main.rs — no linker flags needed here.)
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("windows") {
        embed_resource::compile("app.rc", embed_resource::NONE);
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=../../apps/windows/velodrop-gui.ico");
}
