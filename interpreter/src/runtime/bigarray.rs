//! Bigarrays: a part of runtime/bigarray.c, enough for Random (whose
//! states are bigarrays of 4 int64s) and the compiler's buffers of
//! bytecode (bytecomp/emitcode.ml): create, set, blit, the dimension,
//! sub-arrays.
//!
//! The custom data: the flags (kind | layout | CAML_BA_SUBARRAY), the
//! number of dimensions, the dimensions, then the elements, as in C on a
//! little-endian machine. A sub-array shares the elements of the bigarray
//! it comes from: instead of elements, it has that bigarray (one that
//! holds its elements: blocks don't move, and are never freed) and the
//! byte offset of its own elements there.

use crate::runtime::alloc::{Heap, load_le, store_le};
use crate::runtime::compare::cmp;
use crate::runtime::custom::CustomOps;
use crate::runtime::fail::{Res, bound_error, failwith, invalid_argument};
use crate::runtime::floats::float_compare;
use crate::runtime::hash;
use crate::runtime::mlvalues::Value;
use crate::runtime::{Prim, Runtime};

pub const MAX_NUM_DIMS: usize = 16;

/// The kinds (enum caml_ba_kind)
const FLOAT32: u64 = 0;
const FLOAT64: u64 = 1;
const SINT8: u64 = 2;
const UINT8: u64 = 3;
const SINT16: u64 = 4;
const UINT16: u64 = 5;
const INT32: u64 = 6;
const INT64: u64 = 7;
const CAML_INT: u64 = 8;
const NATIVE_INT: u64 = 9;
const COMPLEX32: u64 = 10;
const COMPLEX64: u64 = 11;
const CHAR: u64 = 12;
const FLOAT16: u64 = 13;

const KIND_MASK: u64 = 0xFF;
const FORTRAN_LAYOUT: u64 = 0x100;
/// CAML_BA_SUBARRAY: the data is another bigarray's
const SUBARRAY: u64 = 0x800;

/// caml_ba_element_size
fn element_size(kind: u64) -> usize {
    [4, 8, 1, 1, 2, 2, 4, 8, 8, 8, 8, 16, 1, 2][kind as usize]
}

/// A view of a bigarray's description.
/// The i-th word of the custom data of a bigarray (or of its elements).
fn word(d: &[u8], i: usize) -> u64 {
    load_le(&d[8 * i..8 * i + 8])
}

/// The custom data of a bigarray starts with the words flags, number of
/// dimensions, dimensions, and then (`extra`) the base and offset of a
/// subarray.
fn write_header(d: &mut [u8], flags: u64, dims: &[usize], extra: &[u64]) {
    let words =
        [flags, dims.len() as u64].into_iter().chain(dims.iter().map(|&x| x as u64)).chain(extra.iter().copied());
    for (i, w) in words.enumerate() {
        store_le(&mut d[8 * i..8 * i + 8], w);
    }
}

pub struct Ba {
    pub flags: u64,
    pub dims: Vec<usize>,
}

impl Ba {
    pub fn of_value(heap: &Heap, v: Value) -> Ba {
        let d = heap.custom_data(v);
        let nd = word(d, 1) as usize;
        Ba { flags: word(d, 0), dims: (0..nd).map(|i| word(d, 2 + i) as usize).collect() }
    }

    pub fn kind(&self) -> u64 {
        self.flags & KIND_MASK
    }

    pub fn num_elts(&self) -> usize {
        self.dims.iter().product()
    }

    /// Where the elements start in the custom data.
    fn data_start(&self) -> usize {
        8 * (2 + self.dims.len())
    }

    /// caml_ba_offset: the index of an element, if in the array.
    fn offset(&self, index: &[i64]) -> Res<usize> {
        let mut offset = 0usize;
        if self.flags & FORTRAN_LAYOUT == 0 {
            for (i, &d) in self.dims.iter().enumerate() {
                if index[i] as u64 >= d as u64 {
                    return bound_error();
                }
                offset = offset * d + index[i] as usize;
            }
        } else {
            for (i, &d) in self.dims.iter().enumerate().rev() {
                if (index[i] - 1) as u64 >= d as u64 {
                    return bound_error();
                }
                offset = offset * d + (index[i] - 1) as usize;
            }
        }
        Ok(offset)
    }
}

