fn main() {
    // Windows: build as a GUI-subsystem executable so no console window
    // appears next to the egui window.
    if std::env::var("TARGET")
        .map(|t| t.contains("windows"))
        .unwrap_or(false)
    {
        println!("cargo:rustc-link-arg=-mwindows");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
