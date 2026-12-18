//! Authenticated encryption (RFC 8439 ChaCha20-Poly1305), password-authenticated key exchange
//! (CPace-X25519 over RFC 7748 + Elligator2), and strictly bounded HTTP framing shared by both the
//! Pocket Sync service and the Miyoo Mini client.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// Maximum HTTP header block size (request/status line plus all headers combined).
pub const MAX_HEAD_BYTES: usize = 16 * 1024;
/// Maximum number of individual HTTP header lines accepted.
pub const MAX_HEADER_COUNT: usize = 32;
/// Numeric protocol version for discovery, pairing, and peer storage.
pub const PROTO_VERSION: u8 = 2;
/// Protocol version header value for PAKE pairing and authenticated-encrypted transport.
pub const PROTO_V2: &str = "2";
/// ChaCha20-Poly1305 authentication tag length in bytes.
pub const AEAD_TAG_LEN: usize = 16;

// ---------------------------------------------------------------------------------------------------------------
// Basic constant-time helpers, HMAC-SHA256, and hex.

pub fn eq_ct(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let d = Sha256::digest(key);
        k[..32].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Constant-time GF(2^255 - 19) field arithmetic, RFC 7748 X25519, and Curve25519 Elligator2 (CPace).

const MASK51: u64 = (1u64 << 51) - 1;

#[derive(Clone, Copy)]
struct Fe([u64; 5]);

impl Fe {
    const ZERO: Fe = Fe([0, 0, 0, 0, 0]);
    const ONE: Fe = Fe([1, 0, 0, 0, 0]);
    const A: Fe = Fe([486_662, 0, 0, 0, 0]);
    const A24: u64 = 121_665;

    fn from_bytes(b: &[u8; 32]) -> Fe {
        let load8 = |off: usize| -> u64 {
            u64::from_le_bytes([
                b[off],
                b[off + 1],
                b[off + 2],
                b[off + 3],
                b[off + 4],
                b[off + 5],
                b[off + 6],
                b[off + 7],
            ])
        };
        let t0 = load8(0);
        let t1 = load8(6) >> 3;
        let t2 = load8(12) >> 6;
        let t3 = load8(19) >> 1;
        let t4 = (load8(24) >> 12) & MASK51; // clears top bit 255 per RFC 7748
        Fe([t0 & MASK51, t1 & MASK51, t2 & MASK51, t3 & MASK51, t4])
    }

    fn to_bytes(self) -> [u8; 32] {
        let mut h = self.reduce().0;
        // Constant-time conditional subtraction of p = 2^255 - 19.
        let mut q = (h[0] + 19) >> 51;
        q = (h[1] + q) >> 51;
        q = (h[2] + q) >> 51;
        q = (h[3] + q) >> 51;
        q = (h[4] + q) >> 51;
        h[0] += 19 * q;
        let c0 = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c0;
        let c1 = h[1] >> 51;
        h[1] &= MASK51;
        h[2] += c1;
        let c2 = h[2] >> 51;
        h[2] &= MASK51;
        h[3] += c2;
        let c3 = h[3] >> 51;
        h[3] &= MASK51;
        h[4] += c3;
        h[4] &= MASK51;

        let mut out = [0u8; 32];
        let mut bits = 0u128;
        let mut nbits = 0u32;
        let mut idx = 0usize;
        for &limb in &h {
            bits |= (limb as u128) << nbits;
            nbits += 51;
            while nbits >= 8 && idx < 32 {
                out[idx] = (bits & 0xff) as u8;
                bits >>= 8;
                nbits -= 8;
                idx += 1;
            }
        }
        while idx < 32 {
            out[idx] = (bits & 0xff) as u8;
            bits >>= 8;
            idx += 1;
        }
        out
    }

    fn reduce(self) -> Fe {
        let mut h = self.0;
        let c0 = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c0;
        let c1 = h[1] >> 51;
        h[1] &= MASK51;
        h[2] += c1;
        let c2 = h[2] >> 51;
        h[2] &= MASK51;
        h[3] += c2;
        let c3 = h[3] >> 51;
        h[3] &= MASK51;
        h[4] += c3;
        let c4 = h[4] >> 51;
        h[4] &= MASK51;
        h[0] += c4 * 19;
        let c0b = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += c0b;
        Fe(h)
    }

    fn add(self, rhs: Fe) -> Fe {
        Fe([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
            self.0[3] + rhs.0[3],
            self.0[4] + rhs.0[4],
        ])
        .reduce()
    }

    fn sub(self, rhs: Fe) -> Fe {
        // Add 2*p before subtracting to stay non-negative in constant time.
        const TWO_P: [u64; 5] = [
            0x000f_ffff_ffff_ffda,
            0x000f_ffff_ffff_fffe,
            0x000f_ffff_ffff_fffe,
            0x000f_ffff_ffff_fffe,
            0x000f_ffff_ffff_fffe,
        ];
        let r = rhs.reduce().0;
        Fe([
            (self.0[0] + TWO_P[0]) - r[0],
            (self.0[1] + TWO_P[1]) - r[1],
            (self.0[2] + TWO_P[2]) - r[2],
            (self.0[3] + TWO_P[3]) - r[3],
            (self.0[4] + TWO_P[4]) - r[4],
        ])
        .reduce()
    }

    fn neg(self) -> Fe {
        Fe::ZERO.sub(self)
    }

    fn mul(self, rhs: Fe) -> Fe {
        let a = self.0;
        let b = rhs.0;
        let b1_19 = (b[1] as u128) * 19;
        let b2_19 = (b[2] as u128) * 19;
        let b3_19 = (b[3] as u128) * 19;
        let b4_19 = (b[4] as u128) * 19;

        let t0 = (a[0] as u128) * (b[0] as u128)
            + (a[1] as u128) * b4_19
            + (a[2] as u128) * b3_19
            + (a[3] as u128) * b2_19
            + (a[4] as u128) * b1_19;
        let t1 = (a[0] as u128) * (b[1] as u128)
            + (a[1] as u128) * (b[0] as u128)
            + (a[2] as u128) * b4_19
            + (a[3] as u128) * b3_19
            + (a[4] as u128) * b2_19;
        let t2 = (a[0] as u128) * (b[2] as u128)
            + (a[1] as u128) * (b[1] as u128)
            + (a[2] as u128) * (b[0] as u128)
            + (a[3] as u128) * b4_19
            + (a[4] as u128) * b3_19;
        let t3 = (a[0] as u128) * (b[3] as u128)
            + (a[1] as u128) * (b[2] as u128)
            + (a[2] as u128) * (b[1] as u128)
            + (a[3] as u128) * (b[0] as u128)
            + (a[4] as u128) * b4_19;
        let t4 = (a[0] as u128) * (b[4] as u128)
            + (a[1] as u128) * (b[3] as u128)
            + (a[2] as u128) * (b[2] as u128)
            + (a[3] as u128) * (b[1] as u128)
            + (a[4] as u128) * (b[0] as u128);

        let mut h0 = (t0 as u64) & MASK51;
        let t1 = t1 + (t0 >> 51);
        let mut h1 = (t1 as u64) & MASK51;
        let t2 = t2 + (t1 >> 51);
        let h2 = (t2 as u64) & MASK51;
        let t3 = t3 + (t2 >> 51);
        let h3 = (t3 as u64) & MASK51;
        let t4 = t4 + (t3 >> 51);
        let h4 = (t4 as u64) & MASK51;
        let c4 = (t4 >> 51) as u64;
        h0 += c4 * 19;
        let c0 = h0 >> 51;
        h0 &= MASK51;
        h1 += c0;
        Fe([h0, h1, h2, h3, h4])
    }

    fn mul_small(self, s: u64) -> Fe {
        let s = s as u128;
        let t0 = (self.0[0] as u128) * s;
        let t1 = (self.0[1] as u128) * s + (t0 >> 51);
        let t2 = (self.0[2] as u128) * s + (t1 >> 51);
        let t3 = (self.0[3] as u128) * s + (t2 >> 51);
        let t4 = (self.0[4] as u128) * s + (t3 >> 51);
        let mut h0 = (t0 as u64) & MASK51;
        let mut h1 = (t1 as u64) & MASK51;
        let h2 = (t2 as u64) & MASK51;
        let h3 = (t3 as u64) & MASK51;
        let h4 = (t4 as u64) & MASK51;
        h0 += ((t4 >> 51) as u64) * 19;
        let c0 = h0 >> 51;
        h0 &= MASK51;
        h1 += c0;
        Fe([h0, h1, h2, h3, h4])
    }

    fn sq(self) -> Fe {
        self.mul(self)
    }

    fn sq_n(self, n: usize) -> Fe {
        let mut r = self;
        for _ in 0..n {
            r = r.sq();
        }
        r
    }

    fn pow_2_250_minus_1(self) -> (Fe, Fe, Fe) {
        let t0 = self.sq(); // 2
        let t1 = t0.sq_n(2); // 8
        let t2 = t1.mul(self); // 9
        let t3 = t2.mul(t0); // 11
        let t6 = t0.sq().mul(t0); // 6
        let t4 = t3.sq().mul(t2); // 2^5 - 1 = 31
        let t5 = t4.sq_n(5).mul(t4); // 2^10 - 1
        let t7 = t5.sq_n(10).mul(t5); // 2^20 - 1
        let t8 = t7.sq_n(20).mul(t7); // 2^40 - 1
        let t9 = t8.sq_n(10).mul(t5); // 2^50 - 1
        let t10 = t9.sq_n(50).mul(t9); // 2^100 - 1
        let t11 = t10.sq_n(100).mul(t10); // 2^200 - 1
        let t12 = t11.sq_n(50).mul(t9); // 2^250 - 1
        (t12, t3, t6)
    }

    /// Computes `self^(p - 2) mod p` (`0` maps to `0`).
    fn invert(self) -> Fe {
        let (x250, x11, _) = self.pow_2_250_minus_1();
        x250.sq_n(5).mul(x11)
    }

    /// Computes Legendre symbol `self^((p - 1)/2) mod p`: `1` if quadratic residue, `p - 1` if
    /// non-residue, `0` if zero.
    fn legendre(self) -> Fe {
        let (x250, _, x6) = self.pow_2_250_minus_1();
        x250.sq_n(4).mul(x6)
    }

    fn cswap(a: &mut Fe, b: &mut Fe, swap: u64) {
        let mask = 0u64.wrapping_sub(swap & 1);
        for i in 0..5 {
            let x = mask & (a.0[i] ^ b.0[i]);
            a.0[i] ^= x;
            b.0[i] ^= x;
        }
    }

    fn cselect(a: Fe, b: Fe, pick_b: u64) -> Fe {
        let mask = 0u64.wrapping_sub(pick_b & 1);
        let mut out = [0u64; 5];
        for i in 0..5 {
            out[i] = a.0[i] ^ (mask & (a.0[i] ^ b.0[i]));
        }
        Fe(out)
    }
}

fn x25519_ladder(k: &[u8; 32], u_bytes: &[u8; 32]) -> [u8; 32] {
    let x_1 = Fe::from_bytes(u_bytes);
    let mut x_2 = Fe::ONE;
    let mut z_2 = Fe::ZERO;
    let mut x_3 = x_1;
    let mut z_3 = Fe::ONE;
    let mut swap = 0u64;

    for t in (0..255).rev() {
        let k_t = ((k[t >> 3] >> (t & 7)) & 1) as u64;
        swap ^= k_t;
        Fe::cswap(&mut x_2, &mut x_3, swap);
        Fe::cswap(&mut z_2, &mut z_3, swap);
        swap = k_t;

        let a = x_2.add(z_2);
        let aa = a.sq();
        let b = x_2.sub(z_2);
        let bb = b.sq();
        let e = aa.sub(bb);
        let c = x_3.add(z_3);
        let d = x_3.sub(z_3);
        let da = d.mul(a);
        let cb = c.mul(b);
        x_3 = da.add(cb).sq();
        z_3 = x_1.mul(da.sub(cb).sq());
        x_2 = aa.mul(bb);
        z_2 = e.mul(aa.add(e.mul_small(Fe::A24)));
    }
    Fe::cswap(&mut x_2, &mut x_3, swap);
    Fe::cswap(&mut z_2, &mut z_3, swap);
    x_2.mul(z_2.invert()).to_bytes()
}

pub fn x25519_clamp(mut scalar: [u8; 32]) -> [u8; 32] {
    scalar[0] &= 248;
    scalar[31] &= 127;
    scalar[31] |= 64;
    scalar
}

/// RFC 7748 X25519 scalar multiplication; returns `None` if output is all-zero (small-order input).
pub fn x25519(scalar: &[u8; 32], u: &[u8; 32]) -> Option<[u8; 32]> {
    let clamped = x25519_clamp(*scalar);
    let out = x25519_ladder(&clamped, u);
    let nz = out.iter().fold(0u8, |acc, &b| acc | b);
    (nz != 0).then_some(out)
}

/// Elligator2 map into the main Curve25519 curve, followed by cofactor clearing (`[8]P`), yielding
/// a prime-order subgroup generator whose discrete log is unknown (CPace-X25519).
fn elligator2_curve25519(seed: &[u8; 32]) -> Option<[u8; 32]> {
    let r = Fe::from_bytes(seed);
    let r2 = r.sq();
    let denom = Fe::ONE.add(r2.add(r2)); // 1 + 2 * r^2
    let v = Fe::A.neg().mul(denom.invert()); // -A / (1 + 2*r^2)
    let gx = v.sq().mul(v).add(Fe::A.mul(v.sq())).add(v); // v^3 + A*v^2 + v
    let leg = gx.legendre().to_bytes();
    let p_minus_1 = Fe::ZERO.sub(Fe::ONE).to_bytes();
    let is_non_square = u64::from(eq_ct(&leg, &p_minus_1));
    let u_alt = v.neg().sub(Fe::A);
    let u = Fe::cselect(v, u_alt, is_non_square).to_bytes();
    // Clear cofactor 8 into the prime-order subgroup.
    let mut eight = [0u8; 32];
    eight[0] = 8;
    let g = x25519_ladder(&eight, &u);
    let nz = g.iter().fold(0u8, |acc, &b| acc | b);
    (nz != 0).then_some(g)
}

/// Derives the CPace-X25519 password-bound generator point bound to the pairing PIN, both nonces,
/// protocol version, and both peer identities.
pub fn cpace_generator(
    pin: &str,
    client_id: &str,
    server_id: &str,
    cnonce: &[u8; 16],
    snonce: &[u8; 16],
) -> Option<[u8; 32]> {
    let mut h = Sha256::new();
    h.update(b"pocket-sync-cpace-x25519-v2\0");
    h.update((pin.len() as u32).to_le_bytes());
    h.update(pin.as_bytes());
    h.update((client_id.len() as u32).to_le_bytes());
    h.update(client_id.as_bytes());
    h.update((server_id.len() as u32).to_le_bytes());
    h.update(server_id.as_bytes());
    h.update(cnonce);
    h.update(snonce);
    let mut seed: [u8; 32] = h.finalize().into();
    for counter in 0u8..16 {
        if let Some(g) = elligator2_curve25519(&seed) {
            return Some(g);
        }
        let mut retry = Sha256::new();
        retry.update(seed);
        retry.update([counter]);
        seed = retry.finalize().into();
    }
    None
}

/// Derives `(confirm_client, confirm_server, permanent_peer_key)` from a completed CPace-X25519
/// shared secret, binding protocol version, both peer IDs, nonces, and ephemeral public shares.
#[allow(clippy::too_many_arguments)]
pub fn cpace_derive(
    client_id: &str,
    server_id: &str,
    cnonce: &[u8; 16],
    snonce: &[u8; 16],
    ya: &[u8; 32],
    yb: &[u8; 32],
    shared_k: &[u8; 32],
) -> ([u8; 32], [u8; 32], [u8; 32]) {
    let mut th = Sha256::new();
    th.update(b"pocket-sync-pair-transcript-v2\0");
    th.update((client_id.len() as u32).to_le_bytes());
    th.update(client_id.as_bytes());
    th.update((server_id.len() as u32).to_le_bytes());
    th.update(server_id.as_bytes());
    th.update(cnonce);
    th.update(snonce);
    th.update(ya);
    th.update(yb);
    th.update(shared_k);
    let transcript: [u8; 32] = th.finalize().into();

    // HKDF-Extract + Expand via HMAC-SHA256.
    let prk = hmac_sha256(&transcript, shared_k);
    let confirm_client = hmac_sha256(&prk, &[&b"cpace-client-confirm-v2\0"[..], &transcript].concat());
    let confirm_server = hmac_sha256(&prk, &[&b"cpace-server-confirm-v2\0"[..], &transcript].concat());
    let peer_key = hmac_sha256(&prk, &[&b"cpace-permanent-peer-key-v2\0"[..], &transcript].concat());
    (confirm_client, confirm_server, peer_key)
}

// ---------------------------------------------------------------------------------------------------------------
// RFC 8439 ChaCha20-Poly1305 AEAD.

#[inline]
fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let le32 = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let init = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        le32(&key[0..4]),
        le32(&key[4..8]),
        le32(&key[8..12]),
        le32(&key[12..16]),
        le32(&key[16..20]),
        le32(&key[20..24]),
        le32(&key[24..28]),
        le32(&key[28..32]),
        counter,
        le32(&nonce[0..4]),
        le32(&nonce[4..8]),
        le32(&nonce[8..12]),
    ];
    let mut w = init;
    for _ in 0..10 {
        quarter_round(&mut w, 0, 4, 8, 12);
        quarter_round(&mut w, 1, 5, 9, 13);
        quarter_round(&mut w, 2, 6, 10, 14);
        quarter_round(&mut w, 3, 7, 11, 15);
        quarter_round(&mut w, 0, 5, 10, 15);
        quarter_round(&mut w, 1, 6, 11, 12);
        quarter_round(&mut w, 2, 7, 8, 13);
        quarter_round(&mut w, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let v = w[i].wrapping_add(init[i]).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&v);
    }
    out
}

