//! A Windows job object, used to end a command together with the processes it started
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject};

pub struct Job(HANDLE);

impl Job {
    pub fn holding(child: &Child) -> Option<Self> {
        // SAFETY: the child's handle is valid while borrowed, and the handle we create is closed in Drop.
        unsafe {
            let job = Self(CreateJobObjectW(None, None).ok()?);
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())).ok().map(|()| job)
        }
    }

    pub fn kill(&self) {
        // SAFETY: the handle is valid while self is alive.
        let _ = unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: closes, once, a handle only this value owns. Processes left by a command that ended normally are kept.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