/// Where the elements of v are: the bigarray that holds them, and the
/// range of their bytes in its custom data.
fn location(heap: &Heap, v: Value) -> (Value, std::ops::Range<usize>) {
    let b = Ba::of_value(heap, v);
    let len = b.num_elts() * element_size(b.kind());
    let start = b.data_start();
    if b.flags & SUBARRAY == 0 {
        return (v, start..start + len);
    }
    let d = heap.custom_data(v);
    let extra = 2 + b.dims.len();
    let (base, offset) = (Value(word(d, extra)), word(d, extra + 1) as usize);
    let base_start = Ba::of_value(heap, base).data_start() + offset;
    (base, base_start..base_start + len)
}

/// The bytes of the elements of v.
pub fn data(heap: &Heap, v: Value) -> &[u8] {
    let (base, range) = location(heap, v);
    &heap.custom_data(base)[range]
}

pub fn data_mut(heap: &mut Heap, v: Value) -> &mut [u8] {
    let (base, range) = location(heap, v);
    &mut heap.custom_data_mut(base)[range]
}

/// A bigarray sharing the elements of v, from byte `offset` (caml_ba_alloc
/// with CAML_BA_SUBARRAY).
fn alloc_sub(heap: &mut Heap, v: Value, flags: u64, dims: &[usize], offset: usize) -> Value {
    let (base, range) = location(heap, v);
    let base_offset = range.start - Ba::of_value(heap, base).data_start() + offset;
    let r = heap.alloc_custom(CustomOps::Bigarray, 8 * (2 + dims.len()) + 16);
    write_header(heap.custom_data_mut(r), flags | SUBARRAY, dims, &[base.0, base_offset as u64]);
    r
}

/// caml_ba_alloc: a new bigarray, its elements 0.
fn alloc(heap: &mut Heap, flags: u64, dims: &[usize]) -> Res<Value> {
    let kind = flags & KIND_MASK;
    if kind == FLOAT16 {
        return failwith("Bigarray: float16 elements are not supported by this interpreter");
    }
    let size = dims.iter().try_fold(element_size(kind), |acc, &d| acc.checked_mul(d));
    let Some(size) = size.filter(|&s| s < 1 << 40) else {
        return Err(crate::runtime::fail::Fail::OutOfMemory);
    };
    let v = heap.alloc_custom(CustomOps::Bigarray, 8 * (2 + dims.len()) + size);
    write_header(heap.custom_data_mut(v), flags, dims, &[]);
    Ok(v)
}

/// The bytes of a value as an element of this kind.
fn element_bytes(rt: &Runtime, kind: u64, x: Value) -> Vec<u8> {
    match kind {
        FLOAT32 => (rt.double(x) as f32).to_le_bytes().to_vec(),
        FLOAT64 => rt.double(x).to_le_bytes().to_vec(),
        SINT8 | UINT8 | CHAR => vec![x.int() as u8],
        SINT16 | UINT16 => (x.int() as u16).to_le_bytes().to_vec(),
        INT32 => rt.heap.int32_val(x).to_le_bytes().to_vec(),
        INT64 => rt.heap.int64_val(x).to_le_bytes().to_vec(),
        NATIVE_INT => rt.heap.nativeint_val(x).to_le_bytes().to_vec(),
        CAML_INT => x.int().to_le_bytes().to_vec(),
        COMPLEX32 => {
            let mut b = (rt.heap.double_field(x, 0) as f32).to_le_bytes().to_vec();
            b.extend_from_slice(&(rt.heap.double_field(x, 1) as f32).to_le_bytes());
            b
        }
        _ => {
            let mut b = rt.heap.double_field(x, 0).to_le_bytes().to_vec();
            b.extend_from_slice(&rt.heap.double_field(x, 1).to_le_bytes());
            b
        }
    }
}

fn set_element(rt: &mut Runtime, v: Value, offset: usize, x: Value) {
    let kind = Ba::of_value(&rt.heap, v).kind();
    let b = element_bytes(rt, kind, x);
    let size = b.len();
    data_mut(&mut rt.heap, v)[offset * size..(offset + 1) * size].copy_from_slice(&b);
}

/// caml_ba_set_aux
fn set_n(rt: &mut Runtime, v: Value, index: &[Value], x: Value) -> Res<Value> {
    let b = Ba::of_value(&rt.heap, v);
    if index.len() != b.dims.len() {
        return invalid_argument("Bigarray.set: wrong number of indices");
    }
    let index: Vec<i64> = index.iter().map(|i| i.int()).collect();
    let offset = b.offset(&index)?;
    set_element(rt, v, offset, x);
    Ok(Value::UNIT)
}

