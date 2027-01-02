//! GitHub Releases auto-updater (adapted from the approach used by VeloPad).
//!
//! - Checks `GET /repos/sleekhan/velodrop/releases/latest` using the system
//!   `curl` (present on macOS, Windows 10+, and Linux) — no HTTP dependency.
//! - Compares the release tag with the running version (semver major.minor.patch).
//! - Downloads the platform asset (`.dmg` on macOS, `.zip` on Windows,
//!   `.tar.gz` on Linux), verifies it against the release `SHA256SUMS`, then:
//!   - macOS: mounts the DMG and atomically swaps the `.app` bundle via a
//!     detached script that waits for this process to exit, then relaunches
//!     (or simply opens the DMG if not running from a writable bundle).
//!   - Windows/Linux: extracts `velodrop` + `velodrop-gui` and replaces the
//!     executables next to the current one (rename-aside works even for a
//!     running .exe on Windows); the caller relaunches/restarts as needed.

use crate::error::{Error, Result};
use crate::transfer::sha256_file;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const GITHUB_REPO: &str = "sleekhan/velodrop";
pub const CURRENT_VERSION: &str = env!("VELODROP_VERSION");

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub name: String,
    pub body: String,
    pub html_url: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub sums_url: Option<String>,
}

#[derive(Debug, Clone)]
pub enum InstallOutcome {
    /// macOS: the downloaded DMG was opened for manual installation.
    OpenedDmg(PathBuf),
    /// macOS: a detached script will swap the app bundle and relaunch it.
    RelaunchPrepared,
    /// Windows/Linux: these executables were replaced in place.
    Replaced(Vec<PathBuf>),
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// Normalize `v1.2.3` / `1.2.3-beta.1` into `(major, minor, patch)`.
pub fn parse_semver(s: &str) -> Option<(u64, u64, u64)> {
    let trimmed = s.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

/// Pick the downloadable asset for a platform from a release asset list.
/// `os` is one of "macos" | "windows" | "linux".
fn select_asset<'a>(assets: &'a [GhAsset], os: &str) -> Option<&'a GhAsset> {
    let matches = |a: &&GhAsset| -> bool {
        let n = a.name.to_ascii_lowercase();
        match os {
            "macos" => n.contains("macos") && n.contains("arm64") && n.ends_with(".dmg"),
            "windows" => n.contains("windows") && n.ends_with(".zip"),
            "linux" => n.contains("linux") && n.ends_with(".tar.gz"),
            _ => false,
        }
    };
    assets.iter().find(|a| matches(&a)).or_else(|| {
        // Fallback: any asset with the right extension for the platform.
        assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            match os {
                "macos" => n.ends_with(".dmg"),
                "windows" => n.ends_with(".zip"),
                "linux" => n.ends_with(".tar.gz"),
                _ => false,
            }
        })
    })
}

fn current_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    }
}

fn parse_release_json(json: &str, os: &str) -> std::result::Result<ReleaseInfo, String> {
    let rel: GhRelease =
        serde_json::from_str(json).map_err(|e| format!("failed to parse release JSON: {e}"))?;
    let asset = select_asset(&rel.assets, os);
    let sums = rel.assets.iter().find(|a| a.name == "SHA256SUMS");
    let clean_ver = rel
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    Ok(ReleaseInfo {
        tag_name: rel.tag_name.clone(),
        version: clean_ver,
        name: rel
            .name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(rel.tag_name),
        body: rel.body.unwrap_or_default(),
        html_url: rel.html_url,
        asset_name: asset.map(|a| a.name.clone()),
        asset_url: asset.map(|a| a.browser_download_url.clone()),
        sums_url: sums.map(|a| a.browser_download_url.clone()),
    })
}

/// Extract the expected hex digest for `filename` from `SHA256SUMS` content.
pub fn parse_sha256_for(contents: &str, filename: &str) -> Option<String> {
    for line in contents.lines() {
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name.trim_start_matches('*') == filename
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Command constructor that never opens a console window on Windows
/// (CREATE_NO_WINDOW) — important when called from the GUI-subsystem app.
fn hidden_command(program: &str) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

fn curl_bin() -> &'static str {
    // macOS ships curl at a fixed path; Windows/Linux resolve via PATH.
    if Path::new("/usr/bin/curl").exists() {
        "/usr/bin/curl"
    } else {
        "curl"
    }
}

fn run_curl(args: &[&str]) -> std::result::Result<std::process::Output, String> {
    hidden_command(curl_bin())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("failed to invoke curl: {e}"))
}

