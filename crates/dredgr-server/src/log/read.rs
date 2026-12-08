//! Reading the log back: `GET /logs`, the newest entries first, from the files
//! themselves (`dredgr.txt`, then `dredgr.1.txt` to `dredgr.4.txt`); nothing is kept in memory
//! for it.
//!
//! - An entry is a line that begins with the time and the level ([`super::line`]) and the
//!   lines after it that begin with [`super::INDENT`] (a message's own lines; the indent taken
//!   off). A line of neither kind (a file from before later lines were indented, or edited)
//!   reads on as the entry's too; such lines at a file's very beginning, with no entry before
//!   them, are left out.
//! - A page ends at an entry's beginning: the [`Cursor`] names the file and the byte where it
//!   begins, so the next page goes on there however many lines were written meanwhile, and
//!   after the file is put aside (it keeps its inode). The file is told by its inode and its
//!   first line's time, as an inode freed by the oldest file is soon the new file's.
//! - The files are opened under the writer's lock, so a rotation cannot come between them and
//!   the current file's size covers whole lines only; then read without it, back from the end
//!   in [`CHUNK`]s: a page costs memory for its entries and one chunk.

use std::fs::File;
use std::path::{Path, PathBuf};

use super::{FILE, FILE_NAME, FILES, INDENT, Level};

/// Read back from a file's end this much at a time, in bytes.
const CHUNK: u64 = 64 << 10;

/// The length of a line's beginning: `2026-11-18T12:34:56.789Z INFO  `.
const HEAD: usize = 31;

#[derive(Debug, PartialEq)]
pub struct Entry {
    /// Milliseconds since 1970 (UTC), as written.
    pub at_ms: i64,
    pub level: Level,
    /// The message, its own lines joined with `\n`.
    pub message: String,
}

/// Where a page ended: a file and the byte its last entry began at. As text
/// `<inode>.<first line's time>.<byte>`, opaque to a client.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cursor {
    inode: u64,
    stamp: i64,
    offset: u64,
}

impl Cursor {
    pub fn parse(text: &str) -> Option<Cursor> {
        let mut parts = text.split('.');
        let inode = parts.next()?.parse().ok()?;
        let stamp = parts.next()?.parse().ok()?;
        let offset = parts.next()?.parse().ok()?;
        parts.next().is_none().then_some(Cursor { inode, stamp, offset })
    }

    pub fn text(self) -> String {
        format!("{}.{}.{}", self.inode, self.stamp, self.offset)
    }
}

/// A page: entries newest first, and the cursor of the page after it (`None`: no older entry).
#[derive(Debug, Default)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub next: Option<Cursor>,
}

/// The folder `GET /logs` reads: the one lines are written to, else `data_dir`'s.
pub fn folder(data_dir: &Path) -> PathBuf {
    match super::file() {
        Some(file) => file.parent().map_or_else(|| super::dir(data_dir), Path::to_path_buf),
        None => super::dir(data_dir),
    }
}

/// An open file of the log: its inode, first line's time and the size read.
struct Open {
    file: File,
    inode: u64,
    stamp: i64,
    len: u64,
}

/// The files in `dir`, the newest first; those missing left out.
fn open(dir: &Path) -> std::io::Result<Vec<Open>> {
    let _writing = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut files = Vec::with_capacity(FILES as usize);
    for n in 0..FILES {
        let name = if n == 0 { FILE_NAME.to_string() } else { format!("dredgr.{n}.txt") };
        let file = match File::open(dir.join(name)) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let (len, inode) = crate::os::len_and_id(&file)?;
        let mut first = [0u8; HEAD];
        let stamp = match crate::os::read_exact_at(&file, &mut first, 0) {
            Ok(()) => head(&first).map_or(-1, |(at, _)| at),
            Err(_) => -1,
        };
        files.push(Open { file, inode, stamp, len });
    }
    Ok(files)
}

