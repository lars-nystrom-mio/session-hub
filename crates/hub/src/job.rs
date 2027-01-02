//! Keeps a session's processes together, so that all of them end with it, and with the hub however it ends.
use std::process::Child;

/// A Windows job object with "kill on close". Windows closes the handle when the hub's process is gone.
#[cfg(windows)]
pub struct Job(windows_sys::Win32::Foundation::HANDLE);

// A handle may be used from any thread.
#[cfg(windows)]
unsafe impl Send for Job {}

#[cfg(windows)]
impl Job {
    pub fn around(child: &Child) -> std::io::Result<Self> {
        Self::with(child, 0)
    }

    /// Only this process, and not what it starts. `sbx` may start the service that all sandboxes on the PC run in, which
    /// must not end with one session.
    pub fn around_one(child: &Child) -> std::io::Result<Self> {
        use windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        Self::with(child, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)
    }

    fn with(child: &Child, more: u32) -> std::io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::*;
        // SAFETY: the job handle is checked before use and owned by the returned value, the child's handle is
        // open for as long as `child` is borrowed, and `limits` is the type that the information class asks for.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = Job(handle);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | more;
            let set = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &raw const limits as *const _,
                size_of_val(&limits) as u32,
            );
            if set == 0 || AssignProcessToJobObject(job.0, child.as_raw_handle()) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    /// End what is left of it.
    pub fn end(self) {}
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and isn't used again. Closing it ends what is left in the job.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Elsewhere a session notices that its input has closed. Enough for tests.
#[cfg(not(windows))]
pub struct Job;

#[cfg(not(windows))]
impl Job {
    pub fn around(_: &Child) -> std::io::Result<Self> {
        Ok(Job)
    }

    pub fn around_one(_: &Child) -> std::io::Result<Self> {
        Ok(Job)
    }

    pub fn end(self) {}
}
