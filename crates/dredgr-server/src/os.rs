//! The few file calls whose Unix and Windows forms differ: a file's size and
//! identity, a read at an offset, and the names SQLite is given. Elsewhere a Unix-only call has
//! its Windows side next to it.

use std::borrow::Cow;
use std::fs::File;
use std::path::Path;

/// A SQLite file opened read-write (no mutex: one thread at a time). On Windows through SQLite's
/// `win32-longpath` VFS and [`sqlite_path`]'s verbatim name: SQLite does not add `\\?\`
/// itself, so its `CreateFileW` fails past 260 characters, and its default VFS silently cuts a
/// name at 1,040 bytes.
pub fn open_sqlite(path: &Path) -> rusqlite::Result<rusqlite::Connection> {
    open_sqlite_with(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
}

/// A SQLite file opened read-only, as [`open_sqlite`] opens one read-write.
pub fn open_sqlite_read_only(path: &Path) -> rusqlite::Result<rusqlite::Connection> {
    open_sqlite_with(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn open_sqlite_with(path: &Path, flags: rusqlite::OpenFlags) -> rusqlite::Result<rusqlite::Connection> {
    let flags = flags | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    #[cfg(windows)]
    {
        let path = sqlite_path(path).map_err(|_| rusqlite::Error::InvalidPath(path.to_path_buf()))?;
        rusqlite::Connection::open_with_flags_and_vfs(path, flags, "win32-longpath")
    }
    #[cfg(not(windows))]
    rusqlite::Connection::open_with_flags(path, flags)
}

/// The name SQLite is given for a file (also `VACUUM INTO`'s): the path itself on Unix; on
/// Windows its absolute verbatim form, `\\?\C:\...` or `\\?\UNC\server\share\...`, which
/// Windows opens at any length without the system's long-path setting.
#[cfg(not(windows))]
pub fn sqlite_path(path: &Path) -> std::io::Result<Cow<'_, Path>> {
    Ok(Cow::Borrowed(path))
}

/// The name SQLite is given for a file (also `VACUUM INTO`'s): the path itself on Unix; on
/// Windows its absolute verbatim form, `\\?\C:\...` or `\\?\UNC\server\share\...`, which
/// Windows opens at any length without the system's long-path setting.
#[cfg(windows)]
pub fn sqlite_path(path: &Path) -> std::io::Result<Cow<'_, Path>> {
    // `/` turned to `\`, `.` and `..` resolved: a verbatim name is taken as it is.
    let full = std::path::absolute(path)?;
    let Some(s) = full.to_str() else {
        return Err(std::io::Error::other("the path is not UTF-8"));
    };
    Ok(Cow::Owned(if s.starts_with(r"\\?\") || s.starts_with(r"\\.\") {
        full
    } else if let Some(unc) = s.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}").into()
    } else {
        format!(r"\\?\{s}").into()
    }))
}

/// The file's size and what tells it from another on its volume while it exists: the inode on
/// Unix, the file index on Windows (NTFS's file ID; a rename keeps it, a file put in another's
/// place has its own). One call either way.
#[cfg(unix)]
pub fn len_and_id(file: &File) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    let m = file.metadata()?;
    Ok((m.len(), m.ino()))
}

/// The file's size and what tells it from another on its volume while it exists: the inode on
/// Unix, the file index on Windows (NTFS's file ID; a rename keeps it, a file put in another's
/// place has its own). One call either way.
#[cfg(windows)]
pub fn len_and_id(file: &File) -> std::io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    // SAFETY: a zeroed record is valid; the call writes it only.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is the open file's, borrowed for the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let join = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    Ok((join(info.nFileSizeHigh, info.nFileSizeLow), join(info.nFileIndexHigh, info.nFileIndexLow)))
}

/// Fills `buf` from the file at `offset`. On Windows the file's own position moves too; its
/// callers read only at offsets.
pub fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        let (mut buf, mut offset) = (buf, offset);
        while !buf.is_empty() {
            match std::os::windows::fs::FileExt::seek_read(file, buf, offset) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_told_by_its_id_and_read_at_offsets() {
        let dir = std::env::temp_dir().join(format!("dredgr-os-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, b"0123456789").expect("a");
        std::fs::write(&b, b"x").expect("b");
        let fa = File::open(&a).expect("open a");
        let (len, id) = len_and_id(&fa).expect("id");
        assert_eq!(len, 10);
        assert_eq!(len_and_id(&File::open(&a).expect("again")).expect("id"), (10, id), "the same file, the same id");
        assert_ne!(len_and_id(&File::open(&b).expect("open b")).expect("id"), (1, id));
        let mut got = [0u8; 4];
        read_exact_at(&fa, &mut got, 3).expect("read");
        assert_eq!(&got, b"3456");
        read_exact_at(&fa, &mut got, 0).expect("read");
        assert_eq!(&got, b"0123");
        assert_eq!(read_exact_at(&fa, &mut got, 8).unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
        drop(fa);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[cfg(windows)]
    #[test]
    fn sqlite_is_given_verbatim_names() {
        let v = |p: &str| sqlite_path(Path::new(p)).expect("path").to_str().expect("utf-8").to_string();
        assert_eq!(v(r"C:\data\dredgr.db"), r"\\?\C:\data\dredgr.db");
        assert_eq!(v("C:/data/x/../dredgr.db"), r"\\?\C:\data\dredgr.db");
        assert_eq!(v(r"\\server\share\dredgr\dredgr.db"), r"\\?\UNC\server\share\dredgr\dredgr.db");
        assert_eq!(v(r"\\?\C:\data\dredgr.db"), r"\\?\C:\data\dredgr.db");
        let relative = v("dredgr.db");
        assert!(
            relative.starts_with(r"\\?\") && relative.ends_with(r"\dredgr.db") && relative.len() > 15,
            "{relative}"
        );
    }
}
