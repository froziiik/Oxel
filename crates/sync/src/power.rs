//! Whether there is power and a free connection for work that nobody is waiting for.

/// Below this share of the battery, pinned repositories wait.
const ENOUGH: u8 = 30;

/// What stands in the way of work in the background, in words.
pub(crate) fn obstacle() -> Option<&'static str> {
    if battery().is_some_and(|charge| charge < ENOUGH) {
        return Some("Waits for the charger");
    }
    costly().then_some("Waits for a connection that isn't a hotspot or in Low Data Mode")
}

/// Whether the computer is on its charger, or has no battery.
pub fn plugged_in() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "IOKit", kind = "framework")]
        unsafe extern "C" {
            fn IOPSGetTimeRemainingEstimate() -> f64;
        }
        // SAFETY: takes no arguments and returns a scalar. -2 stands for "unlimited" (on AC power or no battery).
        unsafe { IOPSGetTimeRemainingEstimate() == -2. }
    }
    #[cfg(not(target_os = "macos"))]
    {
        battery().is_none()
    }
}

/// Cached [`plugged_in`] (60 s TTL) for polling and pointer prefetch.
pub fn plugged_in_cached() -> bool {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static CACHE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
    let cell = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cell.lock()
        && let Some((at, value)) = *guard
        && at.elapsed() < Duration::from_secs(60)
    {
        return value;
    }
    let value = plugged_in();
    if let Ok(mut guard) = cell.lock() {
        *guard = Some((Instant::now(), value));
    }
    value
}

/// Whether the battery has at least this share, in percent, or isn't in use. One that can't be read counts as empty.
pub fn lasts(enough: u8) -> bool {
    plugged_in() || battery().is_some_and(|charge| charge >= enough)
}

/// The charge in percent while on battery.
#[cfg(target_os = "macos")]
fn battery() -> Option<u8> {
    let out = std::process::Command::new("/usr/bin/pmset").args(["-g", "batt"]).output().ok()?;
    read_pmset(&String::from_utf8_lossy(&out.stdout))
}

/// `None` when it prints that the charger is in, or nothing about a battery.
#[cfg(any(target_os = "macos", test))]
fn read_pmset(printed: &str) -> Option<u8> {
    if !printed.contains("'Battery Power'") {
        return None;
    }
    let (before, _) = printed.split_once('%')?;
    before.rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

#[cfg(target_os = "linux")]
fn battery() -> Option<u8> {
    let read = |dir: &std::path::Path, name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let supplies = std::fs::read_dir("/sys/class/power_supply").ok()?;
    supplies.flatten().map(|entry| entry.path()).find_map(|dir| {
        // Mice and headphones have batteries too, with the scope "Device".
        let ours = read(&dir, "type").trim() == "Battery" && read(&dir, "scope").trim() != "Device";
        (ours && read(&dir, "status").trim() == "Discharging").then(|| read(&dir, "capacity").trim().parse().ok())?
    })
}

#[cfg(windows)]
fn battery() -> Option<u8> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid mutable `SYSTEM_POWER_STATUS` buffer.
    let ok = unsafe { GetSystemPowerStatus(&raw mut status) };
    (ok != 0).then(|| parse_windows_power(status.ACLineStatus, status.BatteryFlag, status.BatteryLifePercent))?
}

/// `None` when on AC power, desktop without a battery, or status is unknown.
#[cfg(any(windows, test))]
fn parse_windows_power(ac_line: u8, battery_flag: u8, percent: u8) -> Option<u8> {
    // ACLineStatus: 0 = offline (battery), 1 = online (AC), 255 = unknown.
    // BatteryFlag: 128 = no system battery, 255 = unknown.
    if ac_line != 0 || battery_flag == 128 || battery_flag == 255 {
        return None;
    }
    // BatteryLifePercent is 0..=100, or 255 when unknown while on battery.
    Some(percent.min(100))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn battery() -> Option<u8> {
    None
}

/// Whether the connection is a phone's, or the user asked for little data.
#[cfg(target_os = "macos")]
fn costly() -> bool {
    use std::ffi::c_void;
    use std::sync::{
        Once,
        atomic::{AtomicBool, Ordering},
    };

    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_path_monitor_create() -> *mut c_void;
        fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
        fn nw_path_monitor_set_update_handler(monitor: *mut c_void, handler: &block2::Block<dyn Fn(*mut c_void)>);
        fn nw_path_monitor_start(monitor: *mut c_void);
        fn nw_path_is_expensive(path: *mut c_void) -> bool;
        fn nw_path_is_constrained(path: *mut c_void) -> bool;
    }
    unsafe extern "C" {
        fn dispatch_queue_create(label: *const std::ffi::c_char, attributes: *const c_void) -> *mut c_void;
    }

    static WATCH: Once = Once::new();
    static COSTLY: AtomicBool = AtomicBool::new(false);
    WATCH.call_once(|| {
        let handler = block2::RcBlock::new(|path: *mut c_void| {
            // SAFETY: the system hands over a path that lives as long as this call.
            let costly = unsafe { nw_path_is_expensive(path) || nw_path_is_constrained(path) };
            COSTLY.store(costly, Ordering::Relaxed);
        });
        // SAFETY: the monitor and its queue are never released, so they outlive every call. The monitor copies
        // the block. All of this may be called from any thread.
        unsafe {
            let monitor = nw_path_monitor_create();
            if monitor.is_null() {
                return;
            }
            nw_path_monitor_set_queue(monitor, dispatch_queue_create(c"oxel.network".as_ptr(), std::ptr::null()));
            nw_path_monitor_set_update_handler(monitor, &handler);
            nw_path_monitor_start(monitor);
        }
        // The first answer comes right after the start.
        std::thread::sleep(std::time::Duration::from_millis(200));
    });
    COSTLY.load(Ordering::Relaxed)
}

