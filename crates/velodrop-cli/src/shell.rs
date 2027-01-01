//! Finder / Explorer integration.
//!
//! - macOS: Finder Sync extension (Swift, in `apps/macos/FinderSync`).
//!   `shell-install` registers the built `.appex` with `pluginkit` when the
//!   host app bundle exists; otherwise it prints the build steps.
//! - Windows: classic Explorer context-menu verb under
//!   `HKCU\Software\Classes\*\shell\VeloDrop` (and `Directory\shell`) that
//!   opens the VeloDrop GUI with the clicked file(s) pre-selected. On
//!   Windows 11 these live under "Show more options" — the modern packaged
//!   `IExplorerCommand` menu is future work (see README).

use std::path::PathBuf;
use velodrop_core::error::{Error, Result};

fn run_program(program: &str, args: &[&str]) -> Result<String> {
    let mut command = std::process::Command::new(program);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = command.output()
        .map_err(|e| Error::Protocol(format!("run {program}: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(Error::Protocol(format!(
            "{program} {} failed: {}",
            args.join(" "),
            if stderr.trim().is_empty() { stdout } else { stderr }
        )))
    }
}

#[cfg(target_os = "macos")]
fn find_finder_sync_appex() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("/Applications/VeloDrop.app/Contents/PlugIns/VeloDropFinderSync.appex"),
    ];
    if let Ok(home_dir) = std::env::var("HOME") {
        candidates.push(
            PathBuf::from(home_dir.clone())
                .join("Applications/VeloDrop.app/Contents/PlugIns/VeloDropFinderSync.appex"),
        );
        // Local development builds (apps/macos/build.sh) land next to the repo.
        candidates.push(
            PathBuf::from(home_dir).join("velodrop-dev/VeloDrop.app/Contents/PlugIns/VeloDropFinderSync.appex"),
        );
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("../VeloDrop.app/Contents/PlugIns/VeloDropFinderSync.appex"));
        }
    }
    candidates.into_iter().find(|p| p.exists())
}

#[cfg(target_os = "macos")]
pub fn install() -> Result<String> {
    match find_finder_sync_appex() {
        Some(appex) => {
            run_program("pluginkit", &["-a", &appex.to_string_lossy()])?;
            Ok(format!(
                "Finder Sync extension registered: {}\n\
                 Enable it in System Settings > General > Login Items > Extensions > Finder Extensions, then right-click a file in Finder > VeloDrop.",
                appex.display()
            ))
        }
        None => Err(Error::NotFound(
            "VeloDrop.app (with the Finder Sync extension) was not found.\n\
             Build it first — see apps/macos/README.md:\n\
               cd apps/macos && ./build.sh            # GUI app (swiftc)\n\
               # then build & sign the FinderSync appex with Xcode (apps/macos/project.yml)\n\
             After building, run `velodrop shell-install` again to register the extension."
                .into(),
        )),
    }
}

#[cfg(target_os = "macos")]
pub fn uninstall() -> Result<String> {
    match find_finder_sync_appex() {
        Some(appex) => {
            let _ = run_program("pluginkit", &["-r", &appex.to_string_lossy()]);
            Ok("Finder Sync extension removed from pluginkit registry.".into())
        }
        None => Ok("No built Finder Sync extension found; nothing to remove.".into()),
    }
}

#[cfg(target_os = "windows")]
fn reg_add(key: &str, value_name: Option<&str>, data: &str) -> Result<()> {
    let mut args = vec!["add", key, "/f"];
    if let Some(name) = value_name {
        args.push("/v");
        args.push(name);
    } else {
        args.push("/ve");
    }
    args.push("/d");
    args.push(data);
    run_program("reg.exe", &args).map(|_| ())
}

#[cfg(target_os = "windows")]
fn reg_delete(key: &str) -> Result<()> {
    run_program("reg.exe", &["delete", key, "/f"]).map(|_| ())
}

#[cfg(target_os = "windows")]
pub fn install() -> Result<String> {
    let exe = std::env::current_exe()?;
    let exe_str = exe.to_string_lossy().into_owned();
    // Quote the exe path and the Explorer %1 placeholder.
    let command = format!("\"{exe_str}\" open-send \"%1\"");
    for root in [
        r"HKCU\Software\Classes\*\shell\VeloDrop",
        r"HKCU\Software\Classes\Directory\shell\VeloDrop",
    ] {
        reg_add(root, None, "VeloDrop으로 전송")?;
        reg_add(root, Some("Icon"), &exe_str)?;
        reg_add(&format!("{root}\\command"), None, &command)?;
    }
    Ok("Windows Explorer context menu registered (HKCU\\Software\\Classes\\*\\shell\\VeloDrop).\n\
        On Windows 11 it appears under \"Show more options\".".into())
}

#[cfg(target_os = "windows")]
pub fn uninstall() -> Result<String> {
    for root in [
        r"HKCU\Software\Classes\*\shell\VeloDrop",
        r"HKCU\Software\Classes\Directory\shell\VeloDrop",
    ] {
        let _ = reg_delete(root);
    }
    Ok("Windows Explorer context menu removed.".into())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn install() -> Result<String> {
    Err(Error::Protocol(format!(
        "shell integration is not supported on {} yet",
        std::env::consts::OS
    )))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn uninstall() -> Result<String> {
    install()
}

/// Explorer/Finder helper: `velodrop open-send <paths...>` opens the native
/// GUI with those files pre-selected (Windows). On macOS the Finder Sync
/// extension calls `send` directly, so this just points at the GUI app.
pub fn open_send(paths: &[PathBuf]) -> Result<String> {
    #[cfg(target_os = "windows")]
    {
        let exe_dir = std::env::current_exe()?;
        let gui = exe_dir
            .parent()
            .map(|p| p.join("velodrop-gui.exe"))
            .unwrap_or_else(|| PathBuf::from("velodrop-gui.exe"));
        if gui.exists() {
            std::process::Command::new(&gui).args(paths).spawn()?;
            return Ok(format!("opened {}", gui.display()));
        }
        return Err(Error::NotFound(format!(
            "velodrop-gui.exe not found next to velodrop.exe (expected {}). Build it first (scripts/build-windows.sh or cargo build -p velodrop-gui).",
            gui.display()
        )));
    }
    #[cfg(target_os = "macos")]
    {
        let _ = paths;
        let app = PathBuf::from("/Applications/VeloDrop.app");
        if app.exists() {
            run_program("open", &["-a", "VeloDrop"])?;
            Ok("opened VeloDrop.app".into())
        } else {
            Ok("VeloDrop.app not found in /Applications; build it with apps/macos/build.sh".into())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = paths;
        Err(Error::Protocol("open-send is only supported on macOS/Windows".into()))
    }
}
