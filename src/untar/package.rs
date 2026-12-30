//! An add-on package, read as it comes from the card: one gzip member with a plain ustar in it, nothing before, between or
//! behind. No folders, links or long names, and every header byte but the time has the one value our release script gives it.
//! So there is nothing two tars could read differently, and a file's name and size are known before a byte of it comes out.

use miniz_oxide::inflate::stream::{inflate, InflateState};
use miniz_oxide::{DataFormat, MZFlush, MZStatus};
use std::io::{self, Read};

#[derive(Debug)]
pub enum Bad {
    /// Not in that form, cut short, or larger than was agreed on.
    Package,
    Io(io::Error),
}

impl From<io::Error> for Bad {
    fn from(e: io::Error) -> Bad {
        Bad::Io(e)
    }
}

/// The most a package of `files` files with `payload` bytes in all can have unpacked: a header and less than a block of zeros
/// for each, two blocks at the end, and zeros up to a whole record.
pub const fn limit(payload: u64, files: u64) -> u64 {
    payload + files * 1024 + 1024 + RECORD
}

const GZIP_HEAD: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
/// A tar is filled up with zeros to a multiple of this.
const RECORD: u64 = 10 << 10;

pub struct Package<R: Read> {
    from: R,
    state: Box<InflateState>,
    input: Vec<u8>,
    /// What of `input` is still to be read.
    at: usize,
    end: usize,
    out: Vec<u8>,
    out_at: usize,
    out_end: usize,
    sum: crc32fast::Hasher,
    /// Bytes unpacked, and bytes of it given out.
    unpacked: u64,
    given: u64,
    limit: u64,
    stream_ended: bool,
    /// What is still to come of the current file, and the zeros after it.
    left: u64,
    padding: u64,
}

impl<R: Read> Package<R> {
    pub fn open(mut from: R, limit: u64) -> Result<Package<R>, Bad> {
        let mut head = [0; GZIP_HEAD.len()];
        from.read_exact(&mut head).map_err(cut_short)?;
        if head != GZIP_HEAD {
            return Err(Bad::Package);
        }
        Ok(Package {
            from,
            state: InflateState::new_boxed(DataFormat::Raw),
            input: vec![0; 64 << 10],
            at: 0,
            end: 0,
            out: vec![0; 64 << 10],
            out_at: 0,
            out_end: 0,
            sum: crc32fast::Hasher::new(),
            unpacked: 0,
            given: 0,
            limit,
            stream_ended: false,
            left: 0,
            padding: 0,
        })
    }

    /// The next file's name and size, or None at the end, after which there was nothing more. What is left of the file before
    /// is read over.
    pub fn next(&mut self) -> Result<Option<(String, u64)>, Bad> {
        let mut rest = [0; 4096];
        while self.read(&mut rest)? > 0 {}
        self.zeros(self.padding)?;
        self.padding = 0;
        let mut head = [0; 512];
        self.fill(&mut head)?;
        if head == [0; 512] {
            self.zeros(512)?;
            self.zeros(self.given.next_multiple_of(RECORD) - self.given)?;
            self.nothing_more()?;
            return Ok(None);
        }
        let (name, size) = read_head(&head).ok_or(Bad::Package)?;
        self.left = size;
        self.padding = size.next_multiple_of(512) - size;
        Ok(Some((name, size)))
    }

