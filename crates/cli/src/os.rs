use serde::Serialize;
use winreg::RegKey;
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};

const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// Windows version as reported by the registry.
#[derive(Clone, Debug, Serialize)]
pub struct OsInfo {
    pub product: String,
    pub version: String,
    pub build: String,
    pub ubr: u32,
}

pub fn info() -> OsInfo {
    read().unwrap_or_else(|_| OsInfo {
        product: "Windows".to_owned(),
        version: "unknown".to_owned(),
        build: "unknown".to_owned(),
        ubr: 0,
    })
}

fn read() -> std::io::Result<OsInfo> {
    let local_machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    let key = local_machine.open_subkey_with_flags(CURRENT_VERSION, KEY_READ)?;
    let build: String = key
        .get_value("CurrentBuild")
        .unwrap_or_else(|_| "unknown".to_owned());
    let product: String = key
        .get_value("ProductName")
        .unwrap_or_else(|_| "Windows".to_owned());
    Ok(OsInfo {
        product: normalize_product(product, &build),
        version: key
            .get_value("DisplayVersion")
            .unwrap_or_else(|_| "unknown".to_owned()),
        build,
        ubr: key.get_value("UBR").unwrap_or(0),
    })
}

/// `ProductName` still reports "Windows 10" on many Windows 11 installs.
/// The build number is the reliable source of truth.
fn normalize_product(product: String, build: &str) -> String {
    let is_windows_11 = build
        .parse::<u32>()
        .map(|build| build >= 22_000)
        .unwrap_or(false);
    if is_windows_11 && product.contains("Windows 10") {
        product.replace("Windows 10", "Windows 11")
    } else {
        product
    }
}
