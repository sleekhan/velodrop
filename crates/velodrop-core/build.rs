fn main() {
    println!("cargo:rerun-if-env-changed=VELODROP_VERSION");
    let ver = std::env::var("VELODROP_VERSION")
        .ok()
        .map(|s| s.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into()));
    println!("cargo:rustc-env=VELODROP_VERSION={ver}");
}
