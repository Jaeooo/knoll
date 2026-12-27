//! 명령과 그 명령이 띄운 프로세스를 한꺼번에 끝내기 위한 Windows의 작업 개체
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject};

pub struct Job(HANDLE);

impl Job {
    pub fn holding(child: &Child) -> Option<Self> {
        // SAFETY: child의 핸들은 빌린 동안 유효하고, 만든 핸들은 Drop에서 닫는다.
        unsafe {
            let job = Self(CreateJobObjectW(None, None).ok()?);
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())).ok().map(|()| job)
        }
    }

    pub fn kill(&self) {
        // SAFETY: 핸들은 self가 살아 있는 동안 유효하다.
        let _ = unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: 이 값만 가진 핸들을 한 번 닫는다. 정상으로 끝난 명령이 남긴 프로세스는 그대로 둔다.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
