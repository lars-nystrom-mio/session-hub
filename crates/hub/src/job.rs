//! Keeps a session's processes together, so that all of them end with it, and with the hub however it ends.
#[cfg(windows)]
use crate::spare::{Service, end_others, set_limits};
use std::process::Child;
#[cfg(windows)]
use std::time::Duration;

/// How long a session's processes get to end while sbx's service is left out.
#[cfg(windows)]
const TIME_TO_END: Duration = Duration::from_secs(2);

/// A Windows job object with "kill on close". Windows closes the handle when the hub's process is gone.
#[cfg(windows)]
pub struct Job {
    handle: windows_sys::Win32::Foundation::HANDLE,
    /// The process that it was made for.
    root: u32,
}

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
        // SAFETY: the job handle is checked before use and owned by the returned value, and the child's handle is
        // open for as long as `child` is borrowed.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = Job {
                handle,
                root: child.id(),
            };
            set_limits(handle, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | more)?;
            if AssignProcessToJobObject(handle, child.as_raw_handle()) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    /// End what is left of it, without the service that all sandboxes on the PC run in, if a session has started it.
    /// Takes a moment then.
    pub fn end(self) {
        self.end_without(Service::of_sbx().as_ref());
    }

    fn end_without(self, service: Option<&Service>) {
        if service.is_none_or(|s| !end_others(self.handle, self.root, s, TIME_TO_END)) {
            // SAFETY: the handle is ours. Closing it is enough, unless `end_others` came halfway.
            unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(self.handle, 1) };
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and isn't used again. Closing it ends what is left in the job.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::spare::open;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::io::{AsRawHandle, OwnedHandle};
    use std::process::{Command, Stdio};
    use std::time::Instant;
    use uuid::Uuid;
    use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_TIMEOUT};
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::CreateNamedPipeW;
    use windows_sys::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};

    const ROLE: &str = "HUB_TEST_ROLE";
    const PIPE: &str = "HUB_TEST_PIPE";
    const LONG: Duration = Duration::from_secs(20);

    /// This program, which then runs only `a_program`.
    fn program(role: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["job::tests::a_program", "--exact", "--nocapture"]);
        c.env(ROLE, role);
        c
    }

    /// What the processes in the tests do. By itself it does nothing.
    #[test]
    fn a_program() {
        let Ok(role) = std::env::var(ROLE) else {
            return;
        };
        let starts: &[&str] = match role.as_str() {
            "session" => {
                // The job is there first.
                std::io::stdin().read_line(&mut String::new()).unwrap();
                &["service", "other"]
            }
            "service" => {
                let name = std::env::var(PIPE).unwrap() + "\0";
                let name: Vec<u16> = name.encode_utf16().collect();
                // SAFETY: the name ends with a zero.
                let pipe = unsafe {
                    let none = std::ptr::null();
                    CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_DUPLEX, 0, 1, 0, 0, 0, none)
                };
                assert_ne!(pipe, INVALID_HANDLE_VALUE);
                &["child"]
            }
            _ => &[],
        };
        let _started: Vec<Child> = starts.iter().map(|s| program(s).spawn().unwrap()).collect();
        println!("\nis {role} {}", std::process::id());
        std::thread::sleep(3 * LONG);
    }

    struct Programs {
        job: Option<Job>,
        session: Child,
        service: Service,
        all: HashMap<String, OwnedHandle>,
    }

    impl Programs {
        fn new() -> Self {
            let pipe = format!(r"\\.\pipe\hub-test-{}", Uuid::new_v4());
            let mut session = program("session")
                .env(PIPE, &pipe)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let job = Job::around(&session).unwrap();
            session.stdin.take().unwrap().write_all(b"go\n").unwrap();
            let out = BufReader::new(session.stdout.take().unwrap());
            let said = out.lines().map_while(Result::ok).filter_map(|l| {
                let (role, pid) = l.strip_prefix("is ")?.split_once(' ')?;
                Some((role.to_string(), open(pid.parse().unwrap()).unwrap()))
            });
            Programs {
                job: Some(job),
                all: said.take(4).collect(),
                session,
                service: Service {
                    pipe,
                    program: std::env::current_exe().unwrap(),
                    started_as: " --nocapture".into(),
                },
            }
        }

        /// End the job, and give who is still there.
        fn end(&mut self) -> Vec<&str> {
            let began = Instant::now();
            self.job.take().unwrap().end_without(Some(&self.service));
            println!("took {:?}", began.elapsed());
            assert!(began.elapsed() < TIME_TO_END);
            self.left()
        }

        fn left(&self) -> Vec<&str> {
            // They go on for a moment after they were ended.
            std::thread::sleep(Duration::from_millis(500));
            let is_there = |p: &OwnedHandle| {
                // SAFETY: the handle is open.
                unsafe { WaitForSingleObject(p.as_raw_handle(), 0) == WAIT_TIMEOUT }
            };
            let all = self.all.iter().filter(|(_, p)| is_there(p));
            let mut left: Vec<&str> = all.map(|(role, _)| role.as_str()).collect();
            left.sort();
            left
        }
    }

    impl Drop for Programs {
        fn drop(&mut self) {
            for p in self.all.values() {
                // SAFETY: the handle is open.
                unsafe { TerminateProcess(p.as_raw_handle(), 1) };
            }
            let _ = self.session.wait();
        }
    }

    #[test]
    fn the_service_goes_on_without_the_session() {
        let mut p = Programs::new();
        assert_eq!(p.left(), ["child", "other", "service", "session"]);
        assert_eq!(p.end(), ["child", "service"]);
    }

    #[test]
    fn also_when_the_session_has_ended_by_itself() {
        let mut p = Programs::new();
        p.session.kill().unwrap();
        p.session.wait().unwrap();
        assert_eq!(p.end(), ["child", "service"]);
    }

    #[test]
    fn all_end_when_it_is_not_certain() {
        let wrong: [fn(&mut Service); 3] = [
            |s| s.pipe += "-other",
            |s| s.program = std::env::var_os("COMSPEC").unwrap().into(),
            |s| s.started_as = " daemon start".into(),
        ];
        for change in wrong {
            let mut p = Programs::new();
            change(&mut p.service);
            assert!(p.end().is_empty());
        }
    }

    #[test]
    fn the_session_always_ends() {
        // As if it was the service itself.
        let mut p = Programs::new();
        let service = p.all["service"].as_raw_handle();
        // SAFETY: the handle is open.
        p.job.as_mut().unwrap().root =
            unsafe { windows_sys::Win32::System::Threading::GetProcessId(service) };
        assert!(p.end().is_empty());
    }

    #[test]
    fn a_service_outside_the_job_is_left_alone() {
        let (mut mine, other) = (Programs::new(), Programs::new());
        mine.service.pipe = other.service.pipe.clone();
        assert!(mine.end().is_empty());
        assert_eq!(other.left().len(), 4);
    }
}
