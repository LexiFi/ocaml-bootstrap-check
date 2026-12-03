//! Digests: MD5 (runtime/md5.c, RFC 1321), which Digest uses by default
//! and the compiler for the CRCs of interfaces, and BLAKE2b
//! (runtime/blake2.c, RFC 7693), for Digest.BLAKE*.

use crate::runtime::fail::{Fail, Res};
use crate::runtime::io::chan;
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::Value;

// -- MD5 --------------------------------------------------------------------------------

pub struct Md5 {
    buf: [u32; 4],
    /// The number of bytes hashed
    len: u64,
    /// The bytes of a block not hashed yet
    pending: Vec<u8>,
}

const S: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4,
    11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

/// floor(2^32 |sin(i + 1)|)
const K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af,
    0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa,
    0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8,
    0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97,
    0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1,
    0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

impl Default for Md5 {
    fn default() -> Self {
        Self::new()
    }
}

impl Md5 {
    pub fn new() -> Md5 {
        Md5 { buf: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476], len: 0, pending: Vec::with_capacity(64) }
    }

    fn transform(&mut self, block: &[u8]) {
        let m: Vec<u32> = block.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect();
        let [mut a, mut b, mut c, mut d] = self.buf;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let x = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(x.rotate_left(S[i]));
        }
        for (h, x) in self.buf.iter_mut().zip([a, b, c, d]) {
            *h = h.wrapping_add(x);
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.len += data.len() as u64;
        if !self.pending.is_empty() {
            let n = (64 - self.pending.len()).min(data.len());
            self.pending.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.pending.len() < 64 {
                return;
            }
            let block = std::mem::take(&mut self.pending);
            self.transform(&block);
            self.pending = block;
            self.pending.clear();
        }
        let (blocks, rest) = data.as_chunks::<64>();
        for block in blocks {
            self.transform(block);
        }
        self.pending.extend_from_slice(rest);
    }

    pub fn finish(mut self) -> [u8; 16] {
        let bits = self.len.wrapping_mul(8);
        let mut pad = vec![0x80];
        pad.resize((55usize.wrapping_sub(self.pending.len()) % 64) + 1, 0);
        pad.extend_from_slice(&bits.to_le_bytes());
        let len = self.len;
        self.update(&pad);
        self.len = len;
        debug_assert!(self.pending.is_empty());
        let mut digest = [0; 16];
        for (i, w) in self.buf.iter().enumerate() {
            digest[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
        digest
    }
}

pub fn md5(data: &[u8]) -> [u8; 16] {
    let mut ctx = Md5::new();
    ctx.update(data);
    ctx.finish()
}

/// caml_md5_channel(chan, toread): all the rest of the channel if toread
/// < 0.
fn md5_chan(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let ch = chan(rt, a[0]);
    let mut toread = a[1].int();
    let mut ctx = Md5::new();
    let mut buffer = [0u8; 4096];
    if toread < 0 {
        loop {
            let read = rt.io.getblock(ch, &mut buffer)?;
            if read == 0 {
                break;
            }
            ctx.update(&buffer[..read]);
        }
    } else {
        while toread > 0 {
            let n = (toread as usize).min(buffer.len());
            let read = rt.io.getblock(ch, &mut buffer[..n])?;
            if read == 0 {
                return Err(Fail::EndOfFile);
            }
            ctx.update(&buffer[..read]);
            toread -= read as i64;
        }
    }
    Ok(rt.string(&ctx.finish()))
}

/// caml_md5_string(s, ofs, len)
fn md5_string(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (ofs, len) = (a[1].int() as usize, a[2].int() as usize);
    let d = md5(&rt.heap.bytes(a[0])[ofs..ofs + len]);
    Ok(rt.string(&d))
}

// -- BLAKE2b ----------------------------------------------------------------------------

const BLOCKSIZE: usize = 128;

const IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

const SIGMA: [[usize; 16]; 12] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
];

/// struct BLAKE2_context
pub struct Blake2 {
    h: [u64; 8],
    len: [u64; 2],
    numbytes: usize,
    buffer: [u8; BLOCKSIZE],
}

/// The size of a context, kept in an OCaml string (as OCaml 5.2 does).
const CONTEXT_SIZE: usize = 8 * 8 + 2 * 8 + 8 + BLOCKSIZE;

impl Blake2 {
    /// caml_BLAKE2Init
    pub fn new(hashlen: usize, key: &[u8]) -> Blake2 {
        let mut s = Blake2 { h: IV, len: [0, 0], numbytes: 0, buffer: [0; BLOCKSIZE] };
        s.h[0] ^= 0x01010000 | ((key.len() as u64) << 8) | hashlen as u64;
        if !key.is_empty() {
            let keylen = key.len().min(64);
            s.buffer[..keylen].copy_from_slice(&key[..keylen]);
            s.numbytes = BLOCKSIZE;
        }
        s
    }