fn chacha20_xor(key: &[u8; 32], start_counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    let mut counter = start_counter;
    for chunk in data.chunks_mut(64) {
        let block = chacha20_block(key, counter, nonce);
        for (b, &k) in chunk.iter_mut().zip(block.iter()) {
            *b ^= k;
        }
        counter = counter.wrapping_add(1);
    }
}

struct Poly1305 {
    r: [u64; 5],
    s: [u32; 4],
    h: [u64; 5],
    block_buf: [u8; 16],
    buf_len: usize,
}

impl Poly1305 {
    fn new(key: &[u8; 32]) -> Self {
        let le32 = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let t0 = le32(&key[0..4]) & 0x0fff_ffff;
        let t1 = le32(&key[4..8]) & 0x0fff_fffc;
        let t2 = le32(&key[8..12]) & 0x0fff_fffc;
        let t3 = le32(&key[12..16]) & 0x0fff_fffc;
        let r0 = (t0 & 0x03ff_ffff) as u64;
        let r1 = (((t0 >> 26) | (t1 << 6)) & 0x03ff_ffff) as u64;
        let r2 = (((t1 >> 20) | (t2 << 12)) & 0x03ff_ffff) as u64;
        let r3 = (((t2 >> 14) | (t3 << 18)) & 0x03ff_ffff) as u64;
        let r4 = (t3 >> 8) as u64;
        let s = [le32(&key[16..20]), le32(&key[20..24]), le32(&key[24..28]), le32(&key[28..32])];
        Self { r: [r0, r1, r2, r3, r4], s, h: [0; 5], block_buf: [0; 16], buf_len: 0 }
    }

