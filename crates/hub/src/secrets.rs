//! Files that only the person's own account on this computer can read.
use std::io;
use std::path::Path;

pub fn save(path: &Path, what: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    write(&new, &lock(what)?)?;
    std::fs::rename(new, path)
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    unlock(&std::fs::read(path)?)
}

/// Encrypted by Windows with a key that belongs to the person's sign-in.
#[cfg(windows)]
fn lock(what: &[u8]) -> io::Result<Vec<u8>> {
    use windows_sys::Win32::Security::Cryptography::CryptProtectData;
    by_windows(what, |from, to| unsafe {
        let none = std::ptr::null();
        CryptProtectData(from, none, none.cast(), none.cast(), none.cast(), QUIET, to)
    })
}

#[cfg(windows)]
fn unlock(what: &[u8]) -> io::Result<Vec<u8>> {
    use windows_sys::Win32::Security::Cryptography::CryptUnprotectData;
    by_windows(what, |from, to| unsafe {
        let none = std::ptr::null();
        let name = std::ptr::null_mut();
        CryptUnprotectData(from, name, none, none.cast(), none.cast(), QUIET, to)
    })
}

#[cfg(windows)]
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB as Blob, CRYPTPROTECT_UI_FORBIDDEN as QUIET,
};

#[cfg(windows)]
fn by_windows(what: &[u8], call: impl Fn(*const Blob, *mut Blob) -> i32) -> io::Result<Vec<u8>> {
    let from = Blob {
        cbData: what.len() as u32,
        pbData: what.as_ptr().cast_mut(),
    };
    let mut to = Blob {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    if call(&from, &mut to) == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Windows has put that many bytes there, and leaves it to us to free them.
    unsafe {
        let all = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        windows_sys::Win32::Foundation::LocalFree(to.pbData.cast());
        Ok(all)
    }
}

#[cfg(windows)]
fn write(path: &Path, what: &[u8]) -> io::Result<()> {
    std::fs::write(path, what)
}

#[cfg(not(windows))]
fn lock(what: &[u8]) -> io::Result<Vec<u8>> {
    Ok(what.to_vec())
}

#[cfg(not(windows))]
fn unlock(what: &[u8]) -> io::Result<Vec<u8>> {
    Ok(what.to_vec())
}

#[cfg(not(windows))]
fn write(path: &Path, what: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600);
    options.open(path)?.write_all(what)
}

#[cfg(test)]
mod tests {
    #[test]
    fn comes_back_as_it_was() {
        let path = std::env::temp_dir().join(format!("secret-{}", uuid::Uuid::new_v4()));
        super::save(&path, b"xoxb-1").unwrap();
        assert_eq!(super::read(&path).unwrap(), b"xoxb-1");
        if cfg!(windows) {
            let there = std::fs::read(&path).unwrap();
            assert!(!there.windows(6).any(|w| w == b"xoxb-1"));
        }
        std::fs::remove_file(path).unwrap();
    }
}