    fn compress(&mut self, data: &[u8; BLOCKSIZE], numbytes: usize, is_last_block: bool) {
        self.len[0] = self.len[0].wrapping_add(numbytes as u64);
        if self.len[0] < numbytes as u64 {
            self.len[1] = self.len[1].wrapping_add(1);
        }
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(&self.h);
        v[8..].copy_from_slice(&IV);
        v[12] ^= self.len[0];
        v[13] ^= self.len[1];
        if is_last_block {
            v[14] = !v[14];
        }
        let m: Vec<u64> = data.as_chunks::<8>().0.iter().map(|w| u64::from_le_bytes(*w)).collect();
        let mix = |v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64| {
            v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
            v[d] = (v[d] ^ v[a]).rotate_right(32);
            v[c] = v[c].wrapping_add(v[d]);
            v[b] = (v[b] ^ v[c]).rotate_right(24);
            v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
            v[d] = (v[d] ^ v[a]).rotate_right(16);
            v[c] = v[c].wrapping_add(v[d]);
            v[b] = (v[b] ^ v[c]).rotate_right(63);
        };
        for s in &SIGMA {
            mix(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
            mix(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
            mix(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
            mix(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
            mix(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
            mix(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
            mix(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
            mix(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
        }
        for i in 0..8 {
            self.h[i] ^= v[i] ^ v[i + 8];
        }
    }

    /// caml_BLAKE2Update: keeps the last block (full or not) for finish.
    pub fn update(&mut self, mut data: &[u8]) {
        if self.numbytes > 0 {
            let n = BLOCKSIZE - self.numbytes;
            if data.len() <= n {
                self.buffer[self.numbytes..self.numbytes + data.len()].copy_from_slice(data);
                self.numbytes += data.len();
                return;
            }
            self.buffer[self.numbytes..].copy_from_slice(&data[..n]);
            let block = self.buffer;
            self.compress(&block, BLOCKSIZE, false);
            data = &data[n..];
        }
        while data.len() > BLOCKSIZE {
            self.compress(data[..BLOCKSIZE].try_into().unwrap(), BLOCKSIZE, false);
            data = &data[BLOCKSIZE..];
        }
        self.buffer[..data.len()].copy_from_slice(data);
        self.numbytes = data.len();
    }

    /// caml_BLAKE2Final
    pub fn finish(mut self, hashlen: usize) -> Vec<u8> {
        self.buffer[self.numbytes..].fill(0);
        let block = self.buffer;
        self.compress(&block, self.numbytes, true);
        (0..hashlen).map(|i| (self.h[i / 8] >> (8 * (i % 8))) as u8).collect()
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(CONTEXT_SIZE);
        for w in self.h.iter().chain(&self.len) {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b.extend_from_slice(&(self.numbytes as u64).to_le_bytes());
        b.extend_from_slice(&self.buffer);
        b
    }

    fn of_bytes(b: &[u8]) -> Blake2 {
        let word = |i: usize| u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap());
        Blake2 {
            h: std::array::from_fn(word),
            len: [word(8), word(9)],
            numbytes: word(10) as usize,
            buffer: b[88..88 + BLOCKSIZE].try_into().unwrap(),
        }
    }
}

/// caml_blake2_string(hashlen, key, buf, ofs, len)
fn blake2_string(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let hashlen = a[0].int() as usize;
    let mut ctx = Blake2::new(hashlen, rt.heap.bytes(a[1]));
    let (ofs, len) = (a[3].int() as usize, a[4].int() as usize);
    ctx.update(&rt.heap.bytes(a[2])[ofs..ofs + len]);
    Ok(rt.string(&ctx.finish(hashlen)))
}

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[&[
    ("caml_md5_string", md5_string),
    ("caml_md5_bytes", md5_string),
    ("caml_md5_chan", md5_chan),
    ("caml_blake2_create", |rt, a| {
        let ctx = Blake2::new(a[0].int() as usize, rt.heap.bytes(a[1]));
        Ok(rt.string(&ctx.to_bytes()))
    }),
    ("caml_blake2_update", |rt, a| {
        let mut ctx = Blake2::of_bytes(rt.heap.bytes(a[0]));
        let (ofs, len) = (a[2].int() as usize, a[3].int() as usize);
        ctx.update(&rt.heap.bytes(a[1])[ofs..ofs + len]);
        rt.heap.bytes_mut(a[0]).copy_from_slice(&ctx.to_bytes());
        Ok(Value::UNIT)
    }),
    ("caml_blake2_final", |rt, a| {
        let ctx = Blake2::of_bytes(rt.heap.bytes(a[0]));
        let hash = ctx.finish(a[1].int() as usize);
        Ok(rt.string(&hash))
    }),
    ("caml_blake2_string", blake2_string),
    ("caml_blake2_bytes", blake2_string),
]];