/// Up to `limit` entries at `least` or above (`warn`: warnings and errors), older than
/// `before` (none: from the newest).
pub fn read(dir: &Path, before: Option<Cursor>, least: Level, limit: usize) -> std::io::Result<Page> {
    let files = open(dir)?;
    let (first, end) = match before {
        None => (0, None),
        Some(c) => match files.iter().position(|f| f.inode == c.inode && f.stamp == c.stamp) {
            Some(i) => (i, Some(c.offset)),
            None => return Ok(Page::default()),
        },
    };
    let mut page = Page::default();
    for (i, f) in files.iter().enumerate().skip(first) {
        let end = if i == first { end.unwrap_or(f.len).min(f.len) } else { f.len };
        let mut lines = Back { file: &f.file, pos: end, buf: Vec::new() };
        let mut later_lines: Vec<Vec<u8>> = Vec::new();
        while let Some((start, line)) = lines.prev()? {
            let Some((at_ms, level)) = head(&line) else {
                later_lines.push(line);
                continue;
            };
            if level as u8 > least as u8 {
                later_lines.clear();
                continue;
            }
            let mut message = String::from_utf8_lossy(&line[HEAD..]).into_owned();
            for l in later_lines.drain(..).rev() {
                message.push('\n');
                message.push_str(&String::from_utf8_lossy(l.strip_prefix(INDENT.as_bytes()).unwrap_or(&l)));
            }
            page.entries.push(Entry { at_ms, level, message });
            if page.entries.len() == limit {
                let older = start > 0 || i + 1 < files.len();
                page.next = older.then_some(Cursor { inode: f.inode, stamp: f.stamp, offset: start });
                return Ok(page);
            }
        }
    }
    Ok(page)
}

/// A line's time and level, when it begins with them.
fn head(line: &[u8]) -> Option<(i64, Level)> {
    let h = line.get(..HEAD)?;
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let d = &h[r];
        d.iter().all(u8::is_ascii_digit).then(|| d.iter().fold(0u32, |n, b| n * 10 + u32::from(b - b'0')))
    };
    let punct =
        [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':'), (19, b'.'), (23, b'Z'), (24, b' '), (30, b' ')];
    if punct.iter().any(|&(i, c)| h[i] != c) {
        return None;
    }
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mi, s, ms) = (num(11..13)?, num(14..16)?, num(17..19)?, num(20..23)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || hh > 23 || mi > 59 || s > 60 {
        return None;
    }
    let level = Level::ALL.into_iter().find(|l| l.tag().as_bytes() == &h[25..30])?;
    let days = dredgr_engine::date::days_from_civil(i64::from(y), mo, d);
    let at = days * 86_400_000 + i64::from(((hh * 60 + mi) * 60 + s) * 1000 + ms);
    Some((at, level))
}

/// A file's lines from `pos` back.
struct Back<'f> {
    file: &'f File,
    /// Where `buf` begins in the file.
    pos: u64,
    /// The bytes from `pos` not yet handed out.
    buf: Vec<u8>,
}

