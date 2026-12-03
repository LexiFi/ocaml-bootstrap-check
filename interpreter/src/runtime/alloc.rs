//! The heap: OCaml blocks laid out as by OCaml's runtime (a header word,
//! then the fields; see mlvalues.rs), in one byte vector that only grows.
//! Nothing is freed: each compilation is a process of its own.
//!
//! Words are little-endian whatever the host, so the bytes of strings and
//! floats are where they would be on x86-64 or arm64. A value is the byte
//! address of a block's first field (see Value): reading a field reads 8
//! bytes there. Indexing is checked by Rust, so an invalid address
//! panics; reading past the end of a block (a bug of the interpreter) is
//! caught by debug assertions only, as the check costs a header read.

use crate::runtime::custom::CustomOps;
use crate::runtime::mlvalues::{Value, header, tag};

/// The little-endian unsigned integer in b (8 bytes at most).
pub fn load_le(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |w, &b| (w << 8) | b as u64)
}

/// Write the low bytes of w in b, little-endian (8 bytes at most).
pub fn store_le(b: &mut [u8], w: u64) {
    b.copy_from_slice(&w.to_le_bytes()[..b.len()]);
}

pub struct Heap {
    mem: Vec<u8>,
    next_oo_id: i64,
}

/// Atoms (blocks of size 0, one per tag) come first, the header of atom t
/// at byte 8 t: then no block is at address 0.
const N_ATOMS: usize = 256;

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

impl Heap {
    pub fn new() -> Heap {
        let mut mem = Vec::with_capacity(1 << 20);
        for t in 0..N_ATOMS {
            mem.extend_from_slice(&header::make(0, t as u8).to_le_bytes());
        }
        Heap { mem, next_oo_id: 0 }
    }

    /// The bytes used.
    pub fn size(&self) -> usize {
        self.mem.len()
    }

    /// The block of size 0 with this tag (Atom).
    pub fn atom(&self, tag: u8) -> Value {
        Value(8 * tag as u64 + 8)
    }

    /// A new block (caml_alloc): its fields are () if it holds values,
    /// else 0.
    pub fn alloc(&mut self, wosize: usize, tag: u8) -> Value {
        if wosize == 0 {
            return self.atom(tag);
        }
        let hd = self.mem.len();
        self.mem.extend_from_slice(&header::make(wosize as u64, tag).to_le_bytes());
        if tag < tag::NO_SCAN {
            for _ in 0..wosize {
                self.mem.extend_from_slice(&Value::UNIT.0.to_le_bytes());
            }
        } else {
            self.mem.resize(self.mem.len() + 8 * wosize, 0);
        }
        Value(hd as u64 + 8)
    }

    // -- Words ---------------------------------------------------------------

    fn word_at(&self, a: usize) -> u64 {
        u64::from_le_bytes(self.mem[a..a + 8].try_into().unwrap())
    }

    fn set_word_at(&mut self, a: usize, w: u64) {
        self.mem[a..a + 8].copy_from_slice(&w.to_le_bytes());
    }

    pub fn header(&self, v: Value) -> u64 {
        self.word_at(v.0 as usize - 8)
    }

    pub fn wosize(&self, v: Value) -> usize {
        header::wosize(self.header(v)) as usize
    }

    pub fn tag(&self, v: Value) -> u8 {
        header::tag(self.header(v))
    }

    pub fn set_tag(&mut self, v: Value, t: u8) {
        let hd = self.header(v);
        self.set_word_at(v.0 as usize - 8, (hd & !0xFF) | t as u64);
    }

    /// Make `dummy` a copy of the block v, its tag and fields
    /// (caml_update_dummy). It can be larger than v (`let rec`): it is
    /// shrunk, and nothing looks at the words left after it.
    pub fn overwrite(&mut self, dummy: Value, v: Value) {
        let (n, t) = (self.wosize(v), self.tag(v));
        assert!(n <= self.wosize(dummy));
        self.mem.copy_within(v.0 as usize..v.0 as usize + 8 * n, dummy.0 as usize);
        self.set_word_at(dummy.0 as usize - 8, header::make(n as u64, t));
    }

    /// Field i of a block, as a value.
    pub fn field(&self, v: Value, i: usize) -> Value {
        debug_assert!(i < self.wosize(v), "field {i} of a block of size {}", self.wosize(v));
        Value(self.word_at(v.0 as usize + 8 * i))
    }

    pub fn set_field(&mut self, v: Value, i: usize, x: Value) {
        debug_assert!(i < self.wosize(v));
        self.set_word_at(v.0 as usize + 8 * i, x.0);
    }

    /// Field i of a block, as a word (of a block that holds no values).
    pub fn raw_field(&self, v: Value, i: usize) -> u64 {
        debug_assert!(i < self.wosize(v));
        self.word_at(v.0 as usize + 8 * i)
    }

    pub fn set_raw_field(&mut self, v: Value, i: usize, w: u64) {
        debug_assert!(i < self.wosize(v));
        self.set_word_at(v.0 as usize + 8 * i, w);
    }

    // -- Floats --------------------------------------------------------------

    pub fn copy_double(&mut self, d: f64) -> Value {
        let v = self.alloc(1, tag::DOUBLE);
        self.set_raw_field(v, 0, d.to_bits());
        v
    }

