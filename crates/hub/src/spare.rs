//! The service that all of sbx's sandboxes run in, when a session on this PC has started it. It is in that session's job
//! then, and a process can't leave a job. So it has to be left out when the job is ended, or every sandbox would end with
//! that session.
use std::fs::OpenOptions;
use std::io::{Error, Result};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, ERROR_PIPE_BUSY, FILETIME, HANDLE, UNICODE_STRING,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::*;

/// How it is known. All of it has to fit, since any process can serve a pipe with that name.
pub struct Service {
    pub pipe: String,
    pub program: PathBuf,
    /// What its command line ends with.
    pub started_as: String,
}

impl Service {
    /// `None` when sbx isn't installed.
    pub fn of_sbx() -> Option<Self> {
        Some(Service {
            pipe: r"\\.\pipe\docker_kaname_sandboxd".into(),
            program: hub_core::claude::find_on_path(&["sbx.exe"])?,
            started_as: " daemon start".into(),
        })
    }

    /// Its process, if it is in this job. The pipe is only touched when one there looks like it, so never in the tests of
    /// the rest of the hub.
    fn in_job(&self, job: HANDLE) -> Option<u32> {
        let looks_like_it = |pid: &u32| {
            let process = open(*pid).ok().filter(|p| is_in(p, job))?;
            let is_program = same_file(&program_of(&process)?, &self.program);
            let line = is_program.then(|| command_line_of(&process))??;
            Some(line.trim_end().ends_with(&self.started_as))
        };
        let all = members(job).ok()?;
        let mut alike = all.into_iter().filter(|p| looks_like_it(p) == Some(true));
        let first = alike.next()?;
        let server = server_of(&self.pipe)?;
        (first == server || alike.any(|p| p == server)).then_some(server)
    }
}

/// End all that is in the job but the service and what that has started. `root` is always ended. Gives whether it did:
/// if not, the whole job still has to be ended. Takes at most `within`.
pub fn end_others(job: HANDLE, root: u32, service: &Service, within: Duration) -> bool {
    let Some(spared) = service.in_job(job) else {
        return false;
    };
    let until = Instant::now() + within;
    let end_all = || -> Result<()> {
        // Once more when the job doesn't end what is in it, for what was started meanwhile.
        for lets_go in [false, true] {
            if lets_go {
                set_limits(job, 0)?;
            }
            loop {
                let all = members(job)?;
                let family = family_of(spared, &all)?;
                if family.contains(&root) {
                    return Err(Error::other("the session belongs to the service"));
                }
                let others: Vec<u32> = all.into_iter().filter(|p| !family.contains(p)).collect();
                if others.is_empty() {
                    break;
                }
                if Instant::now() > until {
                    return Err(Error::other("it took too long"));
                }
                let ending = others.iter().map(|p| kill(*p, job));
                let ending = ending.collect::<Result<Vec<_>>>()?;
                if ending.iter().all(Option::is_none) {
                    // They are gone, and the job is about to know.
                    std::thread::sleep(Duration::from_millis(5));
                }
                for process in ending.into_iter().flatten() {
                    let left = until.saturating_duration_since(Instant::now());
                    // SAFETY: the handle is open.
                    unsafe {
                        WaitForSingleObject(process.as_raw_handle(), left.as_millis() as u32)
                    };
                }
            }
        }
        Ok(())
    };
    end_all().is_ok()
}

pub fn set_limits(job: HANDLE, flags: u32) -> Result<()> {
    // SAFETY: `limits` is the type that the information class asks for.
    unsafe {
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = flags;
        worked(SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &raw const limits as *const _,
            size_of_val(&limits) as u32,
        ))
    }
}

fn worked(result: i32) -> Result<()> {
    match result {
        0 => Err(Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Lets whoever serves a pipe know who connects, and not act as them.
const SECURITY_IDENTIFICATION: u32 = 1 << 16;

/// Who serves a named pipe. This connects to it and hangs up.
fn server_of(pipe: &str) -> Option<u32> {
    // Each of its instances can be taken for a moment.
    let busy = |e: &Error| e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32);
    let opened = (0..20).find_map(|_| {
        match OpenOptions::new()
            .access_mode(0)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(pipe)
        {
            Err(e) if busy(&e) => {
                std::thread::sleep(Duration::from_millis(10));
                None
            }
            other => Some(other),
        }
    });
    let file = opened?.ok()?;
    let mut pid = 0;
    // SAFETY: the handle is open, and `pid` takes the answer.
    let known = unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) };
    (known != 0).then_some(pid)
}

pub fn open(pid: u32) -> Result<OwnedHandle> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
    // SAFETY: the handle is checked, and owned by what is returned.
    unsafe {
        let handle = OpenProcess(access, 0, pid);
        if handle.is_null() {
            return Err(Error::last_os_error());
        }
        Ok(OwnedHandle::from_raw_handle(handle))
    }
}

