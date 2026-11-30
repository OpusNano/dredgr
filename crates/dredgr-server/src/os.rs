//! The few file calls whose Unix and Windows forms differ (V13-b1, D-442): a file's size and
//! identity, and a read at an offset. Elsewhere a Unix-only call has its Windows side next to it.

use std::fs::File;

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
}
