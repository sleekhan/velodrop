fn main() {
    // Windows: build as a GUI-subsystem executable so no console window
    // appears next to the egui window. The flag differs per toolchain:
    //   * gnu (mingw):   -mwindows
    //   * msvc (link.exe): /SUBSYSTEM:WINDOWS
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("windows-msvc") {
        println!("cargo:rustc-link-arg=/SUBSYSTEM:WINDOWS");
    } else if target.contains("windows-gnu") {
        println!("cargo:rustc-link-arg=-mwindows");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
