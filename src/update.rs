// Self-update from GitHub releases: find a newer release, download the
// installer for this system, check it, then hand over to a small helper that
// waits for the app to exit, runs the installer and starts the app again.
//
// Everything here is UI-free. The desktop app drives it from `src/app/update_ui.rs`.
//
// What the downloaded release file is (by extension, for the running OS):
// - Windows: `.msi` installer (preferred), or `.exe` — the portable app binary,
//            which replaces the running exe (see `replace_exe`)
// - Linux:   `.deb`
//
// Downloads must come from this repository's release page over HTTPS. When
// GitHub publishes a SHA-256 digest for the file it is checked as well.

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const REPO: &str = "Rayiumir/gologah";
pub const RELEASES_URL: &str = "https://github.com/Rayiumir/gologah/releases";

const SCRATCH_DIR: &str = "gologah-update";

// Where the .deb puts the app (`[package.metadata.deb] assets` in Cargo.toml).
const DEB_EXE: &str = "/usr/bin/gologah";

// Numbers each download's part file, so a cancelled download that is still
// winding down can't delete or overwrite the next one's.
static NEXT_PART: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    // Lower-case hex SHA-256, when GitHub provides one.
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    // `1.1.0`, without the `v` of the tag.
    pub version: String,
    pub page_url: String,
    // Release notes, flattened to plain lines.
    pub notes: String,
    // The installer for this system; `None` when the release has none.
    pub asset: Option<Asset>,
}

// ---------- Versions ----------

// `v1.2.3`, `v.1.2.3` and `1.2` all parse; anything after the digits of a
// part (`3-rc1`) is ignored.
fn parse_version(tag: &str) -> Option<Vec<u64>> {
    let digits = tag.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
    let parts: Vec<u64> = digits
        .split('.')
        .map_while(|p| {
            let n: String = p.chars().take_while(char::is_ascii_digit).collect();
            n.parse().ok()
        })
        .collect();
    (!parts.is_empty()).then_some(parts)
}

pub fn clean_version(tag: &str) -> String {
    parse_version(tag).map_or_else(
        || tag.trim().to_string(),
        |v| v.iter().map(u64::to_string).collect::<Vec<_>>().join("."),
    )
}

// True when `candidate` is a higher version than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some(mut a), Some(mut b)) = (parse_version(candidate), parse_version(current)) else {
        return false;
    };
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

// ---------- Release lookup ----------

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

// Is this file built for another CPU than `arch` (as in `std::env::consts::ARCH`)?
fn other_arch(name: &str, arch: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let arm = ["aarch64", "arm64", "armv7", "armhf"]
        .iter()
        .any(|t| name.contains(t));
    let x86 = ["x86_64", "amd64", "x64", "win64"]
        .iter()
        .any(|t| name.contains(t));
    match arch {
        "x86_64" => arm,
        "aarch64" => x86,
        _ => false,
    }
}

// Lower is better; `None` means "not an installer for this system".
fn installer_rank(name: &str, os: &str, arch: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    if other_arch(&lower, arch) {
        return None;
    }
    match os {
        "windows" if lower.ends_with(".msi") => Some(0),
        "windows" if lower.ends_with(".exe") => Some(1),
        "linux" if lower.ends_with(".deb") => Some(0),
        _ => None,
    }
}

fn is_release_url(url: &str) -> bool {
    url.starts_with(&format!("https://github.com/{REPO}/releases/download/"))
}

// Release notes as a few plain lines: no headings, bullets or emphasis marks.
fn plain_notes(markdown: &str) -> String {
    let lines: Vec<String> = markdown
        .lines()
        .map(|l| {
            let l = l.trim().trim_start_matches('#').trim();
            let l = l.strip_prefix(['-', '*', '+']).map_or(l, str::trim);
            l.replace(['`', '*', '_'], "")
        })
        .filter(|l| !l.is_empty())
        .take(8)
        .collect();
    let text = lines.join("\n");
    if text.chars().count() > 600 {
        text.chars().take(600).collect::<String>() + "…"
    } else {
        text
    }
}