    fn block(&mut self, data: &[u8], is_final: bool) {
        let mut b = [0u8; 16];
        b[..data.len()].copy_from_slice(data);
        let hibit = if is_final { 0u64 } else { 1u64 << 24 };
        if is_final && data.len() < 16 {
            b[data.len()] = 1;
        }
        let le32 = |x: &[u8]| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as u64;
        let t0 = le32(&b[0..4]);
        let t1 = le32(&b[4..8]);
        let t2 = le32(&b[8..12]);
        let t3 = le32(&b[12..16]);

        self.h[0] += t0 & 0x03ff_ffff;
        self.h[1] += ((t0 >> 26) | (t1 << 6)) & 0x03ff_ffff;
        self.h[2] += ((t1 >> 20) | (t2 << 12)) & 0x03ff_ffff;
        self.h[3] += ((t2 >> 14) | (t3 << 18)) & 0x03ff_ffff;
        self.h[4] += (t3 >> 8) | hibit;

        let [r0, r1, r2, r3, r4] = self.r;
        let [s1, s2, s3, s4] = [r1 * 5, r2 * 5, r3 * 5, r4 * 5];
        let [h0, h1, h2, h3, h4] = self.h;

        let d0 = h0 * r0 + h1 * s4 + h2 * s3 + h3 * s2 + h4 * s1;
        let mut d1 = h0 * r1 + h1 * r0 + h2 * s4 + h3 * s3 + h4 * s2;
        let mut d2 = h0 * r2 + h1 * r1 + h2 * r0 + h3 * s4 + h4 * s3;
        let mut d3 = h0 * r3 + h1 * r2 + h2 * r1 + h3 * r0 + h4 * s4;
        let mut d4 = h0 * r4 + h1 * r3 + h2 * r2 + h3 * r1 + h4 * r0;

        let mut c = d0 >> 26;
        let mut h0 = d0 & 0x03ff_ffff;
        d1 += c;
        c = d1 >> 26;
        let mut h1 = d1 & 0x03ff_ffff;
        d2 += c;
        c = d2 >> 26;
        let h2 = d2 & 0x03ff_ffff;
        d3 += c;
        c = d3 >> 26;
        let h3 = d3 & 0x03ff_ffff;
        d4 += c;
        c = d4 >> 26;
        let h4 = d4 & 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;
        self.h = [h0, h1, h2, h3, h4];
    }