/// caml_ba_compare: kinds and layouts, numbers of dimensions, dimensions,
/// then the elements. (A NaN compares as in compare, below the other
/// floats; that `=` is false on NaNs is not reported.)
pub fn compare(heap: &Heap, v1: Value, v2: Value) -> i64 {
    let (b1, b2) = (Ba::of_value(heap, v1), Ba::of_value(heap, v2));
    let (f1, f2) = (b1.flags & (KIND_MASK | FORTRAN_LAYOUT), b2.flags & (KIND_MASK | FORTRAN_LAYOUT));
    if f1 != f2 {
        return f2 as i64 - f1 as i64;
    }
    if b1.dims.len() != b2.dims.len() {
        return b2.dims.len() as i64 - b1.dims.len() as i64;
    }
    for (d1, d2) in b1.dims.iter().zip(&b2.dims) {
        if d1 != d2 {
            return cmp(d1, d2);
        }
    }
    let (p1, p2) = (data(heap, v1), data(heap, v2));
    /// The first difference of the elements (of n bytes), by `compare`
    fn elements<T>(p1: &[u8], p2: &[u8], n: usize, conv: impl Fn(&[u8]) -> T, compare: impl Fn(T, T) -> i64) -> i64 {
        let mut differences = p1.chunks_exact(n).zip(p2.chunks_exact(n)).map(|(a, b)| compare(conv(a), conv(b)));
        differences.find(|&c| c != 0).unwrap_or(0)
    }
    fn le<const N: usize>(b: &[u8]) -> [u8; N] {
        b.try_into().unwrap()
    }
    match b1.kind() {
        FLOAT32 | COMPLEX32 => elements(p1, p2, 4, |b| f32::from_le_bytes(le(b)) as f64, float_compare),
        FLOAT64 | COMPLEX64 => elements(p1, p2, 8, |b| f64::from_le_bytes(le(b)), float_compare),
        UINT8 | CHAR => elements(p1, p2, 1, |b| b[0], cmp),
        SINT8 => elements(p1, p2, 1, |b| b[0] as i8, cmp),
        UINT16 => elements(p1, p2, 2, |b| u16::from_le_bytes(le(b)), cmp),
        SINT16 => elements(p1, p2, 2, |b| i16::from_le_bytes(le(b)), cmp),
        INT32 => elements(p1, p2, 4, |b| i32::from_le_bytes(le(b)), cmp),
        _ => elements(p1, p2, 8, |b| i64::from_le_bytes(le(b)), cmp),
    }
}

/// caml_ba_hash: the first elements (256 bytes at most).
pub fn hash(heap: &Heap, v: Value) -> i64 {
    let b = Ba::of_value(heap, v);
    let p = data(heap, v);
    let mut num_elts = b.num_elts();
    let mut h = 0u32;
    let word = load_le;
    match b.kind() {
        CHAR | SINT8 | UINT8 => {
            num_elts = num_elts.min(256);
            for c in p[..num_elts].chunks(4) {
                h = hash::mix(h, word(c) as u32);
            }
        }
        SINT16 | UINT16 => {
            num_elts = num_elts.min(128);
            for c in p[..2 * num_elts].chunks(4) {
                h = hash::mix(h, word(c) as u32);
            }
        }
        INT32 => {
            for c in p.as_chunks::<4>().0.iter().take(64) {
                h = hash::mix(h, word(c) as u32);
            }
        }
        CAML_INT | NATIVE_INT => {
            for c in p.as_chunks::<8>().0.iter().take(64) {
                h = hash::mix_intnat(h, word(c) as i64);
            }
        }
        INT64 => {
            for c in p.as_chunks::<8>().0.iter().take(32) {
                h = hash::mix_int64(h, word(c) as i64);
            }
        }
        FLOAT32 | COMPLEX32 => {
            for c in p.as_chunks::<4>().0.iter().take(64) {
                h = hash::mix_float(h, f32::from_bits(word(c) as u32));
            }
        }
        _ => {
            for c in p.as_chunks::<8>().0.iter().take(32) {
                h = hash::mix_double(h, f64::from_bits(word(c)));
            }
        }
    }
    h as i64
}

/// The dimensions in an OCaml array (for the function `name`).
fn dims_of(rt: &Runtime, v: Value, name: &str) -> Res<Vec<usize>> {
    let num_dims = rt.heap.wosize(v);
    if num_dims > MAX_NUM_DIMS {
        return invalid_argument(format!("Bigarray.{name}: bad number of dimensions"));
    }
    (0..num_dims)
        .map(|i| match rt.heap.field(v, i).int() {
            d if d < 0 => invalid_argument(format!("Bigarray.{name}: negative dimension")),
            d => Ok(d as usize),
        })
        .collect()
}

