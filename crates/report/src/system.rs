/// The system and its version, such as "macOS 27.0 (aarch64)".
pub fn system() -> String {
    let name = match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    };
    let version =
        version().filter(|v| v.len() < 60 && v.chars().all(|c| c.is_ascii_alphanumeric() || " .()-".contains(c)));
    let version = version.map(|v| format!(" {v}")).unwrap_or_default();
    format!("{name}{version} ({})", std::env::consts::ARCH)
}

#[cfg(target_os = "macos")]
fn version() -> Option<String> {
    let mut text = [0u8; 64];
    let mut len = text.len();
    // SAFETY: `len` is the size of `text`, and the name ends with a zero.
    let failed = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            text.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    let text = std::ffi::CStr::from_bytes_until_nul(&text).ok()?.to_str().ok()?;
    (failed == 0 && !text.is_empty()).then(|| text.to_owned())
}

#[cfg(target_os = "linux")]
fn version() -> Option<String> {
    let about = std::fs::read_to_string("/etc/os-release").ok()?;
    let name = about.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))?;
    Some(name.trim_matches('"').to_owned())
}

#[cfg(target_os = "windows")]
fn version() -> Option<String> {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

    let mut info = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // SAFETY: `dwOSVersionInfoSize` is set to the struct size before calling `RtlGetVersion`.
    let status = unsafe { RtlGetVersion(&raw mut info) };
    (status == 0).then(|| format_windows_version(info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber))?
}

#[cfg(any(target_os = "windows", test))]
fn format_windows_version(major: u32, minor: u32, build: u32) -> Option<String> {
    if major == 0 {
        return None;
    }
    if major == 10 && minor == 0 {
        let marketing = if build >= 22_000 { 11 } else { 10 };
        Some(format!("{marketing} (build {build})"))
    } else {
        Some(format!("{major}.{minor} (build {build})"))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn version() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_versions_format_cleanly() {
        assert_eq!(format_windows_version(10, 0, 19_045).as_deref(), Some("10 (build 19045)"));
        assert_eq!(format_windows_version(10, 0, 22_000).as_deref(), Some("11 (build 22000)"));
        assert_eq!(format_windows_version(10, 0, 26_100).as_deref(), Some("11 (build 26100)"));
        assert_eq!(format_windows_version(6, 3, 9_600).as_deref(), Some("6.3 (build 9600)"));
        assert_eq!(format_windows_version(0, 0, 0), None);
        for v in [
            format_windows_version(10, 0, 19_045).unwrap(),
            format_windows_version(10, 0, 26_100).unwrap(),
            format_windows_version(6, 3, 9_600).unwrap(),
        ] {
            assert!(v.len() < 60 && v.chars().all(|c| c.is_ascii_alphanumeric() || " .()-".contains(c)), "{v}");
        }
    }
}
