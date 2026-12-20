// On Windows, puts the icon and the version information into rglight.exe, so Explorer,
// shortcuts and the taskbar show them (Explorer → Properties → Details).

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

fn windows_resources() {
    let icon = "../../assets/icon/rglight.ico";
    println!("cargo:rerun-if-changed={icon}");
    let version = env!("CARGO_PKG_VERSION");
    let mut parts = version.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    let packed = (parts.next().unwrap_or(0) << 48)
        | (parts.next().unwrap_or(0) << 32)
        | (parts.next().unwrap_or(0) << 16);
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id(icon, "1")
        .set("ProductName", "RGLight")
        .set("FileDescription", "RGLight lighting design")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set("InternalName", "rglight")
        .set("OriginalFilename", "rglight.exe")
        .set("LegalCopyright", "Copyright © 2026 the RGLight authors. Licensed under MIT OR Apache-2.0.")
        .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed)
        .set_language(0x0c09); // English (Australia)
    res.compile().expect("Windows resources failed to compile");
}