    /// Bytes of the current file; 0 at its end.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, Bad> {
        let most = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        if most == 0 {
            return Ok(0);
        }
        let n = self.some(&mut buf[..most])?;
        if n == 0 {
            return Err(Bad::Package);
        }
        self.left -= n as u64;
        Ok(n)
    }

    fn fill(&mut self, buf: &mut [u8]) -> Result<(), Bad> {
        let mut got = 0;
        while got < buf.len() {
            match self.some(&mut buf[got..])? {
                0 => return Err(Bad::Package),
                n => got += n,
            }
        }
        Ok(())
    }

    fn zeros(&mut self, count: u64) -> Result<(), Bad> {
        let mut buf = [0; 512];
        let mut left = count;
        while left > 0 {
            let n = left.min(512) as usize;
            self.fill(&mut buf[..n])?;
            if buf[..n].iter().any(|&b| b != 0) {
                return Err(Bad::Package);
            }
            left -= n as u64;
        }
        Ok(())
    }

    /// Unpacked bytes, 0 at the end of the gzip member.
    fn some(&mut self, buf: &mut [u8]) -> Result<usize, Bad> {
        while self.out_at == self.out_end {
            if self.stream_ended {
                return Ok(0);
            }
            if self.at == self.end {
                (self.at, self.end) = (0, read_some(&mut self.from, &mut self.input)?);
            }
            let step = inflate(&mut self.state, &self.input[self.at..self.end], &mut self.out, MZFlush::None);
            self.at += step.bytes_consumed;
            (self.out_at, self.out_end) = (0, step.bytes_written);
            self.sum.update(&self.out[..step.bytes_written]);
            self.unpacked += step.bytes_written as u64;
            if self.unpacked > self.limit {
                return Err(Bad::Package);
            }
            match step.status {
                Ok(MZStatus::StreamEnd) => self.stream_ended = true,
                Ok(_) if step.bytes_consumed > 0 || step.bytes_written > 0 => {}
                _ => return Err(Bad::Package),
            }
        }
        let n = buf.len().min(self.out_end - self.out_at);
        buf[..n].copy_from_slice(&self.out[self.out_at..self.out_at + n]);
        self.out_at += n;
        self.given += n as u64;
        Ok(n)
    }

    /// The gzip member ends here, with the right sum and length, and the file right after it.
    fn nothing_more(&mut self) -> Result<(), Bad> {
        if self.some(&mut [0])? != 0 {
            return Err(Bad::Package);
        }
        let mut tail = self.input[self.at..self.end].to_vec();
        // One byte more than belongs there, to see that it isn't.
        (&mut self.from).take(9).read_to_end(&mut tail)?;
        let sum = self.sum.clone().finalize().to_le_bytes();
        let length = (self.unpacked as u32).to_le_bytes();
        if tail == [sum, length].concat() { Ok(()) } else { Err(Bad::Package) }
    }
}

fn cut_short(e: io::Error) -> Bad {
    if e.kind() == io::ErrorKind::UnexpectedEof { Bad::Package } else { Bad::Io(e) }
}

fn read_some(from: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match from.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

/// Name and size out of a header, if it is exactly the one a plain file of that name, size and time gets.
fn read_head(head: &[u8; 512]) -> Option<(String, u64)> {
    let digits = |field: &[u8]| field.len() == 12 && field[11] == 0 && field[..11].iter().all(|b| (b'0'..=b'7').contains(b));
    if !digits(&head[124..136]) || !digits(&head[136..148]) {
        return None;
    }
    let len = head[..100].iter().position(|&b| b == 0).unwrap_or(100);
    let name = std::str::from_utf8(&head[..len]).ok()?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b)) {
        return None;
    }
    let mut only = [0; 512];
    only[..len].copy_from_slice(name.as_bytes());
    only[100..124].copy_from_slice(b"0000644\x000000000\x000000000\0");
    only[124..148].copy_from_slice(&head[124..148]);
    only[148..156].fill(b' ');
    only[156] = b'0';
    only[257..265].copy_from_slice(b"ustar\x0000");
    only[329..345].copy_from_slice(b"0000000\x000000000\0");
    let sum: u32 = only.iter().map(|&b| u32::from(b)).sum();
    only[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let size = u64::from_str_radix(std::str::from_utf8(&head[124..135]).ok()?, 8).ok()?;
    (only == *head).then(|| (name.to_string(), size))
}

