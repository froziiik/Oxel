//! Keep cancellation scoped to Git and its descendants.
use std::process::{Child, Command};

#[cfg(unix)]
pub(crate) struct Group(libc::pid_t);

#[cfg(unix)]
impl Group {
    pub fn spawn(command: &mut Command) -> std::io::Result<(Child, Self)> {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        // App threads block signals. Hooks must be able to receive SIGTERM.
        // SAFETY: both calls are async-signal-safe and only touch stack storage.
        unsafe {
            command.pre_exec(|| {
                let mut none = std::mem::zeroed();
                libc::sigemptyset(&mut none);
                match libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut()) {
                    0 => Ok(()),
                    code => Err(std::io::Error::from_raw_os_error(code)),
                }
            });
        }
        let child = command.spawn()?;
        let group = Self(child.id() as libc::pid_t);
        Ok((child, group))
    }
    fn signal(&self, signal: libc::c_int) -> bool {
        // SAFETY: the group is led by the child we spawned.
        unsafe { libc::killpg(self.0, signal) == 0 }
    }
    pub fn alive(&self) -> bool {
        self.signal(0)
    }
    pub fn stop(&self) {
        self.signal(libc::SIGTERM);
    }
    pub fn kill(&self) {
        self.signal(libc::SIGKILL);
    }
}

#[cfg(windows)]
pub(crate) struct Group(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
        TerminateJobObject,
    };

    impl Group {
        pub fn spawn(command: &mut Command) -> std::io::Result<(Child, Self)> {
            // SAFETY: unnamed job with default security. Transfer the new handle exactly once.
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let group = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
            unsafe {
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let _ = SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
            let mut child = command.spawn()?;
            // SAFETY: both handles remain live through the call.
            if unsafe { AssignProcessToJobObject(raw, child.as_raw_handle()) } == 0 {
                let error = std::io::Error::last_os_error();
                // One that ended already can't be in a job, and leaves nothing to stop.
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return Ok((child, group));
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            Ok((child, group))
        }
        // No SIGTERM grace period on Windows. The caller still waits for Git.
        pub fn alive(&self) -> bool {
            false
        }
        pub fn stop(&self) {
            self.kill();
        }
        pub fn kill(&self) {
            // SAFETY: the job handle is owned by this group.
            unsafe {
                TerminateJobObject(self.0.as_raw_handle(), 1);
            }
        }
    }
}