fn is_in(process: &OwnedHandle, job: HANDLE) -> bool {
    let mut is = 0;
    // SAFETY: both handles are open, and `is` takes the answer.
    unsafe { IsProcessInJob(process.as_raw_handle(), job, &mut is) != 0 && is != 0 }
}

/// Gives its handle, to wait for, or `None` when it is gone. Its number can have gone to another process, so it has to
/// be in the job.
fn kill(pid: u32, job: HANDLE) -> Result<Option<OwnedHandle>> {
    let process = match open(pid) {
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => return Ok(None),
        // Only the whole job can end one that keeps others out.
        process => process?,
    };
    if !is_in(&process, job) {
        return Ok(None);
    }
    // SAFETY: the handle is open. This fails for one that is ending already.
    unsafe { TerminateProcess(process.as_raw_handle(), 1) };
    Ok(Some(process))
}

fn program_of(process: &OwnedHandle) -> Option<PathBuf> {
    let mut name = vec![0; 32 * 1024];
    let mut length = name.len() as u32;
    // SAFETY: the handle is open, and `name` has room for `length`.
    let known = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            name.as_mut_ptr(),
            &mut length,
        )
    };
    let name = std::ffi::OsString::from_wide(&name[..length as usize]);
    (known != 0).then(|| name.into())
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn command_line_of(process: &OwnedHandle) -> Option<String> {
    // The text comes after the head, in the same memory. Numbers of 8 bytes, so that the head lies as it should.
    let mut all = vec![0u64; 10 * 1024];
    // SAFETY: the handle is open and `all` has the size that is given. When it went well `all` begins with a
    // UNICODE_STRING, whose text is in `all` and as long as it says.
    unsafe {
        let status = NtQueryInformationProcess(
            process.as_raw_handle(),
            ProcessCommandLineInformation,
            all.as_mut_ptr().cast(),
            size_of_val(&all[..]) as u32,
            std::ptr::null_mut(),
        );
        if status != 0 {
            return None;
        }
        let text = &*all.as_ptr().cast::<UNICODE_STRING>();
        let letters = std::slice::from_raw_parts(text.Buffer, text.Length as usize / 2);
        Some(String::from_utf16_lossy(letters))
    }
}

fn members(job: HANDLE) -> Result<Vec<u32>> {
    const MOST: usize = 4096;
    #[repr(C)]
    struct List {
        assigned: u32,
        listed: u32,
        pids: [usize; MOST],
    }
    // SAFETY: `list` is laid out as the information class asks for, and zeroes are valid in it. With more than it has
    // room for, this fails.
    let list = unsafe {
        let mut list: Box<List> = Box::new(std::mem::zeroed());
        worked(QueryInformationJobObject(
            job,
            JobObjectBasicProcessIdList,
            &raw mut *list as *mut _,
            size_of::<List>() as u32,
            std::ptr::null_mut(),
        ))?;
        list
    };
    let listed = &list.pids[..(list.listed as usize).min(MOST)];
    Ok(listed.iter().map(|p| *p as u32).collect())
}

/// A process and all that it and its children have started, of those in the job. One whose starter has ended isn't known
/// as theirs, since it can be the session's as well, and that must not go on.
fn family_of(first: u32, members: &[u32]) -> Result<Vec<u32>> {
    let parents = parents()?;
    let mut family = vec![first];
    let mut i = 0;
    while let Some(parent) = family.get(i).copied() {
        i += 1;
        let Some(born) = open(parent).ok().and_then(|p| began(&p)) else {
            continue;
        };
        for (pid, its_parent) in &parents {
            let is_new = members.contains(pid) && !family.contains(pid);
            // An earlier process can have had the parent's number.
            let after = || open(*pid).ok().and_then(|p| began(&p)) >= Some(born);
            if *its_parent == parent && is_new && after() {
                family.push(*pid);
            }
        }
    }
    Ok(family)
}

/// All processes on the PC, each with the one that started it.
fn parents() -> Result<Vec<(u32, u32)>> {
    // SAFETY: the handle is checked and then owned, and `entry` says its size.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if all == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Err(Error::last_os_error());
        }
        let all = OwnedHandle::from_raw_handle(all);
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of_val(&entry) as u32;
        worked(Process32FirstW(all.as_raw_handle(), &mut entry))?;
        let mut found = vec![];
        loop {
            found.push((entry.th32ProcessID, entry.th32ParentProcessID));
            if Process32NextW(all.as_raw_handle(), &mut entry) == 0 {
                return Ok(found);
            }
        }
    }
}

fn began(process: &OwnedHandle) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [born, ended, kernel, user] = &mut times;
    // SAFETY: the handle is open, and each of the four takes an answer.
    let known = unsafe { GetProcessTimes(process.as_raw_handle(), born, ended, kernel, user) };
    (known != 0).then(|| (times[0].dwHighDateTime as u64) << 32 | times[0].dwLowDateTime as u64)
}