#[cfg(target_os = "linux")]
fn costly() -> bool {
    cached_costly(|| {
        let Ok(conn) = zbus::blocking::Connection::system() else { return false };
        let Ok(proxy) = zbus::blocking::Proxy::new(
            &conn,
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
        ) else {
            return false;
        };
        proxy.get_property::<u32>("Metered").map(nm_metered_is_costly).unwrap_or(false)
    })
}

#[cfg(any(target_os = "linux", test))]
fn nm_metered_is_costly(metered: u32) -> bool {
    // NMMetered: 1 = NM_METERED_YES, 3 = NM_METERED_GUESS_YES.
    matches!(metered, 1 | 3)
}

#[cfg(windows)]
fn costly() -> bool {
    cached_costly(windows_costly)
}

#[cfg(windows)]
fn windows_costly() -> bool {
    use std::ffi::c_void;
    use std::ptr;
    use windows_sys::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows_sys::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::core::{GUID, HRESULT};

    const CLSID_NETWORK_LIST_MANAGER: GUID = GUID::from_u128(0xdcb00c01_570f_4a9b_8d69_199fdba5723b);
    const IID_INETWORK_COST_MANAGER: GUID = GUID::from_u128(0xdcb00008_570f_4a9b_8d69_199fdba5723b);

    #[repr(C)]
    struct INetworkCostManagerVtbl {
        _query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        _add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_cost: unsafe extern "system" fn(*mut c_void, *mut u32, *const c_void) -> HRESULT,
    }

    struct ComInit(bool);
    impl Drop for ComInit {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: matches a successful `CoInitializeEx` on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ComPtr(*mut c_void);
    impl Drop for ComPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is a valid `INetworkCostManager` COM interface pointer.
                unsafe {
                    let vtbl = *(self.0 as *const *const INetworkCostManagerVtbl);
                    ((*vtbl).release)(self.0);
                }
            }
        }
    }

    // SAFETY: standard COM initialization on the current thread.
    let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32) };
    if hr != S_OK && hr != S_FALSE && hr != RPC_E_CHANGED_MODE {
        return false;
    }
    let _com = ComInit(hr == S_OK || hr == S_FALSE);

    let mut raw: *mut c_void = ptr::null_mut();
    // SAFETY: valid CLSID/IID pair; receives an `INetworkCostManager` pointer on success.
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_NETWORK_LIST_MANAGER,
            ptr::null_mut(),
            CLSCTX_ALL,
            &IID_INETWORK_COST_MANAGER,
            &raw mut raw,
        )
    };
    if hr != S_OK || raw.is_null() {
        return false;
    }
    let manager = ComPtr(raw);

    let mut cost: u32 = 0;
    // SAFETY: `manager.0` is a live `INetworkCostManager` whose vtable slot 3 is `GetCost`.
    let hr = unsafe {
        let vtbl = *(manager.0 as *const *const INetworkCostManagerVtbl);
        ((*vtbl).get_cost)(manager.0, &raw mut cost, ptr::null())
    };
    hr == S_OK && windows_cost_is_costly(cost)
}

#[cfg(any(windows, test))]
fn windows_cost_is_costly(cost: u32) -> bool {
    // NLM_CONNECTION_COST: FIXED (0x2), VARIABLE (0x4), OVERDATALIMIT (0x10000),
    // ROAMING (0x40000), APPROACHINGDATALIMIT (0x80000).
    const COSTLY: u32 = 0x0002 | 0x0004 | 0x0001_0000 | 0x0004_0000 | 0x0008_0000;
    (cost & COSTLY) != 0
}

#[cfg(any(target_os = "linux", windows))]
fn cached_costly(query: fn() -> bool) -> bool {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static CACHE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
    let cell = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cell.lock()
        && let Some((at, value)) = *guard
        && at.elapsed() < Duration::from_secs(60)
    {
        return value;
    }
    let value = query();
    if let Ok(mut guard) = cell.lock() {
        *guard = Some((Instant::now(), value));
    }
    value
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn costly() -> bool {
    false
}

#[test]
fn the_charge_counts_only_on_battery() {
    let line = "-InternalBattery-0 (id=1)\t29%; discharging; 1:10 remaining present: true";
    assert_eq!(read_pmset(&format!("Now drawing from 'Battery Power'\n {line}")), Some(29));
    assert_eq!(read_pmset(&format!("Now drawing from 'AC Power'\n {line}")), None);
    assert_eq!(read_pmset(""), None);
}

#[test]
fn windows_power_status_counts_only_on_battery() {
    assert_eq!(parse_windows_power(0, 1, 25), Some(25));
    assert_eq!(parse_windows_power(0, 2, 255), Some(100));
    assert_eq!(parse_windows_power(1, 1, 25), None);
    assert_eq!(parse_windows_power(0, 128, 255), None);
    assert_eq!(parse_windows_power(255, 1, 50), None);
}

#[test]
fn metered_network_flags_match_platform_values() {
    assert!(!nm_metered_is_costly(0));
    assert!(nm_metered_is_costly(1));
    assert!(!nm_metered_is_costly(2));
    assert!(nm_metered_is_costly(3));
    assert!(!nm_metered_is_costly(4));

    assert!(!windows_cost_is_costly(0x0000));
    assert!(!windows_cost_is_costly(0x0001));
    assert!(windows_cost_is_costly(0x0002));
    assert!(windows_cost_is_costly(0x0004));
    assert!(windows_cost_is_costly(0x0001_0001));
    assert!(windows_cost_is_costly(0x0004_0000));
    assert!(windows_cost_is_costly(0x0008_0000));
}