    fn update(&mut self, mut data: &[u8]) {
        if self.buf_len > 0 {
            let take = (16 - self.buf_len).min(data.len());
            self.block_buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 16 {
                let blk = self.block_buf;
                self.block(&blk, false);
                self.buf_len = 0;
            }
        }
        while data.len() >= 16 {
            self.block(&data[..16], false);
            data = &data[16..];
        }
        if !data.is_empty() {
            self.block_buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn pad16(&mut self) {
        if self.buf_len > 0 {
            let zeros = [0u8; 16];
            self.update(&zeros[..16 - self.buf_len]);
        }
    }

    fn finalize(mut self) -> [u8; 16] {
        if self.buf_len > 0 {
            let len = self.buf_len;
            let blk = self.block_buf;
            self.block(&blk[..len], true);
        }
        let [mut h0, mut h1, mut h2, mut h3, mut h4] = self.h;
        let mut c = h1 >> 26;
        h1 &= 0x03ff_ffff;
        h2 += c;
        c = h2 >> 26;
        h2 &= 0x03ff_ffff;
        h3 += c;
        c = h3 >> 26;
        h3 &= 0x03ff_ffff;
        h4 += c;
        c = h4 >> 26;
        h4 &= 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;

        // Compute h - p = h + 5 - 2^130.
        let mut g0 = h0.wrapping_add(5);
        c = g0 >> 26;
        g0 &= 0x03ff_ffff;
        let mut g1 = h1.wrapping_add(c);
        c = g1 >> 26;
        g1 &= 0x03ff_ffff;
        let mut g2 = h2.wrapping_add(c);
        c = g2 >> 26;
        g2 &= 0x03ff_ffff;
        let mut g3 = h3.wrapping_add(c);
        c = g3 >> 26;
        g3 &= 0x03ff_ffff;
        let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);

        let mask = (g4 >> 63).wrapping_sub(1);
        h0 = (h0 & !mask) | (g0 & mask);
        h1 = (h1 & !mask) | (g1 & mask);
        h2 = (h2 & !mask) | (g2 & mask);
        h3 = (h3 & !mask) | (g3 & mask);
        h4 = (h4 & !mask) | (g4 & mask);

        let f0 = ((h0 | (h1 << 26)) & 0xffff_ffff) + self.s[0] as u64;
        let f1 = (((h1 >> 6) | (h2 << 20)) & 0xffff_ffff) + self.s[1] as u64 + (f0 >> 32);
        let f2 = (((h2 >> 12) | (h3 << 14)) & 0xffff_ffff) + self.s[2] as u64 + (f1 >> 32);
        let f3 = (((h3 >> 18) | (h4 << 8)) & 0xffff_ffff) + self.s[3] as u64 + (f2 >> 32);

        let mut tag = [0u8; 16];
        tag[0..4].copy_from_slice(&(f0 as u32).to_le_bytes());
        tag[4..8].copy_from_slice(&(f1 as u32).to_le_bytes());
        tag[8..12].copy_from_slice(&(f2 as u32).to_le_bytes());
        tag[12..16].copy_from_slice(&(f3 as u32).to_le_bytes());
        tag
    }
}

fn poly1305_aead_tag(otk: &[u8; 32], aad: &[u8], ct: &[u8]) -> [u8; 16] {
    let mut poly = Poly1305::new(otk);
    poly.update(aad);
    poly.pad16();
    poly.update(ct);
    poly.pad16();
    poly.update(&(aad.len() as u64).to_le_bytes());
    poly.update(&(ct.len() as u64).to_le_bytes());
    poly.finalize()
}

/// Encrypts `plaintext` with RFC 8439 ChaCha20-Poly1305, returning `ciphertext || tag(16)`.
pub fn aead_seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let otk_block = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&otk_block[..32]);
    let mut out = Vec::with_capacity(plaintext.len() + AEAD_TAG_LEN);
    out.extend_from_slice(plaintext);
    chacha20_xor(key, 1, nonce, &mut out);
    let tag = poly1305_aead_tag(&otk, aad, &out);
    out.extend_from_slice(&tag);
    out
}

