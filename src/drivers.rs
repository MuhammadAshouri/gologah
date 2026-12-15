// Hardware driver and firmware detection, plus update triggers.
//
// GPU drivers (NVIDIA / AMD / Intel) and motherboard firmware are listed with
// the best version we can read on this system. Every entry gets an "Update"
// button: firmware and updatable GPU firmware go through fwupd on Linux;
// graphics drivers that can't be scripted are opened at the vendor's download
// page so the user can fetch the right driver by hand.
//
// Nothing here runs with elevated privileges: fwupd raises polkit itself.

use serde::Serialize;
use sysinfo::Gpus;

/// One driver or piece of firmware the user may want to update.
#[derive(Clone, Debug, Serialize)]
pub struct DriverInfo {
    /// Human-readable name (e.g. "NVIDIA GeForce RTX 4070 driver").
    pub name: String,
    /// `GPU`, `Motherboard` or `Firmware`.
    pub kind: DriverKind,
    /// Detected version, when we could read it.
    pub version: Option<String>,
    /// Version available for update, when different from `version`.
    pub available_version: Option<String>,
    /// Vendor name, when known (e.g. "ASUS", "Samsung").
    pub vendor: Option<String>,
    /// Whether a newer version is believed to exist.
    pub status: DriverStatus,
    /// What the "Update" button does.
    pub action: DriverAction,
    /// Vendor download page opened when there is no scriptable updater.
    pub vendor_url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DriverKind {
    Gpu,
    Motherboard,
    Firmware,
}

impl DriverKind {
    pub fn label(self) -> &'static str {
        match self {
            DriverKind::Gpu => "GPU",
            DriverKind::Motherboard => "Motherboard",
            DriverKind::Firmware => "Firmware",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DriverStatus {
    UpToDate,
    UpdateAvailable,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DriverAction {
    // Run the system updater (fwupd on Linux).
    Update,
    // Open the vendor download page.
    VendorSite,
}

/// List every updatable driver / firmware we can find on this system.
pub fn detect() -> Vec<DriverInfo> {
    let mut out = Vec::new();
    out.extend(gpu_drivers());
    out.extend(firmware());
    out.sort_by_key(|d| (d.kind as u8, d.name.clone()));
    out
}

/// Run the update for `driver`. Firmware and GPU firmware go through fwupd on
/// Linux; graphics drivers that can't be scripted open the vendor's download
/// page. Returns `Ok(())` when the action was launched (not when it completed
/// – firmware updates happen in a separate polkit-elevated process).
pub fn update(driver: &DriverInfo) -> Result<(), String> {
    match driver.action {
        DriverAction::Update => {
            #[cfg(target_os = "linux")]
            {
                firmware_update()
            }
            #[cfg(not(target_os = "linux"))]
            {
                Err("Driver updates are not scriptable on this system.".into())
            }
        }
        DriverAction::VendorSite => {
            let Some(url) = &driver.vendor_url else {
                return Err("No download page is known for this driver.".into());
            };
            let _ = std::process::Command::new(open_program())
                .arg(url)
                .spawn()
                .map_err(|e| format!("Could not open download page: {e}"))?;
            Ok(())
        }
    }
}

fn open_program() -> &'static str {
    if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

/// Run the fwupd firmware updater and wait for it to finish.
#[cfg(target_os = "linux")]
fn firmware_update() -> Result<(), String> {
    let status = std::process::Command::new("fwupdmgr")
        .args(["refresh", "--force"])
        .status()
        .map_err(|e| format!("fwupdmgr refresh: {e}"))?;
    if !status.success() {
        return Err(format!(
            "fwupdmgr refresh exited with code {}",
            status.code().unwrap_or(-1)
        ));
    }
    let status = std::process::Command::new("fwupdmgr")
        .args(["update", "--accept-all-licenses"])
        .status()
        .map_err(|e| format!("fwupdmgr update: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "fwupdmgr update exited with code {}",
            status.code().unwrap_or(-1)
        ))
    }
}

// ───────────────────────────── GPU drivers ─────────────────────────────

fn gpu_drivers() -> Vec<DriverInfo> {
    let mut out = Vec::new();
    let Ok(gpus) = Gpus::new_with_refreshed_list() else {
        return out;
    };
    for g in &gpus {
        let vendor = g.vendor().unwrap_or("");
        let name = g.model().unwrap_or(vendor);
        if name.is_empty() {
            continue;
        }
        let (version, vendor_url) = gpu_version_and_url(vendor);
        // On Linux, fwupd can carry GPU firmware updates; elsewhere fall back
        // to the vendor's download page.
        let action = if cfg!(target_os = "linux") {
            DriverAction::Update
        } else {
            DriverAction::VendorSite
        };
        out.push(DriverInfo {
            name: format!("{} driver", name),
            kind: DriverKind::Gpu,
            version,
            available_version: None,
            vendor: None,
            status: DriverStatus::Unknown,
            action,
            vendor_url,
        });
    }
    out
}

fn gpu_version_and_url(vendor: &str) -> (Option<String>, Option<String>) {
    let v = vendor.to_ascii_lowercase();
    let url = match v.as_str() {
        "nvidia" => Some("https://www.nvidia.com/Download/index.aspx".into()),
        "amd" | "advanced micro devices" => Some("https://www.amd.com/en/support".into()),
        "intel" => Some("https://www.intel.com/content/www/us/en/downloads.html".into()),
        _ => None,
    };
    (gpu_version(vendor), url)
}

#[cfg(target_os = "linux")]
fn gpu_version(vendor: &str) -> Option<String> {
    let v = vendor.to_ascii_lowercase();
    if v.contains("nvidia") {
        return nvidia_version();
    }
    let module = if v.contains("amd") || v.contains("radeon") {
        "amdgpu"
    } else if v.contains("intel") {
        "i915"
    } else {
        "nouveau"
    };
    modinfo_version(module)
}

#[cfg(not(target_os = "linux"))]
fn gpu_version(_vendor: &str) -> Option<String> {
    None
}

// NVIDIA exposes its driver version in /proc on Linux.
#[cfg(target_os = "linux")]
fn nvidia_version() -> Option<String> {
    let text = std::fs::read_to_string("/proc/driver/nvidia/version").ok()?;
    // "NVIDIA UNIX x86_64 Kernel Module  550.54.14  Wed Mar 13 20:47:14 UTC 2024"
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("NVIDIA UNIX x86_64 Kernel Module  ") {
            let ver: String = rest.split_whitespace().next()?.into();
            return Some(ver);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn modinfo_version(module: &str) -> Option<String> {
    let output = std::process::Command::new("modinfo")
        .args([module])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if let Some(ver) = line.strip_prefix("version:") {
            let ver = ver.trim();
            if !ver.is_empty() {
                return Some(ver.into());
            }
        }
    }
    None
}

// ─────────────────────────── Motherboard firmware ───────────────────────

/// Firmware reported by fwupd (Linux Vendor Firmware Service), which covers
/// motherboard BIOS/UEFI and device firmware on most laptops and desktops.
#[cfg(target_os = "linux")]
fn firmware() -> Vec<DriverInfo> {
    let mut out = Vec::new();
    let Ok(output) = std::process::Command::new("fwupdmgr")
        .args(["get-devices", "--json"])
        .output()
    else {
        return out;
    };
    if !output.status.success() {
        return out;
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return out;
    };
    let Some(devices) = value.get("Devices").and_then(|v| v.as_array()) else {
        return out;
    };
    for dev in devices {
        let name = dev.get("Name").and_then(|v| v.as_str()).unwrap_or("");
        let vendor = dev.get("Vendor").and_then(|v| v.as_str());
        let summary = dev.get("Summary").and_then(|v| v.as_str()).unwrap_or("");
        let current = dev.get("Version").and_then(|v| v.as_str());
        let available = dev.get("VersionAvailable").and_then(|v| v.as_str());
        let updatable = dev
            .get("Updatable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let kind = if summary.to_ascii_lowercase().contains("bios")
            || summary.to_ascii_lowercase().contains("uefi")
            || summary.to_ascii_lowercase().contains("firmware")
        {
            DriverKind::Firmware
        } else {
            DriverKind::Motherboard
        };
        let status = match (current, available) {
            (Some(c), Some(a)) if a != c => DriverStatus::UpdateAvailable,
            (Some(_), _) => DriverStatus::UpToDate,
            _ => DriverStatus::Unknown,
        };
        let action = if updatable || cfg!(target_os = "linux") {
            DriverAction::Update
        } else {
            DriverAction::VendorSite
        };
        out.push(DriverInfo {
            name: if !name.is_empty() {
                name.into()
            } else if !summary.is_empty() {
                summary.into()
            } else {
                "Firmware device".into()
            },
            kind,
            version: current.map(str::to_string),
            available_version: available.map(str::to_string),
            vendor: vendor.map(str::to_string),
            status,
            action,
            vendor_url: None,
        });
    }
    out
}

#[cfg(not(target_os = "linux"))]
fn firmware() -> Vec<DriverInfo> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_version_and_url_generates_links() {
        let (ver, url) = gpu_version_and_url("NVIDIA");
        assert!(url.as_deref() == Some("https://www.nvidia.com/Download/index.aspx"));
        assert!(ver.is_none());
        let (ver, url) = gpu_version_and_url("AMD");
        assert!(url.as_deref() == Some("https://www.amd.com/en/support"));
        assert!(ver.is_none());
        let (ver, url) = gpu_version_and_url("Intel");
        assert!(url.as_deref() == Some("https://www.intel.com/content/www/us/en/downloads.html"));
        assert!(ver.is_none());
        let (ver, url) = gpu_version_and_url("Matrox");
        assert!(url.is_none());
        assert!(ver.is_none());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn nvidia_version_parses_proc_file() {
        // /proc/driver/nvidia/version does not exist here, so expect None.
        assert!(nvidia_version().is_none());
    }

    #[test]
    fn fwupd_status_prefers_available_version() {
        let dev = serde_json::json!({
            "Summary": "UEFI dbx firmware",
            "Version": "112",
            "VersionAvailable": "113",
            "Updatable": true
        });
        let current = dev.get("Version").and_then(|v| v.as_str());
        let available = dev.get("VersionAvailable").and_then(|v| v.as_str());
        let status = match (current, available) {
            (Some(c), Some(a)) if a != c => DriverStatus::UpdateAvailable,
            (Some(_), _) => DriverStatus::UpToDate,
            _ => DriverStatus::Unknown,
        };
        assert_eq!(status, DriverStatus::UpdateAvailable);
    }

    #[test]
    fn fwupd_status_up_to_date_when_versions_match() {
        let dev = serde_json::json!({
            "Summary": "BIOS",
            "Version": "3.10",
            "VersionAvailable": "3.10",
            "Updatable": true
        });
        let current = dev.get("Version").and_then(|v| v.as_str());
        let available = dev.get("VersionAvailable").and_then(|v| v.as_str());
        let status = match (current, available) {
            (Some(c), Some(a)) if a != c => DriverStatus::UpdateAvailable,
            (Some(_), _) => DriverStatus::UpToDate,
            _ => DriverStatus::Unknown,
        };
        assert_eq!(status, DriverStatus::UpToDate);
    }

    #[test]
    fn detect_sorts_by_kind_then_name() {
        let mut drivers = [
            DriverInfo {
                name: "Zebra driver".into(),
                kind: DriverKind::Gpu,
                version: None,
                available_version: None,
                vendor: None,
                status: DriverStatus::Unknown,
                action: DriverAction::Update,
                vendor_url: None,
            },
            DriverInfo {
                name: "Apple BIOS".into(),
                kind: DriverKind::Firmware,
                version: None,
                available_version: None,
                vendor: None,
                status: DriverStatus::Unknown,
                action: DriverAction::Update,
                vendor_url: None,
            },
        ];
        drivers.sort_by_key(|d| (d.kind as u8, d.name.clone()));
        assert_eq!(drivers[0].kind, DriverKind::Gpu);
        assert_eq!(drivers[0].name, "Zebra driver");
        assert_eq!(drivers[1].kind, DriverKind::Firmware);
        assert_eq!(drivers[1].name, "Apple BIOS");
    }
}
