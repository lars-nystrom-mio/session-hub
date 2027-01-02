//! What the hub's own process has used, for its log. It is read once, when the hub ends.
use std::time::Duration;

struct Used {
    ran: Duration,
    processor: Duration,
    /// The most that it had in memory at once, in bytes.
    memory: u64,
}

/// Nothing when the system doesn't tell.
pub fn line() -> Option<String> {
    read().map(|u| words(&u))
}

fn words(u: &Used) -> String {
    let s = u.ran.as_secs();
    format!(
        "the hub's own process, without the window and the sessions, ran for {} h {} min {} s and used {:.1} s of \
         processor time and at most {:.1} MB of memory",
        s / 3600,
        s / 60 % 60,
        s % 60,
        u.processor.as_secs_f64(),
        u.memory as f64 / f64::from(1 << 20)
    )
}

#[cfg(windows)]
fn read() -> Option<Used> {
    use std::time::SystemTime;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    /// From 1601, where Windows begins to count, to 1970.
    const TO_1970: Duration = Duration::from_secs(11_644_473_600);

    let [mut began, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    let mut memory = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of_val(&memory) as u32;
    // SAFETY: the handle stands for this process and needn't be closed, and everything that is written to is of the
    // type and size that the calls ask for.
    let told = unsafe {
        let me = GetCurrentProcess();
        GetProcessTimes(me, &mut began, &mut ended, &mut kernel, &mut user) != 0
            && K32GetProcessMemoryInfo(me, &mut memory, size) != 0
    };
    if !told {
        return None;
    }
    // In steps of 100 ns.
    let time = |t: FILETIME| {
        let steps = u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Duration::from_micros(steps / 10)
    };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    Some(Used {
        ran: (now.ok()? + TO_1970).checked_sub(time(began))?,
        processor: time(kernel) + time(user),
        memory: memory.PeakWorkingSetSize as u64,
    })
}

/// The app runs on Windows.
#[cfg(not(windows))]
fn read() -> Option<Used> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_words() {
        let used = Used {
            ran: Duration::from_secs(26 * 3600 + 3 * 60 + 9),
            processor: Duration::from_millis(4250),
            memory: 19 << 19,
        };
        assert_eq!(
            words(&used),
            "the hub's own process, without the window and the sessions, ran for 26 h 3 min 9 s and used 4.2 s of \
             processor time and at most 9.5 MB of memory"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_tells() {
        let used = read().unwrap();
        assert!(used.ran < Duration::from_secs(3600), "{:?}", used.ran);
        assert!(used.processor < Duration::from_secs(3600));
        assert!(used.memory > 1 << 20, "{}", used.memory);
    }
}