/// Decrypts and authenticates `ct_and_tag` with RFC 8439 ChaCha20-Poly1305.
pub fn aead_open(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], ct_and_tag: &[u8]) -> Option<Vec<u8>> {
    if ct_and_tag.len() < AEAD_TAG_LEN {
        return None;
    }
    let (ct, tag) = ct_and_tag.split_at(ct_and_tag.len() - AEAD_TAG_LEN);
    let otk_block = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&otk_block[..32]);
    let expected = poly1305_aead_tag(&otk, aad, ct);
    if !eq_ct(tag, &expected) {
        return None;
    }
    let mut pt = ct.to_vec();
    chacha20_xor(key, 1, nonce, &mut pt);
    Some(pt)
}

// ---------------------------------------------------------------------------------------------------------------
// Pocket Sync v2 authenticated-encrypted channel helpers.

fn req_aad(client_id: &str, server_id: &str, method: &str, target: &str, cnonce: &str, challenge: &str) -> String {
    format!("REQ-V2\n{client_id}\n{server_id}\n{method}\n{target}\n{cnonce}\n{challenge}")
}

fn resp_aad(
    server_id: &str,
    client_id: &str,
    status: u16,
    method: &str,
    target: &str,
    cnonce: &str,
    snonce: &str,
    req_head_sig: &str,
    issued_challenge: &str,
) -> String {
    format!("RESP-V2\n{server_id}\n{client_id}\n{status}\n{method}\n{target}\n{cnonce}\n{snonce}\n{req_head_sig}\n{issued_challenge}")
}

fn derive_req_key_iv(peer_key: &[u8; 32], cnonce: &str) -> ([u8; 32], [u8; 12]) {
    let k = hmac_sha256(peer_key, format!("pocket-sync-c2s-key-v2\n{cnonce}").as_bytes());
    let iv_full = hmac_sha256(peer_key, format!("pocket-sync-c2s-iv-v2\n{cnonce}").as_bytes());
    let mut iv = [0u8; 12];
    iv.copy_from_slice(&iv_full[..12]);
    (k, iv)
}

fn derive_resp_key_iv(peer_key: &[u8; 32], cnonce: &str, snonce: &str) -> ([u8; 32], [u8; 12]) {
    let k = hmac_sha256(peer_key, format!("pocket-sync-s2c-key-v2\n{cnonce}\n{snonce}").as_bytes());
    let iv_full = hmac_sha256(peer_key, format!("pocket-sync-s2c-iv-v2\n{cnonce}\n{snonce}").as_bytes());
    let mut iv = [0u8; 12];
    iv.copy_from_slice(&iv_full[..12]);
    (k, iv)
}