/// Packages for the tests, in the form above.
#[cfg(test)]
pub(crate) mod testkit {
    pub fn header(name: &str, size: usize) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..124].copy_from_slice(b"0000644\x000000000\x000000000\0");
        h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[156] = b'0';
        h[257..265].copy_from_slice(b"ustar\x0000");
        h[329..345].copy_from_slice(b"0000000\x000000000\0");
        seal(&mut h);
        h
    }

    pub fn seal(h: &mut [u8]) {
        h[148..156].fill(b' ');
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    }

    pub fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, bytes) in files {
            out.extend(header(name, bytes.len()));
            out.extend_from_slice(bytes);
            out.resize(out.len().next_multiple_of(512), 0);
        }
        out.resize((out.len() + 1024).next_multiple_of(10 << 10), 0);
        out
    }

    pub fn gz(tar: &[u8]) -> Vec<u8> {
        let mut out = super::GZIP_HEAD.to_vec();
        out.extend(miniz_oxide::deflate::compress_to_vec(tar, 6));
        out.extend(crc32fast::hash(tar).to_le_bytes());
        out.extend((tar.len() as u32).to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::{gz, header, seal, tar};
    use super::*;

    type Files = Vec<(String, Vec<u8>)>;

    fn unpack(package: &[u8], limit: u64) -> Result<Files, Bad> {
        let mut package = Package::open(package, limit)?;
        let mut out = Vec::new();
        while let Some((name, size)) = package.next()? {
            let mut bytes = Vec::new();
            let mut buf = [0; 1000];
            loop {
                match package.read(&mut buf)? {
                    0 => break,
                    n => bytes.extend_from_slice(&buf[..n]),
                }
            }
            assert_eq!(bytes.len() as u64, size);
            out.push((name, bytes));
        }
        Ok(out)
    }

    fn refused(package: &[u8]) -> bool {
        matches!(unpack(package, 1 << 20), Err(Bad::Package))
    }

    fn noise(len: usize) -> Vec<u8> {
        let mut x = 1u32;
        (0..len).map(|_| { x = x.wrapping_mul(1664525).wrapping_add(1013904223); (x >> 24) as u8 }).collect()
    }

    #[test]
    fn the_files_come_out_as_they_went_in() {
        let big = noise(200_000);
        let files: [(&str, &[u8]); 4] = [("manifest.json", b"{}"), ("LICENCES/a.txt", &[7; 512]), ("empty", b""), ("engine.so", &big)];
        let tar = tar(&files);
        let limit = limit(files.iter().map(|f| f.1.len() as u64).sum(), 4);
        assert!(tar.len() as u64 <= limit);
        let out = unpack(&gz(&tar), limit).unwrap();
        assert_eq!(out, files.map(|(name, bytes)| (name.to_string(), bytes.to_vec())));
        // A caller that doesn't read a file still gets to the next one.
        let gz = gz(&tar);
        let mut package = Package::open(&gz[..], limit).unwrap();
        let mut names = Vec::new();
        while let Some((name, _)) = package.next().unwrap() {
            names.push(name);
        }
        assert_eq!(names, files.map(|f| f.0));
    }

    #[test]
    fn anything_but_a_plain_file_is_refused() {
        let good = tar(&[("a", b"aa")]);
        assert!(!refused(&gz(&good)));
        // Links, devices, folders, long names, another owner, an executable, and a name that leaves the folder or hides one.
        let mut heads: Vec<Vec<u8>> = b"123456LKSxg7\0".iter().map(|&kind| { let mut h = header("a", 2); h[156] = kind; h }).collect();
        for (at, byte) in [(103, b'7'), (107, b'1'), (110, b'1'), (157, b'x'), (265, b'r'), (345, b'd'), (500, b'x'), (1, 0xc3), (1, b' '), (0, 0)] {
            let mut h = header("a", 2);
            h[at] = byte;
            heads.push(h);
        }
        for mut head in heads {
            seal(&mut head);
            let changed = [head.clone(), good[512..].to_vec()].concat();
            assert!(refused(&gz(&changed)), "{:?}", String::from_utf8_lossy(&head));
        }
        let mut sum = good.clone();
        sum[150] ^= 1;
        assert!(refused(&gz(&sum)));
    }

    #[test]
    fn nothing_hides_behind_the_end() {
        let good = tar(&[("a", b"aa")]);
        let whole = gz(&good);
        for more in [&b"\0"[..], b"x", &whole] {
            assert!(refused(&[&whole[..], more].concat()), "behind the gzip member");
        }
        let mut hidden = good.clone();
        *hidden.last_mut().unwrap() = 1;
        assert!(refused(&gz(&hidden)), "in the filling");
        let mut hidden = good.clone();
        hidden[512 + 100] = 1;
        assert!(refused(&gz(&hidden)), "between two files");
        assert!(refused(&gz(&[&good[..], &[0; 512]].concat())), "one block too many");
        assert!(refused(&gz(&good[..good.len() - 512])), "one block too few");
        for cut in [5, 15, whole.len() - 9, whole.len() - 1] {
            assert!(refused(&whole[..cut]), "cut at {cut}");
        }
        for at in [whole.len() - 1, whole.len() - 8, 3, 9] {
            let mut bad = whole.clone();
            bad[at] ^= 1;
            assert!(refused(&bad), "byte {at}");
        }
    }

    #[test]
    fn a_package_that_unpacks_to_more_than_agreed_stops() {
        let files: [(&str, &[u8]); 1] = [("a", &[0; 900_000])];
        let package = gz(&tar(&files));
        assert!(package.len() < 5000);
        assert!(matches!(unpack(&package, 100_000), Err(Bad::Package)));
        assert!(unpack(&package, limit(900_000, 1)).is_ok());
    }

    /// An error of the card says nothing about the package.
    #[test]
    fn a_read_error_is_not_a_damaged_package() {
        struct Card<'a>(&'a [u8]);
        impl Read for Card<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.0.is_empty() { Err(io::Error::from_raw_os_error(libc::EIO)) } else { self.0.read(buf) }
            }
        }
        let whole = gz(&tar(&[("a", b"aa")]));
        let mut package = Package::open(Card(&whole[..20]), 1 << 20).unwrap();
        assert!(matches!(package.next(), Err(Bad::Io(_))));
    }
}