/// The constructors of Bigarray.kind and Bigarray.layout, in the order of
/// their declarations (that of enum caml_ba_kind, and C, Fortran).
const KINDS: &[&str] = &[
    "Float32",
    "Float64",
    "Int8_signed",
    "Int8_unsigned",
    "Int16_signed",
    "Int16_unsigned",
    "Int32",
    "Int64",
    "Int",
    "Nativeint",
    "Complex32",
    "Complex64",
    "Char",
    "Float16",
];
const LAYOUTS: &[&str] = &["C_layout", "Fortran_layout"];

fn ba_create(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let dims = dims_of(rt, a[2], "create")?;
    let kind = rt.constant_index(a[0], KINDS) as u64;
    let flags = kind | ((rt.constant_index(a[1], LAYOUTS) as u64) << 8);
    alloc(&mut rt.heap, flags, &dims)
}

fn ba_blit(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (src, dst) = (Ba::of_value(&rt.heap, a[0]), Ba::of_value(&rt.heap, a[1]));
    if src.dims != dst.dims {
        return invalid_argument("Bigarray.blit: dimension mismatch");
    }
    let bytes = data(&rt.heap, a[0]).to_vec();
    let n = bytes.len().min(data(&rt.heap, a[1]).len());
    data_mut(&mut rt.heap, a[1])[..n].copy_from_slice(&bytes[..n]);
    Ok(Value::UNIT)
}

fn dim(rt: &Runtime, v: Value, n: usize) -> Res<Value> {
    let b = Ba::of_value(&rt.heap, v);
    match b.dims.get(n) {
        Some(&d) => Ok(Value::of_int(d as i64)),
        None => invalid_argument("Bigarray.dim"),
    }
}

/// caml_ba_sub: a sub-array of the same number of dimensions.
fn ba_sub(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let b = Ba::of_value(&rt.heap, a[0]);
    let (mut ofs, len) = (a[1].int(), a[2].int());
    let nd = b.dims.len();
    // C layout: the first dimension is reduced; Fortran: the last one
    let (mul, changed_dim): (usize, usize) = if b.flags & FORTRAN_LAYOUT == 0 {
        (b.dims[1.min(nd)..].iter().product(), 0)
    } else {
        ofs -= 1; // Fortran arrays start at 1
        (b.dims[..nd.saturating_sub(1)].iter().product(), nd.saturating_sub(1))
    };
    if nd == 0 || ofs < 0 || len < 0 || ofs + len > b.dims[changed_dim] as i64 {
        return invalid_argument("Bigarray.sub: bad sub-array");
    }
    let mut dims = b.dims.clone();
    dims[changed_dim] = len as usize;
    let offset = ofs as usize * mul * element_size(b.kind());
    Ok(alloc_sub(&mut rt.heap, a[0], b.flags, &dims, offset))
}

/// caml_lxm_next (prng.c): the next number of a Random state, the L64X128
/// generator of the LXM family; the state: a, s, x0, x1.
fn lxm_next(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    const M: u64 = 0xd1342543de82ef95;
    let st = data(&rt.heap, a[0]);
    let (sa, s, mut q0, mut q1) = (word(st, 0), word(st, 1), word(st, 2), word(st, 3));
    // Combining operation, mixing function
    let mut z = s.wrapping_add(q0);
    z = (z ^ (z >> 32)).wrapping_mul(0xdaba0b6eb09322e3);
    z = (z ^ (z >> 32)).wrapping_mul(0xdaba0b6eb09322e3);
    z ^= z >> 32;
    // LCG update
    let s = s.wrapping_mul(M).wrapping_add(sa);
    // XBG update
    q1 ^= q0;
    q0 = q0.rotate_left(24);
    q0 = q0 ^ q1 ^ (q1 << 16);
    q1 = q1.rotate_left(37);
    let st = data_mut(&mut rt.heap, a[0]);
    for (i, w) in [(1, s), (2, q0), (3, q1)] {
        store_le(&mut st[8 * i..8 * i + 8], w);
    }
    Ok(rt.heap.copy_int64(z as i64))
}

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[&[
    ("caml_ba_create", ba_create),
    ("caml_ba_set_1", |rt, a| set_n(rt, a[0], &a[1..2], a[2])),
    ("caml_ba_dim_1", |rt, a| dim(rt, a[0], 0)),
    ("caml_ba_blit", ba_blit),
    ("caml_ba_sub", ba_sub),
    ("caml_lxm_next", lxm_next),
]];