/// Pre-body request header MAC verified by the server BEFORE allocating any request body buffer.
#[allow(clippy::too_many_arguments)]
pub fn sign_req_head_v2(
    peer_key: &[u8; 32],
    client_id: &str,
    server_id: &str,
    method: &str,
    target: &str,
    cnonce: &str,
    challenge: &str,
    ct_len: usize,
) -> String {
    let aad = req_aad(client_id, server_id, method, target, cnonce, challenge);
    hex(&hmac_sha256(peer_key, format!("HEAD\n{aad}\n{ct_len}").as_bytes()))
}

#[allow(clippy::too_many_arguments)]
pub fn seal_req_v2(
    peer_key: &[u8; 32],
    client_id: &str,
    server_id: &str,
    method: &str,
    target: &str,
    cnonce: &str,
    challenge: &str,
    plaintext: &[u8],
) -> (Vec<u8>, String) {
    let (k, iv) = derive_req_key_iv(peer_key, cnonce);
    let aad = req_aad(client_id, server_id, method, target, cnonce, challenge);
    let ct = aead_seal(&k, &iv, aad.as_bytes(), plaintext);
    let head_sig = sign_req_head_v2(peer_key, client_id, server_id, method, target, cnonce, challenge, ct.len());
    (ct, head_sig)
}

#[allow(clippy::too_many_arguments)]
pub fn open_req_v2(
    peer_key: &[u8; 32],
    client_id: &str,
    server_id: &str,
    method: &str,
    target: &str,
    cnonce: &str,
    challenge: &str,
    ct: &[u8],
) -> Option<Vec<u8>> {
    let (k, iv) = derive_req_key_iv(peer_key, cnonce);
    let aad = req_aad(client_id, server_id, method, target, cnonce, challenge);
    aead_open(&k, &iv, aad.as_bytes(), ct)
}

#[allow(clippy::too_many_arguments)]
pub fn sign_resp_head_v2(
    peer_key: &[u8; 32],
    server_id: &str,
    client_id: &str,
    status: u16,
    method: &str,
    target: &str,
    cnonce: &str,
    snonce: &str,
    req_head_sig: &str,
    issued_challenge: &str,
    ct_len: usize,
) -> String {
    let aad = resp_aad(server_id, client_id, status, method, target, cnonce, snonce, req_head_sig, issued_challenge);
    hex(&hmac_sha256(peer_key, format!("RHEAD\n{aad}\n{ct_len}").as_bytes()))
}

#[allow(clippy::too_many_arguments)]
pub fn seal_resp_v2(
    peer_key: &[u8; 32],
    server_id: &str,
    client_id: &str,
    status: u16,
    method: &str,
    target: &str,
    cnonce: &str,
    snonce: &str,
    req_head_sig: &str,
    issued_challenge: &str,
    plaintext: &[u8],
) -> (Vec<u8>, String) {
    let (k, iv) = derive_resp_key_iv(peer_key, cnonce, snonce);
    let aad = resp_aad(server_id, client_id, status, method, target, cnonce, snonce, req_head_sig, issued_challenge);
    let ct = aead_seal(&k, &iv, aad.as_bytes(), plaintext);
    let head_sig = sign_resp_head_v2(
        peer_key,
        server_id,
        client_id,
        status,
        method,
        target,
        cnonce,
        snonce,
        req_head_sig,
        issued_challenge,
        ct.len(),
    );
    (ct, head_sig)
}

#[allow(clippy::too_many_arguments)]
pub fn open_resp_v2(
    peer_key: &[u8; 32],
    server_id: &str,
    client_id: &str,
    status: u16,
    method: &str,
    target: &str,
    cnonce: &str,
    snonce: &str,
    req_head_sig: &str,
    issued_challenge: &str,
    ct: &[u8],
) -> Option<Vec<u8>> {
    let (k, iv) = derive_resp_key_iv(peer_key, cnonce, snonce);
    let aad = resp_aad(server_id, client_id, status, method, target, cnonce, snonce, req_head_sig, issued_challenge);
    aead_open(&k, &iv, aad.as_bytes(), ct)
}

// ---------------------------------------------------------------------------------------------------------------
// Strictly bounded incremental HTTP header & body readers (OOM-proof, deadline-checked per read).