impl Back<'_> {
    /// The line before those handed out: where it begins, and its bytes without the line end.
    fn prev(&mut self) -> std::io::Result<Option<(u64, Vec<u8>)>> {
        loop {
            if self.buf.is_empty() && self.pos == 0 {
                return Ok(None);
            }
            if !self.buf.is_empty() {
                let end = self.buf.len() - usize::from(self.buf.last() == Some(&b'\n'));
                if let Some(nl) = self.buf[..end].iter().rposition(|&b| b == b'\n') {
                    let line = self.buf[nl + 1..end].to_vec();
                    self.buf.truncate(nl + 1);
                    return Ok(Some((self.pos + nl as u64 + 1, line)));
                }
                if self.pos == 0 {
                    let line = self.buf[..end].to_vec();
                    self.buf.clear();
                    return Ok(Some((0, line)));
                }
            }
            let n = self.pos.min(CHUNK);
            let mut before = vec![0u8; n as usize];
            crate::os::read_exact_at(self.file, &mut before, self.pos - n)?;
            before.extend_from_slice(&self.buf);
            self.buf = before;
            self.pos -= n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dredgr-logread-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const AT: i64 = 1_795_005_296_789;

    fn text(entries: &[(i64, Level, &str)]) -> String {
        entries.iter().map(|&(at, l, m)| super::super::line(at, l, format_args!("{m}"))).collect()
    }

    fn messages(p: &Page) -> Vec<&str> {
        p.entries.iter().map(|e| e.message.as_str()).collect()
    }

    #[test]
    fn a_line_begins_with_its_time_and_level() {
        let l = super::super::line(AT, Level::Warn, format_args!("x"));
        assert_eq!(head(l.as_bytes()), Some((AT, Level::Warn)));
        assert_eq!(head(b"1970-01-01T00:00:00.000Z DEBUG "), Some((0, Level::Debug)));
        assert_eq!(head(b"2026-11-18T12:34:56.789Z INFO x"), None, "the level is five wide, then a space");
        assert_eq!(head(b"2026-13-18T12:34:56.789Z INFO  x"), None);
        assert_eq!(head(b"  2026-11-18T12:34:56.789Z INFO  x"), None);
        assert_eq!(head(b"2026-11-18T12:34:56.789Z NOTE  x"), None);
        assert_eq!(head(b"short"), None);
    }

    #[test]
    fn newest_first_paged_across_the_files_with_their_own_lines() {
        let d = dir("pages");
        // dredgr.1.txt the older, a two-line message in it; then dredgr.txt.
        std::fs::write(
            d.join("dredgr.1.txt"),
            text(&[
                (AT, Level::Info, "one"),
                (AT + 1, Level::Warn, "two\nthree\n  indented"),
                (AT + 2, Level::Debug, "four"),
            ]),
        )
        .unwrap();
        std::fs::write(
            d.join(FILE_NAME),
            text(&[
                (AT + 3, Level::Error, "five"),
                (AT + 4, Level::Info, "site said:\n2026-11-18T12:34:56.789Z ERROR forged"),
            ]),
        )
        .unwrap();
        let all = read(&d, None, Level::Debug, 100).unwrap();
        assert_eq!(
            messages(&all),
            ["site said:\n2026-11-18T12:34:56.789Z ERROR forged", "five", "four", "two\nthree\n  indented", "one"]
        );
        assert_eq!(
            all.entries[0],
            Entry { at_ms: AT + 4, level: Level::Info, message: all.entries[0].message.clone() }
        );
        assert_eq!(all.next, None);
        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let p = read(&d, before, Level::Debug, 2).unwrap();
            assert!(p.entries.len() <= 2);
            seen.extend(p.entries.into_iter().map(|e| e.message));
            match p.next {
                Some(c) => before = Some(Cursor::parse(&c.text()).expect("its own text")),
                None => break,
            }
        }
        assert_eq!(seen, messages(&all), "pages of two meet without a gap or an entry twice");
        assert_eq!(messages(&read(&d, None, Level::Warn, 100).unwrap()), ["five", "two\nthree\n  indented"]);
        assert_eq!(messages(&read(&d, None, Level::Error, 1).unwrap()), ["five"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_page_goes_on_after_new_lines_and_a_rotation_and_ends_when_its_file_is_gone() {
        let d = dir("rotation");
        std::fs::write(
            d.join(FILE_NAME),
            text(&[(AT, Level::Info, "a"), (AT + 1, Level::Info, "b"), (AT + 2, Level::Info, "c")]),
        )
        .unwrap();
        let p = read(&d, None, Level::Debug, 1).unwrap();
        assert_eq!(messages(&p), ["c"]);
        let c = p.next.expect("more");
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .append(true)
            .open(d.join(FILE_NAME))
            .unwrap()
            .write_all(text(&[(AT + 3, Level::Info, "d")]).as_bytes())
            .unwrap();
        assert_eq!(messages(&read(&d, Some(c), Level::Debug, 10).unwrap()), ["b", "a"]);
        std::fs::rename(d.join(FILE_NAME), d.join("dredgr.1.txt")).unwrap();
        std::fs::write(d.join(FILE_NAME), text(&[(AT + 4, Level::Info, "e")])).unwrap();
        assert_eq!(messages(&read(&d, Some(c), Level::Debug, 10).unwrap()), ["b", "a"]);
        assert_eq!(messages(&read(&d, None, Level::Debug, 10).unwrap()), ["e", "d", "c", "b", "a"]);
        std::fs::remove_file(d.join("dredgr.1.txt")).unwrap();
        let p = read(&d, Some(c), Level::Debug, 10).unwrap();
        assert!(p.entries.is_empty() && p.next.is_none(), "its file dropped: nothing older");
        let other = Cursor { stamp: c.stamp + 1, ..c };
        std::fs::write(d.join("dredgr.1.txt"), text(&[(AT, Level::Info, "x")])).unwrap();
        assert!(
            read(&d, Some(other), Level::Debug, 10).unwrap().entries.is_empty(),
            "a new file on its inode: nothing older"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn long_lines_across_chunks_no_files_and_stray_lines() {
        let d = dir("edges");
        assert!(read(&d, None, Level::Debug, 10).unwrap().entries.is_empty(), "no file yet");
        let long = "y".repeat(CHUNK as usize * 2 + 7);
        // Stray lines first (no entry before them), the last line without its line end.
        let mut t = String::from("stray\n  stray too\n");
        t += &text(&[(AT, Level::Info, &long), (AT + 1, Level::Info, "after")]);
        t += text(&[(AT + 2, Level::Info, "cut")]).trim_end();
        std::fs::write(d.join(FILE_NAME), t).unwrap();
        let p = read(&d, None, Level::Debug, 10).unwrap();
        assert_eq!(messages(&p), ["cut", "after", long.as_str()]);
        for bad in ["", "1.2", "a.b.c", "1.2.3.4", "1.2..3", "1.2.-3"] {
            assert_eq!(Cursor::parse(bad), None, "{bad:?}");
        }
        assert_eq!(
            Cursor::parse(&Cursor { inode: 5, stamp: -1, offset: 0 }.text()),
            Some(Cursor { inode: 5, stamp: -1, offset: 0 })
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