fn fetch_text(url: &str, silent: bool) -> std::result::Result<String, String> {
    let ua = format!("User-Agent: VeloDrop/{CURRENT_VERSION}");
    let (connect_timeout, max_time) = if silent { ("4", "8") } else { ("8", "20") };
    let out = run_curl(&[
        "-fsSL",
        "--connect-timeout",
        connect_timeout,
        "--max-time",
        max_time,
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        &ua,
        url,
    ])?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if err.contains("404") {
            return Ok(String::new());
        }
        return Err(if err.is_empty() {
            format!("GitHub API request failed ({})", out.status)
        } else {
            err
        });
    }
    String::from_utf8(out.stdout).map_err(|e| format!("invalid UTF-8 response: {e}"))
}

fn download_to(url: &str, dest: &Path) -> std::result::Result<(), String> {
    let ua = format!("User-Agent: VeloDrop/{CURRENT_VERSION}");
    let dest_str = dest.to_string_lossy().into_owned();
    let out = run_curl(&[
        "-fSL",
        "--connect-timeout",
        "15",
        "--max-time",
        "600",
        "-H",
        &ua,
        "-o",
        &dest_str,
        url,
    ])?;
    if !out.status.success() {
        return Err(format!(
            "download failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// Check the latest GitHub release. Returns `Some(info)` only when a strictly
/// newer version exists. `silent` uses tighter timeouts (startup checks).
pub fn check_latest_release_sync(silent: bool) -> Result<Option<ReleaseInfo>> {
    let url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let body = fetch_text(&url, silent).map_err(Error::Protocol)?;
    if body.trim().is_empty() {
        return Ok(None); // no published releases yet (404)
    }
    let info = parse_release_json(&body, current_platform()).map_err(Error::Protocol)?;
    if is_newer_version(CURRENT_VERSION, &info.version) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

fn verify_sha256(
    info: &ReleaseInfo,
    file: &Path,
    work_dir: &Path,
    stage: &mut dyn FnMut(&str),
) -> Result<()> {
    let Some(sums_url) = &info.sums_url else {
        return Ok(()); // nothing to verify against
    };
    let Some(asset_name) = &info.asset_name else {
        return Ok(());
    };
    stage("SHA-256 체크섬 검증 중...");
    let sums_path = work_dir.join("SHA256SUMS");
    download_to(sums_url, &sums_path).map_err(Error::Protocol)?;
    let contents = std::fs::read_to_string(&sums_path)?;
    let Some(expected) = parse_sha256_for(&contents, asset_name) else {
        return Ok(());
    };
    let actual = sha256_file(file)?;
    if actual != expected {
        return Err(Error::Protocol(
            "SHA-256 체크섬 불일치! 안전을 위해 업데이트를 중단합니다.".into(),
        ));
    }
    Ok(())
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn cleanup_stale_backups(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.contains(".velodrop_old_") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Download, verify and install the update described by `info`.
/// `stage` receives human-readable progress messages.
pub fn install_update(
    info: &ReleaseInfo,
    stage: &mut dyn FnMut(&str),
) -> Result<InstallOutcome> {
    let asset_url = info
        .asset_url
        .clone()
        .ok_or_else(|| Error::Protocol("this release has no asset for your platform".into()))?;
    let asset_name = info
        .asset_name
        .clone()
        .unwrap_or_else(|| "velodrop-update".into());

    let work_dir = std::env::temp_dir().join(format!("velodrop-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work_dir);
    std::fs::create_dir_all(&work_dir)?;
    let asset_path = work_dir.join(&asset_name);
    stage(&format!("다운로드 중: {asset_name}"));
    download_to(&asset_url, &asset_path).map_err(Error::Protocol)?;
    verify_sha256(info, &asset_path, &work_dir, stage)?;

    #[cfg(target_os = "macos")]
    {
        install_macos(&asset_path, &work_dir, stage)
    }
    #[cfg(not(target_os = "macos"))]
    {
        install_archive(&asset_path, &work_dir, stage)
    }
}

// ----- Windows / Linux: replace sibling executables from the archive -----

#[cfg(not(target_os = "macos"))]
fn install_archive(
    archive: &Path,
    work_dir: &Path,
    stage: &mut dyn FnMut(&str),
) -> Result<InstallOutcome> {
    stage("압축 해제 중...");
    let extract_dir = work_dir.join("extract");
    std::fs::create_dir_all(&extract_dir)?;
    // `tar` ships with Windows 10+ (bsdtar handles .zip) and all Linux distros.
    // On Windows, fall back to PowerShell `Expand-Archive` if `tar` fails
    // (e.g. older Windows 10 builds or non-ASCII paths).
    let tar_ok = hidden_command("tar")
        .args([
            "-xf",
            &archive.to_string_lossy(),
            "-C",
            &extract_dir.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !tar_ok {
        #[cfg(windows)]
        {
            let src_ps = archive.to_string_lossy().replace('\'', "''");
            let dst_ps = extract_dir.to_string_lossy().replace('\'', "''");
            let ps_cmd = format!(
                "Expand-Archive -Force -LiteralPath '{src_ps}' -DestinationPath '{dst_ps}'"
            );
            let ps_ok = hidden_command("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &ps_cmd])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ps_ok {
                return Err(Error::Protocol("archive extraction failed (tar & Expand-Archive)".into()));
            }
        }
        #[cfg(not(windows))]
        {
            return Err(Error::Protocol("archive extraction failed".into()));
        }
    }

    let exe_dir = std::env::current_exe()?
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    cleanup_stale_backups(&exe_dir);

    let mut replaced = Vec::new();
    for wanted in ["velodrop", "velodrop-gui"] {
        let Some(src) = find_file_named(&extract_dir, wanted) else {
            continue;
        };
        let dest_name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| wanted.to_string());
        let dest = exe_dir.join(&dest_name);
        stage(&format!("교체 중: {dest_name}"));
        replace_executable(&src, &dest)?;
        replaced.push(dest);
    }
    if replaced.is_empty() {
        return Err(Error::Protocol("no executables found in the update package".into()));
    }
    let _ = std::fs::remove_dir_all(work_dir);
    Ok(InstallOutcome::Replaced(replaced))
}

#[cfg(not(target_os = "macos"))]
fn find_file_named(root: &Path, base: &str) -> Option<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let stem = name.trim_end_matches(".exe");
                if stem == base {
                    return Some(path);
                }
            }
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
fn replace_executable(src: &Path, dest: &Path) -> Result<()> {
    if dest.exists() {
        // Renaming a running .exe aside works on Windows; on Linux it
        // replaces the directory entry while the old inode stays alive.
        let backup = dest.with_extension(format!("velodrop_old_{}", std::process::id()));
        let _ = std::fs::remove_file(&backup);
        std::fs::rename(dest, &backup)
            .map_err(|e| Error::Protocol(format!("failed to move old executable aside: {e}")))?;
    }
    std::fs::copy(src, dest)
        .map_err(|e| Error::Protocol(format!("failed to install {}: {e}", dest.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755));
    }
    // Backup cleanup is best-effort here; a still-running old binary keeps
    // its file locked on Windows until exit (cleaned up on the next run).
    let backup = dest.with_extension(format!("velodrop_old_{}", std::process::id()));
    let _ = std::fs::remove_file(backup);
    Ok(())
}

// ----- macOS: atomic .app swap via detached script (adapted from VeloPad) -----

#[cfg(target_os = "macos")]
fn install_macos(
    dmg_path: &Path,
    work_dir: &Path,
    stage: &mut dyn FnMut(&str),
) -> Result<InstallOutcome> {
    let exe = std::env::current_exe()?;
    let app_bundle = exe
        .ancestors()
        .find(|a| a.extension().and_then(|e| e.to_str()) == Some("app"))
        .map(|p| p.to_path_buf());
    let writable = app_bundle
        .as_ref()
        .and_then(|app| app.parent())
        .map(dir_is_writable)
        .unwrap_or(false);
    let Some(app_bundle) = app_bundle.filter(|_| writable) else {
        // Not running from a writable bundle — just open the DMG.
        let _ = Command::new("/usr/bin/open").arg(dmg_path).spawn();
        return Ok(InstallOutcome::OpenedDmg(dmg_path.to_path_buf()));
    };

    stage("DMG 마운트 중...");
    let mount_dir = work_dir.join("mnt");
    std::fs::create_dir_all(&mount_dir)?;
    let attach = Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-mountpoint",
            &mount_dir.to_string_lossy(),
            &dmg_path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| Error::Protocol(format!("failed to run hdiutil: {e}")))?;
    if !attach.status.success() {
        return Err(Error::Protocol(format!(
            "DMG 마운트 실패: {}",
            String::from_utf8_lossy(&attach.stderr).trim()
        )));
    }
    let src_app = std::fs::read_dir(&mount_dir)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"));
    let Some(src_app) = src_app else {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet", &mount_dir.to_string_lossy()])
            .output();
        return Err(Error::Protocol("DMG 안에 .app 이 없습니다.".into()));
    };

    let wait_pid: u32 = std::env::var("VELODROP_APP_PID")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or_else(std::process::id);
    let script_path = work_dir.join("apply_update.sh");
    let script = format!(
        "#!/bin/sh\n\
         set -e\n\
         PID={pid}\n\
         SRC_APP='{src}'\n\
         DST_APP='{dst}'\n\
         MNT_DIR='{mnt}'\n\
         WORK_DIR='{work}'\n\
         BACKUP=\"${{DST_APP}}.velodrop_old\"\n\
         \"$DST_APP/Contents/Resources/velodrop\" daemon stop 2>/dev/null || true\n\
         i=0\n\
         while kill -0 \"$PID\" 2>/dev/null && [ $i -lt 150 ]; do\n\
           sleep 0.1\n\
           i=$((i + 1))\n\
         done\n\
         rm -rf \"$BACKUP\"\n\
         mv \"$DST_APP\" \"$BACKUP\"\n\
         if /usr/bin/ditto \"$SRC_APP\" \"$DST_APP\"; then\n\
           rm -rf \"$BACKUP\"\n\
           /usr/bin/xattr -dr com.apple.quarantine \"$DST_APP\" 2>/dev/null || true\n\
         else\n\
           rm -rf \"$DST_APP\"\n\
           mv \"$BACKUP\" \"$DST_APP\"\n\
         fi\n\
         /usr/bin/hdiutil detach -quiet \"$MNT_DIR\" 2>/dev/null || /usr/bin/hdiutil detach -force -quiet \"$MNT_DIR\" 2>/dev/null || true\n\
         rm -rf \"$WORK_DIR\" 2>/dev/null || true\n\
         /usr/bin/open -n -a \"$DST_APP\"\n",
        pid = wait_pid,
        src = src_app.to_string_lossy().replace('\'', "'\\''"),
        dst = app_bundle.to_string_lossy().replace('\'', "'\\''"),
        mnt = mount_dir.to_string_lossy().replace('\'', "'\\''"),
        work = work_dir.to_string_lossy().replace('\'', "'\\''"),
    );
    std::fs::write(&script_path, script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755));
    }
    Command::new("/bin/sh")
        .arg(&script_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::Protocol(format!("failed to launch updater script: {e}")))?;
    // Keep work_dir (script removes it after applying).
    Ok(InstallOutcome::RelaunchPrepared)
}

#[cfg(target_os = "macos")]
fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".velodrop_write_probe_{}", std::process::id()));
    match std::fs::write(&probe, b"ok") {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Open a local folder/file with the OS file manager (hidden on Windows).
pub fn open_path(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("/usr/bin/open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let _ = hidden_command("explorer").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(path).spawn();
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("/usr/bin/open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = hidden_command("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison() {
        assert!(is_newer_version("1.0.0", "1.0.1"));
        assert!(is_newer_version("1.0.0", "v1.1.0"));
        assert!(is_newer_version("1.2.9", "2.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.2.0", "v1.1.9"));
        assert!(!is_newer_version("2.0.0", "1.9.9"));
    }

    #[test]
    fn parse_release_selects_platform_asset() {
        let sample = r#"{
            "tag_name": "v1.2.0",
            "name": "VeloDrop v1.2.0",
            "body": "notes",
            "html_url": "https://github.com/sleekhan/velodrop/releases/tag/v1.2.0",
            "assets": [
                {"name": "velodrop-1.2.0-windows-x64.zip", "browser_download_url": "https://example.com/win.zip"},
                {"name": "velodrop-1.2.0-linux-x64.tar.gz", "browser_download_url": "https://example.com/linux.tar.gz"},
                {"name": "velodrop-1.2.0-macos-arm64.dmg", "browser_download_url": "https://example.com/mac.dmg"},
                {"name": "SHA256SUMS", "browser_download_url": "https://example.com/SHA256SUMS"}
            ]
        }"#;
        let win = parse_release_json(sample, "windows").unwrap();
        assert_eq!(win.version, "1.2.0");
        assert_eq!(win.asset_name.as_deref(), Some("velodrop-1.2.0-windows-x64.zip"));
        assert!(win.sums_url.is_some());

        let mac = parse_release_json(sample, "macos").unwrap();
        assert_eq!(mac.asset_name.as_deref(), Some("velodrop-1.2.0-macos-arm64.dmg"));

        let linux = parse_release_json(sample, "linux").unwrap();
        assert_eq!(linux.asset_name.as_deref(), Some("velodrop-1.2.0-linux-x64.tar.gz"));
    }

    #[test]
    fn sha256sums_parsing() {
        let sums = "abc\n0b3a3dfd5b9e4fe52073637589ed18532fc9d38f5298510b31181dd1af484d8e  velodrop-1.0.0-macos-arm64.dmg\n";
        assert_eq!(
            parse_sha256_for(sums, "velodrop-1.0.0-macos-arm64.dmg").as_deref(),
            Some("0b3a3dfd5b9e4fe52073637589ed18532fc9d38f5298510b31181dd1af484d8e")
        );
        assert!(parse_sha256_for(sums, "missing.zip").is_none());
    }
}