// Read GitHub's "latest release" JSON. Returns `None` when it isn't newer than
// `current`, or is a draft or pre-release.
pub fn release_from_json(
    json: &str,
    current: &str,
    os: &str,
    arch: &str,
) -> Result<Option<Release>> {
    let r: ApiRelease = serde_json::from_str(json).context("unexpected GitHub release response")?;
    if r.draft || r.prerelease || !is_newer(&r.tag_name, current) {
        return Ok(None);
    }
    let asset = r
        .assets
        .into_iter()
        .filter(|a| is_release_url(&a.browser_download_url))
        .filter_map(|a| installer_rank(&a.name, os, arch).map(|rank| (rank, a)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, a)| Asset {
            sha256: a
                .digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:"))
                .map(str::to_ascii_lowercase),
            name: a.name,
            url: a.browser_download_url,
            size: a.size,
        });
    Ok(Some(Release {
        version: clean_version(&r.tag_name),
        page_url: r.html_url,
        notes: plain_notes(r.body.as_deref().unwrap_or("")),
        asset,
    }))
}

// Honours `HTTPS_PROXY` / `ALL_PROXY` like the Steam client does.
fn agent(https_only: bool) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(https_only)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .user_agent(concat!("gologah/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

// Ask GitHub for the latest release and return it when it's newer than this build.
pub fn check(current: &str) -> Result<Option<Release>> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut resp = match agent(true)
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404)) => return Ok(None), // nothing published yet
        Err(e) => {
            return Err(anyhow!(e)).context(crate::i18n::t(
                "اتصال به گیت‌هاب برقرار نشد (اینترنت یا فیلترشکن را بررسی کنید)",
                "Could not reach GitHub (check your connection or proxy)",
            ));
        }
    };
    let json = resp
        .body_mut()
        .read_to_string()
        .context("unreadable GitHub response")?;
    let release = release_from_json(&json, current, std::env::consts::OS, std::env::consts::ARCH)?;
    // Offer the download only when this copy can install it; without an asset
    // the dialog sends the user to the release page instead.
    let exe = current_exe().ok();
    Ok(release.map(|mut r| {
        r.asset = r.asset.filter(|a| {
            exe.as_deref()
                .is_some_and(|exe| plan_for(Path::new(&a.name), exe).is_ok())
        });
        r
    }))
}

// ---------- Download ----------

// Where a download waits for the helper. On Linux the `.deb` is later
// installed as root, so it must not sit in the shared, world-writable `/tmp`:
// use the user's cache folder. Windows and macOS give each user a private temp folder.
pub fn scratch_dir() -> Result<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    scratch_dir_for(
        std::env::consts::OS,
        &std::env::temp_dir(),
        env("XDG_CACHE_HOME"),
        env("HOME"),
    )
    .context("could not find the user cache directory")
}

fn scratch_dir_for(
    os: &str,
    temp: &Path,
    xdg_cache: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    match os {
        "windows" | "macos" => Some(temp.join(SCRATCH_DIR)),
        _ => xdg_cache
            .or_else(|| home.map(|h| h.join(".cache")))
            .map(|d| d.join("gologah").join("update")),
    }
}

