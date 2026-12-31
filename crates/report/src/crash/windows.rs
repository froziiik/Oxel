//! Minimal Windows unhandled exception reports. Never allocates, walks a stack,
//! or calls into the panic hook inside the exception filter.
use super::About;
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, WriteFile};
use windows_sys::Win32::System::Diagnostics::Debug::{
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
};

struct Prepared {
    path: Vec<u16>,
    head: String,
}

static REPORT: AtomicPtr<Prepared> = AtomicPtr::new(ptr::null_mut());

pub(super) fn install(about: &About) {
    if std::fs::create_dir_all(&about.folder).is_err() {
        return;
    }
    let pid = std::process::id();
    let path = about.folder.join(format!("{:013}-{pid}-exception.txt", about.since));
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return;
    }
    wide.push(0);
    let prepared = Prepared { path: wide, head: about.head.clone() };
    // Installed once. Keep immutable storage alive for the process lifetime.
    REPORT.store(Box::into_raw(Box::new(prepared)), Ordering::Release);
    // SAFETY: `fatal` has the required `LPTOP_LEVEL_EXCEPTION_FILTER` signature and only uses static data.
    unsafe {
        SetUnhandledExceptionFilter(Some(fatal));
    }
}

unsafe extern "system" fn fatal(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: `REPORT` points to leaked immutable storage, and `info` / `ExceptionRecord` are checked for null.
    unsafe {
        if let Some(report) = REPORT.load(Ordering::Acquire).as_ref() {
            let code = if !info.is_null() {
                let record = (*info).ExceptionRecord;
                if !record.is_null() { (*record).ExceptionCode as u32 } else { 0 }
            } else {
                0
            };
            record(report, code);
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

fn record(report: &Prepared, code: u32) {
    let line = super::format_exception(code);
    // SAFETY: `report.path` is NUL-terminated UTF-16 and all buffers outlive `WriteFile`.
    unsafe {
        let handle = CreateFileW(
            report.path.as_ptr(),
            GENERIC_WRITE,
            0,
            ptr::null(),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        );
        if handle != INVALID_HANDLE_VALUE {
            write_all(handle, report.head.as_bytes());
            write_all(handle, &line);
            CloseHandle(handle);
        }
    }
}

unsafe fn write_all(handle: windows_sys::Win32::Foundation::HANDLE, bytes: &[u8]) {
    let Ok(len) = u32::try_from(bytes.len()) else { return };
    let mut written = 0u32;
    // SAFETY: caller provides an open writable handle and valid slice.
    unsafe {
        WriteFile(handle, bytes.as_ptr(), len, &raw mut written, ptr::null_mut());
    }
}

#[test]
fn exception_report_is_exclusive_and_contains_only_fixed_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("exception.txt");
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let report = Prepared { path: wide, head: "Oxel test\n".into() };
    record(&report, 0xC000_0005);
    record(&report, 0xC000_001D);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "Oxel test\nException: 0xC0000005\n");
}
