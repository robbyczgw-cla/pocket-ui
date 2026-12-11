//! MD5 (RFC 1321), only to compare a save with the copy RomM keeps: RomM names every save by the MD5 of its bytes
//! (`content_hash`), so the same bytes on both sides are seen without a download. Not for anything secret.

const S: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4,
    11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

/// floor(abs(sin(i + 1)) * 2^32), as the RFC defines the table; made once.
fn table() -> &'static [u32; 64] {
    static T: std::sync::OnceLock<[u32; 64]> = std::sync::OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32))
}

/// An MD5 fed in pieces (a disc image is never all in memory).
pub struct Md5 {
    h: [u32; 4],
    buf: Vec<u8>,
    len: u64,
}

impl Default for Md5 {
    fn default() -> Self {
        Md5 { h: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476], buf: Vec::with_capacity(64), len: 0 }
    }
}

impl Md5 {
    fn block(&mut self, chunk: &[u8]) {
        let m: [u32; 16] = std::array::from_fn(|i| u32::from_le_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]));
        let t = table();
        let [mut a, mut b, mut c, mut d] = self.h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(t[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        self.h = [self.h[0].wrapping_add(a), self.h[1].wrapping_add(b), self.h[2].wrapping_add(c), self.h[3].wrapping_add(d)];
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if !self.buf.is_empty() {
            let take = (64 - self.buf.len()).min(data.len());
            self.buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.buf.len() == 64 {
                let b = std::mem::take(&mut self.buf);
                self.block(&b);
            }
        }
        let mut chunks = data.chunks_exact(64);
        for c in &mut chunks {
            self.block(c);
        }
        self.buf.extend_from_slice(chunks.remainder());
    }

    pub fn finish(mut self) -> [u8; 16] {
        let bits = self.len.wrapping_mul(8);
        let mut tail = std::mem::take(&mut self.buf);
        tail.push(0x80);
        while tail.len() % 64 != 56 {
            tail.push(0);
        }
        tail.extend_from_slice(&bits.to_le_bytes());
        for c in tail.chunks_exact(64) {
            self.block(c);
        }
        let mut out = [0u8; 16];
        for (i, w) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        out
    }

    /// The digest as RomM writes it: 32 small hex letters.
    pub fn finish_hex(self) -> String {
        self.finish().iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// The digest of `data`.
pub fn digest(data: &[u8]) -> [u8; 16] {
    let mut m = Md5::default();
    m.update(data);
    m.finish()
}

/// The MD5 of a file as RomM writes it, read in pieces of 1 MB.
pub fn file_hex(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut m = Md5::default();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        m.update(&buf[..n]);
    }
    Ok(m.finish_hex())
}

/// The digest as RomM writes it: 32 small hex letters.
pub fn hex(data: &[u8]) -> String {
    let mut m = Md5::default();
    m.update(data);
    m.finish_hex()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_rfc_test_suite() {
        for (input, want) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            ("abcdefghijklmnopqrstuvwxyz", "c3fcd3d76192e4007dfb496cca67e13b"),
            ("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789", "d174ab98d277d9f5a5611c2c9f419d9f"),
            ("12345678901234567890123456789012345678901234567890123456789012345678901234567890", "57edf4a22be3c955ac49da2e2107b67a"),
        ] {
            assert_eq!(super::hex(input.as_bytes()), want, "{input:?}");
        }
    }

    #[test]
    fn pieces_of_any_size_give_the_same_digest() {
        let data: Vec<u8> = (0..32768u32).map(|i| i as u8).collect();
        for step in [1usize, 3, 63, 64, 65, 1000, 32768] {
            let mut m = super::Md5::default();
            for c in data.chunks(step) {
                m.update(c);
            }
            assert_eq!(m.finish(), super::digest(&data), "pieces of {step}");
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("f"), &data).unwrap();
        assert_eq!(super::file_hex(&d.path().join("f")).unwrap(), "315a5931d0f93fd1f62a15d77cb234ef");
    }

    #[test]
    fn a_save_sized_input_crosses_many_blocks() {
        // 0..=255 repeated to 32 KiB, the size of a GBA save; the digest from a reference implementation (Python hashlib).
        let data: Vec<u8> = (0..32768u32).map(|i| i as u8).collect();
        assert_eq!(super::hex(&data), "315a5931d0f93fd1f62a15d77cb234ef");
    }
}