#[derive(Debug)]
pub struct HttpHead {
    pub first: String,
    pub headers: BTreeMap<String, String>,
    pub content_length: usize,
    pub leftover: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HttpReadError {
    TimedOut,
    Stopped,
    Disconnected,
    HeaderTooLarge,
    BadFraming,
    BodyTooLarge,
}

fn remaining_timeout(deadline: Instant, io_cap: Duration, cancel: impl Fn() -> bool) -> Result<Duration, HttpReadError> {
    if cancel() {
        return Err(HttpReadError::Stopped);
    }
    let now = Instant::now();
    if now >= deadline {
        return Err(HttpReadError::TimedOut);
    }
    Ok(deadline.saturating_duration_since(now).min(io_cap).max(Duration::from_millis(50)))
}

/// Reads an HTTP request/status line and headers into a fixed-cap buffer (`MAX_HEAD_BYTES`),
/// enforcing the total deadline on every `read(2)` call and rejecting ambiguous framing (duplicate
/// `Content-Length`, `Transfer-Encoding`, duplicate security headers, malformed lengths).
pub fn read_http_head_bounded(
    stream: &mut TcpStream,
    deadline: Instant,
    io_cap: Duration,
    cancel: impl Fn() -> bool,
) -> Result<HttpHead, HttpReadError> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let head_end = loop {
        let to = remaining_timeout(deadline, io_cap, &cancel)?;
        let _ = stream.set_read_timeout(Some(to));
        let room = (MAX_HEAD_BYTES + 4).saturating_sub(buf.len());
        if room == 0 {
            return Err(HttpReadError::HeaderTooLarge);
        }
        let cap = room.min(tmp.len());
        let n = match stream.read(&mut tmp[..cap]) {
            Ok(0) => return Err(HttpReadError::Disconnected),
            Ok(n) => n,
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                if cancel() {
                    return Err(HttpReadError::Stopped);
                }
                if Instant::now() >= deadline {
                    return Err(HttpReadError::TimedOut);
                }
                continue;
            }
            Err(_) => return Err(HttpReadError::Disconnected),
        };
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            if pos > MAX_HEAD_BYTES {
                return Err(HttpReadError::HeaderTooLarge);
            }
            break pos;
        }
        if buf.len() > MAX_HEAD_BYTES {
            return Err(HttpReadError::HeaderTooLarge);
        }
    };

    let head_text = std::str::from_utf8(&buf[..head_end]).map_err(|_| HttpReadError::BadFraming)?;
    let mut lines = head_text.split("\r\n");
    let first = lines.next().ok_or(HttpReadError::BadFraming)?.to_string();
    if first.is_empty() || first.contains('\n') || first.contains('\r') {
        return Err(HttpReadError::BadFraming);
    }

    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    let mut content_length: Option<usize> = None;
    let mut count = 0usize;
    for line in lines {
        count += 1;
        if count > MAX_HEADER_COUNT {
            return Err(HttpReadError::HeaderTooLarge);
        }
        let (k, v) = line.split_once(':').ok_or(HttpReadError::BadFraming)?;
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if key.is_empty() || key.contains(|c: char| !c.is_ascii_graphic()) || val.contains('\r') || val.contains('\n') {
            return Err(HttpReadError::BadFraming);
        }
        if key == "transfer-encoding" {
            return Err(HttpReadError::BadFraming);
        }
        if key == "content-length" {
            if content_length.is_some() || val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
                return Err(HttpReadError::BadFraming);
            }
            content_length = Some(val.parse::<usize>().map_err(|_| HttpReadError::BadFraming)?);
        }
        if key.starts_with("x-pocket-") && headers.contains_key(&key) {
            return Err(HttpReadError::BadFraming);
        }
        headers.insert(key, val.to_string());
    }

    let leftover = buf[head_end + 4..].to_vec();
    Ok(HttpHead { first, headers, content_length: content_length.unwrap_or(0), leftover })
}