    pub fn double(&self, v: Value) -> f64 {
        f64::from_bits(self.raw_field(v, 0))
    }

    /// Element i of a float array (Double_flat_field).
    pub fn double_field(&self, v: Value, i: usize) -> f64 {
        f64::from_bits(self.raw_field(v, i))
    }

    pub fn set_double_field(&mut self, v: Value, i: usize, d: f64) {
        self.set_raw_field(v, i, d.to_bits());
    }

    // -- Strings -------------------------------------------------------------

    /// A string of `len` bytes, all 0 (caml_alloc_string): its last byte
    /// says how many bytes of the last word are not part of the string,
    /// minus one.
    pub fn alloc_string(&mut self, len: usize) -> Value {
        let wosize = (len + 8) / 8;
        let v = self.alloc(wosize, tag::STRING);
        let last = v.0 as usize + 8 * wosize - 1;
        self.mem[last] = (8 * wosize - 1 - len) as u8;
        v
    }

    pub fn copy_string(&mut self, s: &[u8]) -> Value {
        let v = self.alloc_string(s.len());
        self.bytes_mut(v).copy_from_slice(s);
        v
    }

    pub fn string_length(&self, v: Value) -> usize {
        let size = 8 * self.wosize(v);
        size - 1 - self.mem[v.0 as usize + size - 1] as usize
    }

    /// The n-th 16-bit signed integer of the string v (the tables of
    /// ocamlyacc and ocamllex: Short in C).
    pub fn short(&self, v: Value, n: i64) -> i16 {
        load_le(&self.bytes(v)[2 * n as usize..][..2]) as u16 as i16
    }

    pub fn bytes(&self, v: Value) -> &[u8] {
        let a = v.0 as usize;
        &self.mem[a..a + self.string_length(v)]
    }

    pub fn bytes_mut(&mut self, v: Value) -> &mut [u8] {
        let a = v.0 as usize;
        let len = self.string_length(v);
        &mut self.mem[a..a + len]
    }

    /// Copies n bytes of the string src from so to the string dst from do
    /// (memmove: they may overlap).
    pub fn blit_bytes(&mut self, src: Value, so: usize, dst: Value, d_o: usize, n: usize) {
        assert!(so + n <= self.string_length(src) && d_o + n <= self.string_length(dst));
        let (s, d) = (src.0 as usize + so, dst.0 as usize + d_o);
        self.mem.copy_within(s..s + n, d);
    }

    /// Copies n fields of the block src from so to the block dst from do
    /// (memmove: they may overlap).
    pub fn blit_fields(&mut self, src: Value, so: usize, dst: Value, d_o: usize, n: usize) {
        assert!(so + n <= self.wosize(src) && d_o + n <= self.wosize(dst));
        let (s, d) = (src.0 as usize + 8 * so, dst.0 as usize + 8 * d_o);
        self.mem.copy_within(s..s + 8 * n, d);
    }

    // -- Custom blocks -------------------------------------------------------

    /// A custom block with `bsize` bytes of data (caml_alloc_custom): field
    /// 0 says which operations it has, the data follows.
    pub fn alloc_custom(&mut self, ops: CustomOps, bsize: usize) -> Value {
        let v = self.alloc(1 + bsize.div_ceil(8), tag::CUSTOM);
        self.set_raw_field(v, 0, ops as u64);
        v
    }

    pub fn custom_ops(&self, v: Value) -> CustomOps {
        CustomOps::of_word(self.raw_field(v, 0))
    }

    /// The data of a custom block (Data_custom_val).
    pub fn custom_data(&self, v: Value) -> &[u8] {
        let a = v.0 as usize + 8;
        &self.mem[a..a + 8 * (self.wosize(v) - 1)]
    }

    pub fn custom_data_mut(&mut self, v: Value) -> &mut [u8] {
        let a = v.0 as usize + 8;
        let len = 8 * (self.wosize(v) - 1);
        &mut self.mem[a..a + len]
    }

    pub fn copy_int32(&mut self, i: i32) -> Value {
        let v = self.alloc_custom(CustomOps::Int32, 4);
        self.custom_data_mut(v)[..4].copy_from_slice(&i.to_le_bytes());
        v
    }

    pub fn int32_val(&self, v: Value) -> i32 {
        i32::from_le_bytes(self.custom_data(v)[..4].try_into().unwrap())
    }

    /// A custom block holding a 64-bit integer.
    fn copy_word(&mut self, ops: CustomOps, i: i64) -> Value {
        let v = self.alloc_custom(ops, 8);
        self.set_raw_field(v, 1, i as u64);
        v
    }

    pub fn copy_int64(&mut self, i: i64) -> Value {
        self.copy_word(CustomOps::Int64, i)
    }

    pub fn int64_val(&self, v: Value) -> i64 {
        self.raw_field(v, 1) as i64
    }

    pub fn copy_nativeint(&mut self, i: i64) -> Value {
        self.copy_word(CustomOps::Nativeint, i)
    }

    pub fn nativeint_val(&self, v: Value) -> i64 {
        self.int64_val(v)
    }

    // -- Objects -------------------------------------------------------------

    /// A new object identifier (caml_fresh_oo_id).
    pub fn fresh_oo_id(&mut self) -> i64 {
        let id = self.next_oo_id;
        self.next_oo_id += 1;
        id
    }
}