// Remove what an earlier update left behind: the downloaded installer and,
// after a portable Windows update, the replaced exe. Called at start-up, when
// the helper from that update has long finished.
pub fn clean_scratch() {
    if let Ok(dir) = scratch_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
    // Only Windows updates leave one; elsewhere `<exe>.old` may be the user's own file.
    if cfg!(windows)
        && let Ok(exe) = current_exe()
    {
        let _ = std::fs::remove_file(old_exe(&exe));
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// Download `asset` into `dir`, reporting `(done, total)` bytes. Returns `None`
// if `cancel` was set. The file is checked against the published size and
// SHA-256 before it is returned, and a bad file is deleted.
pub fn download(
    asset: &Asset,
    dir: &Path,
    cancel: &AtomicBool,
    on_progress: impl FnMut(u64, u64),
) -> Result<Option<PathBuf>> {
    download_with(&agent(true), asset, dir, cancel, on_progress)
}

fn download_with(
    agent: &ureq::Agent,
    asset: &Asset,
    dir: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<Option<PathBuf>> {
    // Never let a name from the network choose where the file goes.
    let name = Path::new(&asset.name)
        .file_name()
        .ok_or_else(|| anyhow!("invalid file name"))?;
    std::fs::create_dir_all(dir)?;
    // The installer is later run as root: no other account may write here.
    // Changing the mode fails on a folder someone else owns, which stops the update.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).context(
            crate::i18n::t(
                "پوشه‌ی دانلود به‌روزرسانی خصوصی نشد؛ نصب انجام نشد",
                "Couldn't make the update folder private; the update was not installed",
            ),
        )?;
    }
    let target = dir.join(name);
    let part = dir.join(format!(
        "{}.{}.part",
        name.to_string_lossy(),
        NEXT_PART.fetch_add(1, Ordering::Relaxed)
    ));

    let mut resp = agent.get(&asset.url).call().context(crate::i18n::t(
        "دانلود به‌روزرسانی ناموفق بود (اینترنت یا فیلترشکن را بررسی کنید)",
        "The update download failed (check your connection or proxy)",
    ))?;
    let total = resp.body().content_length().unwrap_or(asset.size);
    let mut reader = resp.body_mut().as_reader();
    let mut file = std::fs::File::create(&part)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let (mut done, mut last_report) = (0u64, Instant::now());
    on_progress(0, total);

    let result = (|| -> Result<bool> {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let n = reader
                .read(&mut buf)
                .context("the download was interrupted")?;
            if n == 0 {
                return Ok(true);
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            done += n as u64;
            if last_report.elapsed() >= Duration::from_millis(80) {
                on_progress(done, total);
                last_report = Instant::now();
            }
        }
    })();
    drop(file);
    let finished = match result {
        Ok(f) => f,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    if !finished {
        let _ = std::fs::remove_file(&part);
        return Ok(None);
    }
    on_progress(done, total.max(done));

    let verdict = verify(asset, done, &hex(&hasher.finalize()));
    if let Err(e) = verdict {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let _ = std::fs::remove_file(&target);
    std::fs::rename(&part, &target)?;
    Ok(Some(target))
}

fn verify(asset: &Asset, size: u64, sha256: &str) -> Result<()> {
    if asset.size != 0 && size != asset.size {
        bail!(crate::tf!(
            "فایل دانلودشده کامل نیست ({} از {} بایت)",
            "The downloaded file is incomplete ({} of {} bytes)",
            size,
            asset.size
        ));
    }
    if let Some(expected) = &asset.sha256
        && !expected.eq_ignore_ascii_case(sha256)
    {
        bail!(crate::i18n::t(
            "امضای SHA-256 فایل دانلودشده با انتشار گیت‌هاب نمی‌خواند؛ نصب انجام نشد",
            "The downloaded file doesn't match the SHA-256 published on GitHub; it was not installed",
        ));
    }
    Ok(())
}

// ---------- Install and restart ----------

// What to run once the app has exited, and what to start afterwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    // Installer command; empty when there is nothing to run.
    pub install: Vec<String>,
    // Windows only: the installer needs administrator rights (`.msi`).
    pub elevate: bool,
    pub relaunch: PathBuf,
    // Windows portable build: the downloaded exe to put in place of
    // `relaunch` (with `replace_exe`) before the helper starts it.
    pub replace_with: Option<PathBuf>,
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

// The command that installs `installer` on this system.
pub fn plan_for(installer: &Path, exe: &Path) -> Result<Plan> {
    plan_for_os(std::env::consts::OS, installer, exe, on_path)
}

// `has_program` says whether a program is on PATH (a parameter so tests can fake it).
fn plan_for_os(
    os: &str,
    installer: &Path,
    exe: &Path,
    has_program: impl Fn(&str) -> bool,
) -> Result<Plan> {
    let file = installer.to_string_lossy().into_owned();
    let ext = installer
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let relaunch = exe.to_path_buf();
    match (os, ext.as_str()) {
        ("windows", "msi") => Ok(Plan {
            install: ["msiexec", "/i", &file, "/passive", "/norestart"]
                .map(String::from)
                .to_vec(),
            elevate: true,
            relaunch,
            replace_with: None,
        }),
        // Releases ship the bare app binary, not an installer: swap it in for
        // the running exe; the helper then only starts it again.
        ("windows", "exe") => Ok(Plan {
            install: Vec::new(),
            elevate: false,
            relaunch,
            replace_with: Some(installer.to_path_buf()),
        }),
        ("linux", "deb") => {
            // A .deb replaces only the copy it installed; any other copy (built
            // from source, copied by hand) would stay old and be restarted.
            if exe != Path::new(DEB_EXE) {
                bail!(crate::i18n::t(
                    "این نسخه‌ی گلوگاه از بسته‌ی deb نصب نشده است؛ نسخه‌ی جدید را دستی نصب کنید",
                    "This copy of Gologah wasn't installed from the .deb package; install the new version by hand",
                ));
            }
            // apt-get installs the .deb; Arch, Fedora and others don't have it.
            if !has_program("apt-get") {
                bail!(crate::i18n::t(
                    "نصب خودکار فقط در توزیع‌های دارای apt-get (مثل دبیان، اوبونتو و مینت) ممکن است؛ نسخه‌ی جدید را دستی نصب کنید",
                    "Automatic install needs apt-get (Debian, Ubuntu, Mint); install the new version by hand",
                ));
            }
            if !has_program("pkexec") {
                bail!(crate::i18n::t(
                    "برای نصب خودکار به pkexec (polkit) نیاز است؛ فایل را دستی نصب کنید",
                    "Automatic install needs pkexec (polkit); install the file by hand instead",
                ));
            }
            // apt resolves dependencies; the polkit dialog asks for the password.
            let install = [
                "pkexec",
                "env",
                "DEBIAN_FRONTEND=noninteractive",
                "apt-get",
                "install",
                "-y",
                &file,
            ];
            Ok(Plan {
                install: install.map(String::from).to_vec(),
                elevate: false,
                relaunch,
                replace_with: None,
            })
        }
        _ => bail!(crate::i18n::t(
            "این نوع فایل روی این سیستم خودکار نصب نمی‌شود",
            "This kind of file can't be installed automatically on this system",
        )),
    }
}

// The path to start again after the update. A binary that was replaced while
// running shows up as "… (deleted)" on Linux.
pub fn current_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let s = exe.to_string_lossy();
    Ok(PathBuf::from(s.strip_suffix(" (deleted)").unwrap_or(&s)))
}

// Where the replaced exe is kept until the next start: `gologah.exe.old`.
pub fn old_exe(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(".old");
    PathBuf::from(name)
}

// Put `new` in place of the running app binary `exe`. Windows lets a running
// exe be renamed but not overwritten, so the old one is moved aside first
// (removed at the next start by `clean_scratch`) and put back if the copy fails.
// Copy, not rename: the download may be on another drive.
pub fn replace_exe(new: &Path, exe: &Path) -> Result<()> {
    let old = old_exe(exe);
    let _ = std::fs::remove_file(&old); // left by an update whose cleanup never ran
    std::fs::rename(exe, &old).context(crate::i18n::t(
        "فایل برنامه جایگزین نشد (پوشه‌ی برنامه قابل نوشتن نیست)؛ نسخه‌ی جدید را دستی نصب کنید",
        "Couldn't replace the app file (its folder isn't writable); install the new version by hand",
    ))?;
    if let Err(e) = std::fs::copy(new, exe) {
        let _ = std::fs::rename(&old, exe); // keep a working app
        return Err(anyhow!(e)).context(crate::i18n::t(
            "کپی نسخه‌ی جدید ناموفق بود؛ نسخه‌ی فعلی دست‌نخورده ماند",
            "Copying the new version failed; the current version was left as it was",
        ));
    }
    Ok(())
}

// Undo `replace_exe`: put the old exe back (used when the helper can't start).
pub fn restore_exe(exe: &Path) -> std::io::Result<()> {
    std::fs::rename(old_exe(exe), exe)
}

// Start a detached helper that waits for process `pid` to exit, runs the
// installer, and then starts the app again (also when the install failed, so
// the user is never left without the app).
#[cfg(unix)]
pub fn spawn_helper(plan: &Plan, pid: u32) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let script = r#"pid=$1; relaunch=$2; shift 2
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
"$@"
exec "$relaunch""#;
    Command::new("sh")
        .args(["-c", script, "sh", &pid.to_string()])
        .arg(&plan.relaunch)
        .args(&plan.install)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0) // outlives this process
        .spawn()
        .map(drop)
}

