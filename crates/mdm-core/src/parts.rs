//! Which parts of a file have arrived. Read from the notes that aria2 keeps next
//! to an unfinished file, so it works the same for the aria2 engine and for
//! videos that yt-dlp hands to aria2.
//!
//! Format: <https://aria2.github.io/manual/en/html/technical-notes.html>

use std::path::Path;

use serde::{Deserialize, Serialize};

/// aria2 loads in blocks of this size.
const BLOCK: u64 = 16 * 1024;
/// How finely the whole file is described.
const STRIPES: usize = 240;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Parts {
    /// Name of the file; a video comes as two.
    pub file: String,
    pub total: u64,
    /// The file from its start to its end in equal stripes, 0..=100 % each.
    pub stripes: Vec<u8>,
    /// The pieces that are being loaded, one for each connection.
    pub active: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// Where it begins in the file.
    pub start: u64,
    pub length: u64,
    pub loaded: u64,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn number(&mut self, n: usize) -> Option<u64> {
        Some(self.take(n)?.iter().fold(0, |v, b| v << 8 | u64::from(*b)))
    }
}

/// `None` for anything that is not such a file, or only half of one.
pub fn parse(file: &str, data: &[u8]) -> Option<Parts> {
    let mut r = Reader(data);
    if r.number(2)? != 1 {
        return None;
    }
    r.take(4)?;
    let hash = r.number(4)? as usize;
    r.take(hash)?;
    let piece = r.number(4)?;
    let total = r.number(8)?;
    r.take(8)?;
    let bits = r.number(4)? as usize;
    let have = r.take(bits)?;
    if piece == 0 || total == 0 || total.div_ceil(piece).div_ceil(8) != bits as u64 {
        return None;
    }
    let length_of = |i: u64| piece.min(total - i * piece);

    let mut active = Vec::new();
    for _ in 0..r.number(4)? {
        let index = r.number(4)?;
        r.take(4)?;
        let n = r.number(4)? as usize;
        let blocks: u64 = r.take(n)?.iter().map(|b| u64::from(b.count_ones())).sum();
        if index * piece < total {
            let length = length_of(index);
            active.push(Part { start: index * piece, length, loaded: (blocks * BLOCK).min(length) });
        }
    }
    active.sort_by_key(|p| p.start);

    // How many bytes of each stripe are there.
    let mut loaded = vec![0u64; STRIPES];
    let mut add = |start: u64, end: u64| {
        let mut at = start;
        while at < end {
            let i = (u128::from(at) * STRIPES as u128 / u128::from(total)) as usize;
            let next = ((i as u128 + 1) * u128::from(total)).div_ceil(STRIPES as u128) as u64;
            let to = next.min(end).max(at + 1);
            loaded[i.min(STRIPES - 1)] += to - at;
            at = to;
        }
    };
    for i in 0..total.div_ceil(piece) {
        if have[(i / 8) as usize] & (0x80 >> (i % 8)) != 0 {
            add(i * piece, i * piece + length_of(i));
        }
    }
    for p in &active {
        add(p.start, p.start + p.loaded);
    }
    let width = total as f64 / STRIPES as f64;
    let stripes = loaded.iter().map(|n| (*n as f64 / width * 100.0).round().min(100.0) as u8).collect();
    Some(Parts { file: file.to_string(), total, stripes, active })
}

/// The unfinished file in `dir` that was written to last. With `name`, only that one.
pub fn read(dir: &Path, name: Option<&str>) -> Option<Parts> {
    let notes = std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| {
        let file = e.file_name().to_string_lossy().strip_suffix(".aria2")?.to_string();
        if name.is_some_and(|n| n != file) {
            return None;
        }
        Some((e.metadata().ok()?.modified().ok()?, file, e.path()))
    });
    let (_, file, path) = notes.max_by_key(|(time, ..)| *time)?;
    parse(&file, &std::fs::read(path).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(piece: u32, total: u64, have: &[u8], active: &[(u32, &[u8])]) -> Vec<u8> {
        let mut v = vec![0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        v.extend(piece.to_be_bytes());
        v.extend(total.to_be_bytes());
        v.extend(0u64.to_be_bytes());
        v.extend((have.len() as u32).to_be_bytes());
        v.extend(have);
        v.extend((active.len() as u32).to_be_bytes());
        for (index, blocks) in active {
            v.extend(index.to_be_bytes());
            v.extend(piece.to_be_bytes());
            v.extend((blocks.len() as u32).to_be_bytes());
            v.extend(*blocks);
        }
        v
    }

    #[test]
    fn the_notes_of_aria2_are_understood() {
        const MB: u32 = 1024 * 1024;
        // 9.5 pieces: the first two are there, a quarter of the fifth, half of the last.
        let total = 9 * u64::from(MB) + u64::from(MB) / 2;
        let data = note(MB, total, &[0b1100_0000, 0], &[(9, &[0xff, 0xff]), (4, &[0xff, 0xff, 0, 0, 0, 0, 0, 0])]);
        let p = parse("a.zip", &data).unwrap();
        assert_eq!(p.stripes.len(), STRIPES);
        assert_eq!((p.stripes[0], p.stripes[49], p.stripes[60], p.stripes[102]), (100, 100, 0, 100));
        assert_eq!(p.active[0], Part { start: 4 * u64::from(MB), length: MB.into(), loaded: 256 * 1024 });
        // The last piece is shorter than the others.
        assert_eq!(p.active[1], Part { start: 9 * u64::from(MB), length: 512 * 1024, loaded: 256 * 1024 });
        let sum: f64 = p.stripes.iter().map(|s| f64::from(*s) / 100.0).sum::<f64>() / STRIPES as f64;
        assert!((sum - 2.5 / 9.5).abs() < 0.01, "{sum}");
    }

    #[test]
    fn damaged_notes_are_no_notes() {
        let good = note(1024, 4096, &[0b1111_0000], &[]);
        assert!(parse("a", &good).is_some());
        for n in 0..good.len() {
            assert_eq!(parse("a", &good[..n]), None, "{n}");
        }
        assert_eq!(parse("a", &note(0, 4096, &[0], &[])), None);
        assert_eq!(parse("a", &note(1024, 1 << 40, &[0], &[])), None);
        assert_eq!(parse("a", &note(1024, 100, &[0], &[(u32::MAX, &[0xff])])).unwrap().active, []);
    }

    #[test]
    fn the_newest_of_two_files() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path(), None), None);
        std::fs::write(dir.path().join("old.mp4.aria2"), note(1024, 2048, &[0], &[])).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(dir.path().join("new.m4a.aria2"), note(1024, 2048, &[0], &[])).unwrap();
        assert_eq!(read(dir.path(), None).unwrap().file, "new.m4a");
        assert_eq!(read(dir.path(), Some("old.mp4")).unwrap().file, "old.mp4");
    }
}