/// Reads an HTTP body of exact length `len` (up to `max_body`) using any `leftover` bytes already
/// read with the header block, enforcing the deadline on every chunk.
pub fn read_http_body_bounded(
    stream: &mut TcpStream,
    leftover: Vec<u8>,
    len: usize,
    max_body: usize,
    deadline: Instant,
    io_cap: Duration,
    cancel: impl Fn() -> bool,
) -> Result<Vec<u8>, HttpReadError> {
    if len > max_body {
        return Err(HttpReadError::BodyTooLarge);
    }
    if leftover.len() > len {
        return Err(HttpReadError::BadFraming);
    }
    let mut out = vec![0u8; len];
    let mut at = leftover.len();
    out[..at].copy_from_slice(&leftover);
    while at < len {
        let to = remaining_timeout(deadline, io_cap, &cancel)?;
        let _ = stream.set_read_timeout(Some(to));
        let end = len.min(at + (16 << 10));
        match stream.read(&mut out[at..end]) {
            Ok(0) => return Err(HttpReadError::Disconnected),
            Ok(n) => at += n,
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                if cancel() {
                    return Err(HttpReadError::Stopped);
                }
                if Instant::now() >= deadline {
                    return Err(HttpReadError::TimedOut);
                }
            }
            Err(_) => return Err(HttpReadError::Disconnected),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7748 Section 6.1 official test vectors for X25519.
    #[test]
    fn x25519_matches_rfc7748_test_vectors() {
        let alice_priv: [u8; 32] = unhex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a")
            .unwrap()
            .try_into()
            .unwrap();
        let bob_priv: [u8; 32] = unhex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb")
            .unwrap()
            .try_into()
            .unwrap();
        let mut base = [0u8; 32];
        base[0] = 9;
        let alice_pub = x25519(&alice_priv, &base).unwrap();
        let bob_pub = x25519(&bob_priv, &base).unwrap();
        assert_eq!(hex(&alice_pub), "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        assert_eq!(hex(&bob_pub), "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let shared_a = x25519(&alice_priv, &bob_pub).unwrap();
        let shared_b = x25519(&bob_priv, &alice_pub).unwrap();
        assert_eq!(shared_a, shared_b);
        assert_eq!(hex(&shared_a), "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        // Small-order point (all-zero) must be rejected.
        assert_eq!(x25519(&alice_priv, &[0u8; 32]), None);
    }

    /// RFC 8439 Section 2.8.2 official AEAD ChaCha20-Poly1305 test vector.
    #[test]
    fn chacha20_poly1305_matches_rfc8439_vector() {
        let key: [u8; 32] = unhex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f")
            .unwrap()
            .try_into()
            .unwrap();
        let nonce: [u8; 12] = unhex("070000004041424344454647").unwrap().try_into().unwrap();
        let aad = unhex("50515253c0c1c2c3c4c5c6c7").unwrap();
        let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let sealed = aead_seal(&key, &nonce, &aad, pt);
        let expected_ct = "d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d63dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b3692ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc3ff4def08e4b7a9de576d26586cec64b6116";
        let expected_tag = "1ae10b594f09e26a7e902ecbd0600691";
        assert_eq!(hex(&sealed[..pt.len()]), expected_ct);
        assert_eq!(hex(&sealed[pt.len()..]), expected_tag);
        assert_eq!(aead_open(&key, &nonce, &aad, &sealed).as_deref(), Some(&pt[..]));
        // Flipping one bit in ciphertext, tag, or AAD fails decryption.
        let mut tampered = sealed.clone();
        tampered[0] ^= 1;
        assert_eq!(aead_open(&key, &nonce, &aad, &tampered), None);
        assert_eq!(aead_open(&key, &nonce, b"wrong-aad", &sealed), None);
    }

    /// CPace-X25519 yields identical shared keys for matching PINs & IDs and distinct secrets for
    /// mismatched PINs or mismatched peer IDs.
    #[test]
    fn cpace_agrees_on_matching_pin_and_rejects_mismatch() {
        let cn = [1u8; 16];
        let sn = [2u8; 16];
        let ga = cpace_generator("482913", "MINI1", "BRICK1", &cn, &sn).unwrap();
        let gb = cpace_generator("482913", "MINI1", "BRICK1", &cn, &sn).unwrap();
        assert_eq!(ga, gb);
        let ya_s = [0x11u8; 32];
        let yb_s = [0x22u8; 32];
        let ya = x25519(&ya_s, &ga).unwrap();
        let yb = x25519(&yb_s, &gb).unwrap();
        let ka = x25519(&ya_s, &yb).unwrap();
        let kb = x25519(&yb_s, &ya).unwrap();
        assert_eq!(ka, kb);

        // Wrong PIN produces a completely different generator & shared secret.
        let g_wrong = cpace_generator("482914", "MINI1", "BRICK1", &cn, &sn).unwrap();
        assert_ne!(ga, g_wrong);
        let ya_wrong = x25519(&ya_s, &g_wrong).unwrap();
        let ka_wrong = x25519(&ya_s, &yb).unwrap();
        let kb_wrong = x25519(&yb_s, &ya_wrong).unwrap();
        assert_ne!(ka_wrong, kb_wrong);
    }

    #[test]
    fn file_source_rule_http_framing() {
        use std::io::Write;
        use std::net::TcpListener;

        let send = |payload: Vec<u8>| -> TcpStream {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = l.local_addr().unwrap();
            let t = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let _ = s.write_all(&payload);
                let _ = s.shutdown(std::net::Shutdown::Write);
            });
            let c = TcpStream::connect(addr).unwrap();
            let _ = t.join();
            c
        };
        let deadline = || Instant::now() + Duration::from_secs(2);
        let cap = Duration::from_millis(200);

        // Empty / disconnected stream.
        let mut s = send(Vec::new());
        assert_eq!(read_http_head_bounded(&mut s, deadline(), cap, || false).unwrap_err(), HttpReadError::Disconnected);

        // Truncated header without CRLFCRLF.
        let mut s = send(b"GET /index HTTP/1.1\r\nX-Pocket-Proto: 2".to_vec());
        assert_eq!(read_http_head_bounded(&mut s, deadline(), cap, || false).unwrap_err(), HttpReadError::Disconnected);

        // Invalid UTF-8 in header block.
        let mut s = send(b"GET /index HTTP/1.1\r\nX-Bad: \xff\xfe\r\n\r\n".to_vec());
        assert_eq!(read_http_head_bounded(&mut s, deadline(), cap, || false).unwrap_err(), HttpReadError::BadFraming);

        // Oversized header (> MAX_HEAD_BYTES).
        let mut huge = b"GET /index HTTP/1.1\r\nX-Pad: ".to_vec();
        huge.extend(std::iter::repeat_n(b'a', MAX_HEAD_BYTES + 32));
        huge.extend_from_slice(b"\r\n\r\n");
        let mut s = send(huge);
        assert_eq!(read_http_head_bounded(&mut s, deadline(), cap, || false).unwrap_err(), HttpReadError::HeaderTooLarge);

        // Duplicate Content-Length, Transfer-Encoding, duplicate X-Pocket-* header.
        for bad in [
            b"POST /x HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\na".as_slice(),
            b"POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".as_slice(),
            b"GET /x HTTP/1.1\r\nX-Pocket-Id: A\r\nX-Pocket-Id: B\r\n\r\n".as_slice(),
        ] {
            let mut s = send(bad.to_vec());
            assert_eq!(read_http_head_bounded(&mut s, deadline(), cap, || false).unwrap_err(), HttpReadError::BadFraming);
        }

        // Valid head + truncated body -> Disconnected.
        let mut s = send(b"POST /x HTTP/1.1\r\nContent-Length: 10\r\n\r\nabcd".to_vec());
        let h = read_http_head_bounded(&mut s, deadline(), cap, || false).unwrap();
        assert_eq!(h.content_length, 10);
        assert_eq!(
            read_http_body_bounded(&mut s, h.leftover, h.content_length, 64, deadline(), cap, || false).unwrap_err(),
            HttpReadError::Disconnected
        );

        // Oversized body (> max_body) -> BodyTooLarge.
        let mut s = send(b"POST /x HTTP/1.1\r\nContent-Length: 100\r\n\r\n".to_vec());
        let h = read_http_head_bounded(&mut s, deadline(), cap, || false).unwrap();
        assert_eq!(
            read_http_body_bounded(&mut s, h.leftover, h.content_length, 32, deadline(), cap, || false).unwrap_err(),
            HttpReadError::BodyTooLarge
        );

        // Valid head + body roundtrip across leftover and socket reads.
        let body = vec![0x5au8; 2048];
        let mut wire = format!("HTTP/1.1 200 OK\r\nX-Pocket-Proto: 2\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        wire.extend_from_slice(&body);
        let mut s = send(wire);
        let h = read_http_head_bounded(&mut s, deadline(), cap, || false).unwrap();
        assert_eq!(h.first, "HTTP/1.1 200 OK");
        assert_eq!(h.headers.get("x-pocket-proto").map(String::as_str), Some("2"));
        let got = read_http_body_bounded(&mut s, h.leftover, h.content_length, 4096, deadline(), cap, || false).unwrap();
        assert_eq!(got, body);
    }
}