// The PowerShell the Windows helper runs: wait for `pid` to exit, run the
// installer (if there is one) and wait for it, then start the app again.
#[cfg(any(windows, test))]
fn windows_script(plan: &Plan, pid: u32) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let mut script = format!("Wait-Process -Id {pid} -ErrorAction SilentlyContinue; ");
    if let Some((program, args)) = plan.install.split_first() {
        script += &format!("Start-Process -FilePath {} -Wait", q(program));
        if !args.is_empty() {
            let list: Vec<String> = args.iter().map(|a| q(a)).collect();
            script += &format!(" -ArgumentList {}", list.join(","));
        }
        if plan.elevate {
            script += " -Verb RunAs";
        }
        script += "; ";
    }
    script
        + &format!(
            "Start-Process -FilePath {}",
            q(&plan.relaunch.to_string_lossy())
        )
}

#[cfg(windows)]
pub fn spawn_helper(plan: &Plan, pid: u32) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let script = windows_script(plan, pid);
    Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .map(drop)
}

#[cfg(not(any(unix, windows)))]
pub fn spawn_helper(_: &Plan, _: u32) -> std::io::Result<()> {
    Err(std::io::Error::other(
        "automatic updates are not supported on this system",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const DL: &str = "https://github.com/Rayiumir/gologah/releases/download";

    // GitHub's "latest release" JSON; `extra` is one more asset (a JSON value) to add.
    fn payload(tag: &str, extra: Option<serde_json::Value>) -> String {
        let asset = |name: &str, size: u64| serde_json::json!({ "name": name, "size": size, "browser_download_url": format!("{DL}/{tag}/{name}") });
        let mut first = asset("gologah_1.1.0_amd64.deb", 9_420_000);
        first["digest"] = "sha256:ABCDEF".into();
        let mut assets = vec![
            first,
            asset("gologah_1.1.0_arm64.deb", 9_000_000),
            asset("gologah-setup.exe", 8_800_000),
            asset("gologah.msi", 8_700_000),
            asset("SHA256SUMS.txt", 300),
        ];
        assets.extend(extra);
        serde_json::json!({
            "tag_name": tag,
            "html_url": format!("https://github.com/Rayiumir/gologah/releases/tag/{tag}"),
            "draft": false,
            "prerelease": false,
            "body": "## What's new\r\n- **Faster** scan\r\n- `Steam` search fix\r\n\r\n",
            "assets": assets,
        })
        .to_string()
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("v1.1.0", "1.0.0"));
        assert!(is_newer("v.1.0.1", "1.0.0")); // the odd tag style of v.1.0.0
        assert!(is_newer("1.10.0", "1.9.9")); // not a string comparison
        assert!(is_newer("2", "1.9"));
        assert!(!is_newer("v1.0.0", "1.0.0"));
        assert!(!is_newer("1.0", "1.0.0"));
        assert!(!is_newer("0.9.9", "1.0.0"));
        assert!(!is_newer("nightly", "1.0.0"));
        assert_eq!(clean_version("v.1.2.3-rc1"), "1.2.3");
    }

    #[test]
    fn picks_the_installer_for_each_system() {
        let json = payload("v1.1.0", None);
        let pick = |os, arch| {
            release_from_json(&json, "1.0.0", os, arch)
                .unwrap()
                .unwrap()
                .asset
                .map(|a| a.name)
        };
        assert_eq!(
            pick("linux", "x86_64").as_deref(),
            Some("gologah_1.1.0_amd64.deb")
        );
        assert_eq!(
            pick("linux", "aarch64").as_deref(),
            Some("gologah_1.1.0_arm64.deb")
        );
        assert_eq!(pick("windows", "x86_64").as_deref(), Some("gologah.msi")); // .msi before .exe
        assert_eq!(pick("macos", "aarch64"), None);
    }

    #[test]
    fn release_details_are_read() {
        let r = release_from_json(&payload("v1.1.0", None), "1.0.0", "linux", "x86_64")
            .unwrap()
            .unwrap();
        assert_eq!(r.version, "1.1.0");
        assert_eq!(r.notes, "What's new\nFaster scan\nSteam search fix");
        let a = r.asset.unwrap();
        assert_eq!((a.size, a.sha256.as_deref()), (9_420_000, Some("abcdef")));
    }

    #[test]
    fn nothing_to_offer_when_not_newer_or_not_final() {
        assert!(
            release_from_json(&payload("v1.0.0", None), "1.0.0", "linux", "x86_64")
                .unwrap()
                .is_none()
        );
        let pre = payload("v2.0.0", None).replace(r#""prerelease":false"#, r#""prerelease":true"#);
        assert!(
            release_from_json(&pre, "1.0.0", "linux", "x86_64")
                .unwrap()
                .is_none()
        );
        assert!(release_from_json("not json", "1.0.0", "linux", "x86_64").is_err());
    }

    #[test]
    fn files_from_other_places_are_never_offered() {
        let evil = serde_json::json!({ "name": "gologah_9.deb", "size": 1,
            "browser_download_url": "https://evil.example/gologah_9.deb" });
        let json = payload("v1.1.0", Some(evil)).replace("gologah_1.1.0_amd64.deb", "x.txt");
        let r = release_from_json(&json, "1.0.0", "linux", "x86_64")
            .unwrap()
            .unwrap();
        assert!(
            r.asset.is_none(),
            "an installer from another host was accepted"
        );
    }

    // A one-shot HTTP server on localhost that sends `body`.
    fn serve(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/gologah.deb", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut req = [0u8; 2048];
            let _ = sock.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            sock.write_all(head.as_bytes()).unwrap();
            for chunk in body.chunks(32 * 1024) {
                let _ = sock.write_all(chunk);
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        url
    }

    fn local_agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .https_only(false)
            .proxy(None)
            .build()
            .into()
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gologah-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn asset_for(body: &[u8], url: String) -> Asset {
        Asset {
            name: "gologah.deb".into(),
            url,
            size: body.len() as u64,
            sha256: Some(hex(&Sha256::digest(body))),
        }
    }

    #[test]
    fn downloads_reports_progress_and_verifies() {
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let asset = asset_for(&body, serve(body.clone()));
        let dir = temp("ok");
        let mut seen = Vec::new();
        let path = download_with(
            &local_agent(),
            &asset,
            &dir,
            &AtomicBool::new(false),
            |d, t| seen.push((d, t)),
        )
        .unwrap()
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), body);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("gologah.deb")]);
        assert_eq!(seen.first(), Some(&(0, 300_000)));
        assert_eq!(seen.last(), Some(&(300_000, 300_000)));
        assert!(
            seen.windows(2).all(|w| w[0].0 <= w[1].0),
            "progress went backwards"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn linux_downloads_stay_out_of_the_shared_temp_folder() {
        let tmp = Path::new("/tmp");
        let dir = |xdg: Option<&str>, home: Option<&str>| {
            scratch_dir_for(
                "linux",
                tmp,
                xdg.map(PathBuf::from),
                home.map(PathBuf::from),
            )
        };
        assert_eq!(
            dir(Some("/c"), Some("/h")),
            Some(PathBuf::from("/c/gologah/update"))
        );
        assert_eq!(
            dir(None, Some("/h")),
            Some(PathBuf::from("/h/.cache/gologah/update"))
        );
        assert_eq!(dir(None, None), None); // no private folder: refuse rather than use /tmp
        let win = Path::new(r"C:\Users\me\AppData\Local\Temp");
        assert_eq!(
            scratch_dir_for("windows", win, None, None),
            Some(win.join("gologah-update"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_download_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let body = vec![1u8; 10_000];
        let asset = asset_for(&body, serve(body.clone()));
        let dir = temp("private");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        download_with(
            &local_agent(),
            &asset,
            &dir,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap()
        .unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "the update folder is open to other accounts");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tampered_file_is_rejected_and_deleted() {
        let body = vec![7u8; 50_000];
        let mut asset = asset_for(&body, serve(body.clone()));
        asset.sha256 = Some("0".repeat(64));
        let dir = temp("bad");
        let err = download_with(
            &local_agent(),
            &asset,
            &dir,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("SHA-256"), "{err}");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "a rejected file was left behind"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_short_file_is_rejected() {
        let body = vec![1u8; 10_000];
        let mut asset = asset_for(&body, serve(body.clone()));
        asset.size = 20_000;
        let dir = temp("short");
        assert!(
            download_with(
                &local_agent(),
                &asset,
                &dir,
                &AtomicBool::new(false),
                |_, _| {}
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancelling_stops_and_cleans_up() {
        let body = vec![3u8; 3_000_000]; // slow enough for a progress report mid-way
        let asset = asset_for(&body, serve(body.clone()));
        let dir = temp("cancel");
        let cancel = AtomicBool::new(false);
        let out = download_with(&local_agent(), &asset, &dir, &cancel, |d, _| {
            if d > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap();
        assert!(out.is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_cancelled_download_cannot_clobber_the_next_one() {
        use std::sync::mpsc::channel;
        let body: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let first = asset_for(&body, serve(body.clone()));
        let second = asset_for(&body, serve(body.clone()));
        let dir = temp("overlap");
        let (first_started_tx, first_started) = channel::<()>();
        let (second_started, second_started_rx) = channel::<()>();
        let first_dir = dir.clone();
        // The first download is cancelled only once the second has made its file.
        let first_thread = std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            let mut signalled = false;
            download_with(&local_agent(), &first, &first_dir, &cancel, |done, _| {
                if done > 0 && !signalled {
                    signalled = true;
                    first_started_tx.send(()).unwrap();
                    second_started_rx.recv().unwrap();
                    cancel.store(true, Ordering::Relaxed);
                }
            })
            .map_err(|e| e.to_string())
        });
        first_started.recv().unwrap();
        let mut first_thread = Some(first_thread);
        let mut first_result = None;
        let path = download_with(
            &local_agent(),
            &second,
            &dir,
            &AtomicBool::new(false),
            |done, _| {
                if done > 0
                    && let Some(t) = first_thread.take()
                {
                    second_started.send(()).unwrap();
                    // The cancelled download cleans up while this one is mid-way.
                    first_result = Some(t.join().unwrap());
                }
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            first_result,
            Some(Ok(None)),
            "the first download wasn't cancelled"
        );
        assert_eq!(std::fs::read(&path).unwrap(), body);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("gologah.deb")]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_name_cannot_escape_the_download_folder() {
        let body = vec![1u8; 1000];
        let mut asset = asset_for(&body, serve(body.clone()));
        asset.name = "../../escaped.deb".into();
        let dir = temp("escape");
        let path = download_with(
            &local_agent(),
            &asset,
            &dir,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(path, dir.join("escaped.deb"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn helper_waits_installs_then_starts_the_app_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("helper");
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("log");
        let script = |name: &str, line: &str| {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{line}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let installer = script(
            "install.sh",
            &format!("echo installed:$1 >> {}", log.display()),
        );
        let app = script("app.sh", &format!("echo started >> {}", log.display()));
        // Stands in for the running app: the helper must wait until it is gone.
        let mut running = std::process::Command::new("sleep")
            .arg("1")
            .spawn()
            .unwrap();
        let plan = Plan {
            install: vec![installer.to_string_lossy().into(), "pkg.deb".into()],
            elevate: false,
            relaunch: app,
            replace_with: None,
        };
        let began = Instant::now();
        spawn_helper(&plan, running.id()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            !log.exists(),
            "the installer ran while the app was still running"
        );
        running.wait().unwrap();
        for _ in 0..50 {
            if std::fs::read_to_string(&log).is_ok_and(|s| s.contains("started")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "installed:pkg.deb\nstarted\n"
        );
        assert!(began.elapsed() >= Duration::from_millis(900));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn helper_starts_the_app_even_when_the_install_fails() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("helper-fail");
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("started");
        let app = dir.join("app.sh");
        std::fs::write(&app, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
        std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).unwrap();
        let plan = Plan {
            install: vec!["false".into()],
            elevate: false,
            relaunch: app,
            replace_with: None,
        };
        spawn_helper(&plan, 0x7fff_fff0).unwrap(); // no such process: starts at once
        for _ in 0..50 {
            if marker.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(marker.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deb_install_goes_through_polkit_and_apt() {
        let deb = Path::new("/home/me/.cache/gologah/update/gologah_1.2.0-1_amd64.deb");
        let exe = Path::new("/usr/bin/gologah");
        let p = plan_for_os("linux", deb, exe, |_| true).unwrap();
        assert_eq!(p.install[0], "pkexec");
        assert!(p.install.contains(&"apt-get".to_string()));
        assert_eq!(
            p.install.last().unwrap(),
            "/home/me/.cache/gologah/update/gologah_1.2.0-1_amd64.deb"
        );
        assert_eq!(p.relaunch, exe);
        assert!(plan_for_os("linux", Path::new("/tmp/x.rpm"), exe, |_| true).is_err());
    }

    #[test]
    fn deb_install_is_refused_where_it_cannot_work() {
        let deb = Path::new("/tmp/gologah.deb");
        let exe = Path::new("/usr/bin/gologah");
        // Built from source or copied elsewhere: the .deb would install a second copy.
        let other = Path::new("/home/me/gologah/target/release/gologah");
        assert!(plan_for_os("linux", deb, other, |_| true).is_err());
        // Arch, Fedora…: polkit is there, apt-get is not.
        assert!(plan_for_os("linux", deb, exe, |p| p == "pkexec").is_err());
        // Debian without polkit.
        assert!(plan_for_os("linux", deb, exe, |p| p == "apt-get").is_err());
    }

    #[test]
    fn a_windows_exe_replaces_the_app_instead_of_running_it() {
        let exe = Path::new(r"C:\Apps\gologah.exe");
        let new = Path::new(r"C:\Temp\gologah-update\gologah-1.2.0-1-windows-x86_64.exe");
        let plan = plan_for_os("windows", new, exe, |_| false).unwrap();
        assert!(
            plan.install.is_empty(),
            "a portable exe must not be run as an installer"
        );
        assert_eq!(plan.replace_with.as_deref(), Some(new));
        assert_eq!(plan.relaunch, exe);
        assert!(!plan.elevate);

        let msi =
            plan_for_os("windows", Path::new(r"C:\Temp\gologah.msi"), exe, |_| false).unwrap();
        assert_eq!(msi.install[0], "msiexec");
        assert!(msi.elevate && msi.replace_with.is_none());
    }

    #[test]
    fn replacing_the_app_keeps_the_old_one_aside() {
        let dir = temp("replace");
        std::fs::create_dir_all(&dir).unwrap();
        let (exe, new) = (dir.join("gologah.exe"), dir.join("download.exe"));
        std::fs::write(&exe, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        std::fs::write(old_exe(&exe), "stale").unwrap(); // from an earlier update
        replace_exe(&new, &exe).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(old_exe(&exe)).unwrap(), "old");
        assert_eq!(old_exe(&exe), dir.join("gologah.exe.old"));
        restore_exe(&exe).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        assert!(!old_exe(&exe).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_replace_puts_the_old_app_back() {
        let dir = temp("replace-fail");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("gologah.exe");
        std::fs::write(&exe, "old").unwrap();
        assert!(replace_exe(&dir.join("missing.exe"), &exe).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        assert!(!old_exe(&exe).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn windows_script_runs_the_msi_elevated_then_restarts() {
        let plan = Plan {
            install: [
                "msiexec",
                "/i",
                r"C:\Temp\gologah.msi",
                "/passive",
                "/norestart",
            ]
            .map(String::from)
            .to_vec(),
            elevate: true,
            relaunch: PathBuf::from(r"C:\Apps\gologah.exe"),
            replace_with: None,
        };
        assert_eq!(
            windows_script(&plan, 42),
            r"Wait-Process -Id 42 -ErrorAction SilentlyContinue; Start-Process -FilePath 'msiexec' -Wait -ArgumentList '/i','C:\Temp\gologah.msi','/passive','/norestart' -Verb RunAs; Start-Process -FilePath 'C:\Apps\gologah.exe'"
        );
    }

    #[test]
    fn windows_script_without_an_installer_only_waits_and_restarts() {
        let plan = Plan {
            install: Vec::new(),
            elevate: false,
            relaunch: PathBuf::from(r"C:\Users\O'Brien\gologah.exe"),
            replace_with: Some(PathBuf::from(r"C:\Temp\new.exe")),
        };
        assert_eq!(
            windows_script(&plan, 7),
            r"Wait-Process -Id 7 -ErrorAction SilentlyContinue; Start-Process -FilePath 'C:\Users\O''Brien\gologah.exe'"
        );
    }
}
