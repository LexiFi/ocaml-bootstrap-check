//! Bigarrays: a part of runtime/bigarray.c, enough for Random (whose
//! states are bigarrays of 4 int64s), the compiler's buffers of bytecode
//! (bytecomp/emitcode.ml) and simple uses: create, get, set, blit, fill,
//! the dimensions, sub-arrays, slices, reshapes, changes of layout. Not
//! supported: float16 elements, mapping files.
//!
//! The custom data: the flags (kind | layout | CAML_BA_SUBARRAY), the
//! number of dimensions, the dimensions, then the elements, as in C on a
//! little-endian machine. A sub-array (and a slice, a reshape...) shares
//! the elements of the bigarray it comes from: instead of elements, it has
//! that bigarray (one that holds its elements: blocks don't move, and are
//! never freed) and the byte offset of its own elements there.

use crate::runtime::custom::CustomOps;
use crate::runtime::fail::{Res, bound_error, failwith, invalid_argument};
use crate::runtime::hash;
use crate::runtime::alloc::Heap;
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::{Value, tag};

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
pub struct Ba {
    pub flags: u64,
    pub dims: Vec<usize>,
}

impl Ba {
    pub fn of_value(heap: &Heap, v: Value) -> Ba {
        let d = heap.custom_data(v);
        let word = |i: usize| u64::from_le_bytes(d[8 * i..8 * i + 8].try_into().unwrap());
        let nd = word(1) as usize;
        Ba { flags: word(0), dims: (0..nd).map(|i| word(2 + i) as usize).collect() }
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
    let word = |i: usize| u64::from_le_bytes(d[start + 8 * i..start + 8 * i + 8].try_into().unwrap());
    let (base, offset) = (Value(word(0)), word(1) as usize);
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
    let d = heap.custom_data_mut(r);
    let mut words = vec![flags | SUBARRAY, dims.len() as u64];
    words.extend(dims.iter().map(|&x| x as u64));
    words.extend([base.0, base_offset as u64]);
    for (i, w) in words.iter().enumerate() {
        d[8 * i..8 * i + 8].copy_from_slice(&w.to_le_bytes());
    }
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
    let d = heap.custom_data_mut(v);
    d[0..8].copy_from_slice(&flags.to_le_bytes());
    d[8..16].copy_from_slice(&(dims.len() as u64).to_le_bytes());
    for (i, &dim) in dims.iter().enumerate() {
        d[16 + 8 * i..24 + 8 * i].copy_from_slice(&(dim as u64).to_le_bytes());
    }
    Ok(v)
}

/// Element `offset` of the data, as a value.
fn get_element(rt: &mut Runtime, v: Value, offset: usize) -> Value {
    let kind = Ba::of_value(&rt.heap, v).kind();
    let size = element_size(kind);
    let e = &data(&rt.heap, v)[offset * size..(offset + 1) * size];
    let le = |n: usize| {
        let mut b = [0u8; 8];
        b[..n].copy_from_slice(&e[..n]);
        u64::from_le_bytes(b)
    };
    match kind {
        FLOAT32 => {
            let d = f32::from_bits(le(4) as u32) as f64;
            rt.box_double(d)
        }
        FLOAT64 => {
            let d = f64::from_bits(le(8));
            rt.box_double(d)
        }
        SINT8 => Value::of_int(le(1) as i8 as i64),
        UINT8 | CHAR => Value::of_int(le(1) as i64),
        SINT16 => Value::of_int(le(2) as i16 as i64),
        UINT16 => Value::of_int(le(2) as i64),
        INT32 => rt.heap.copy_int32(le(4) as i32),
        INT64 => rt.heap.copy_int64(le(8) as i64),
        NATIVE_INT => rt.heap.copy_nativeint(le(8) as i64),
        CAML_INT => Value::of_int(le(8) as i64),
        COMPLEX32 => {
            let (re, im) = (f32::from_le_bytes(e[..4].try_into().unwrap()), f32::from_le_bytes(e[4..].try_into().unwrap()));
            let c = rt.heap.alloc(2, tag::DOUBLE_ARRAY);
            rt.heap.set_double_field(c, 0, re as f64);
            rt.heap.set_double_field(c, 1, im as f64);
            c
        }
        _ => {
            let (re, im) = (f64::from_le_bytes(e[..8].try_into().unwrap()), f64::from_le_bytes(e[8..].try_into().unwrap()));
            let c = rt.heap.alloc(2, tag::DOUBLE_ARRAY);
            rt.heap.set_double_field(c, 0, re);
            rt.heap.set_double_field(c, 1, im);
            c
        }
    }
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

/// caml_ba_get_N
fn get_n(rt: &mut Runtime, v: Value, index: &[Value]) -> Res<Value> {
    let b = Ba::of_value(&rt.heap, v);
    if index.len() != b.dims.len() {
        return invalid_argument("Bigarray.get: wrong number of indices");
    }
    let index: Vec<i64> = index.iter().map(|i| i.int()).collect();
    let offset = b.offset(&index)?;
    Ok(get_element(rt, v, offset))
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

/// caml_ba_uint8_get16/32/64: `width` bytes at a byte index of a
/// one-dimensional array of bytes.
fn uint8_get(rt: &mut Runtime, v: Value, i: Value, width: usize) -> Res<u64> {
    let b = Ba::of_value(&rt.heap, v);
    let idx = i.int();
    if idx < 0 || idx >= b.dims[0] as i64 - (width as i64 - 1) {
        return bound_error();
    }
    let d = &data(&rt.heap, v)[idx as usize..idx as usize + width];
    Ok(d.iter().rev().fold(0, |w, &b| (w << 8) | b as u64))
}

fn uint8_set(rt: &mut Runtime, v: Value, i: Value, width: usize, w: u64) -> Res<Value> {
    let b = Ba::of_value(&rt.heap, v);
    let idx = i.int();
    if idx < 0 || idx >= b.dims[0] as i64 - (width as i64 - 1) {
        return bound_error();
    }
    data_mut(&mut rt.heap, v)[idx as usize..idx as usize + width].copy_from_slice(&w.to_le_bytes()[..width]);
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
            return if d1 < d2 { -1 } else { 1 };
        }
    }
    let (p1, p2) = (data(heap, v1), data(heap, v2));
    fn ints<T: PartialOrd>(p1: &[u8], p2: &[u8], n: usize, conv: impl Fn(&[u8]) -> T) -> i64 {
        for (a, b) in p1.chunks_exact(n).zip(p2.chunks_exact(n)) {
            let (e1, e2) = (conv(a), conv(b));
            if e1 < e2 {
                return -1;
            }
            if e1 > e2 {
                return 1;
            }
        }
        0
    }
    fn floats(p1: &[u8], p2: &[u8], n: usize, conv: impl Fn(&[u8]) -> f64) -> i64 {
        for (a, b) in p1.chunks_exact(n).zip(p2.chunks_exact(n)) {
            let (e1, e2) = (conv(a), conv(b));
            if e1 < e2 {
                return -1;
            }
            if e1 > e2 {
                return 1;
            }
            if e1 != e2 {
                if !e1.is_nan() {
                    return 1;
                }
                if !e2.is_nan() {
                    return -1;
                }
            }
        }
        0
    }
    match b1.kind() {
        FLOAT32 | COMPLEX32 => floats(p1, p2, 4, |b| f32::from_le_bytes(b.try_into().unwrap()) as f64),
        FLOAT64 | COMPLEX64 => floats(p1, p2, 8, |b| f64::from_le_bytes(b.try_into().unwrap())),
        UINT8 | CHAR => ints(p1, p2, 1, |b| b[0]),
        SINT8 => ints(p1, p2, 1, |b| b[0] as i8),
        UINT16 => ints(p1, p2, 2, |b| u16::from_le_bytes(b.try_into().unwrap())),
        SINT16 => ints(p1, p2, 2, |b| i16::from_le_bytes(b.try_into().unwrap())),
        INT32 => ints(p1, p2, 4, |b| i32::from_le_bytes(b.try_into().unwrap())),
        _ => ints(p1, p2, 8, |b| i64::from_le_bytes(b.try_into().unwrap())),
    }
}

/// caml_ba_hash: the first elements (256 bytes at most).
pub fn hash(heap: &Heap, v: Value) -> i64 {
    let b = Ba::of_value(heap, v);
    let p = data(heap, v);
    let mut num_elts = b.num_elts();
    let mut h = 0u32;
    let word = |b: &[u8]| {
        let mut w = [0u8; 8];
        w[..b.len()].copy_from_slice(b);
        u64::from_le_bytes(w)
    };
    match b.kind() {
        CHAR | SINT8 | UINT8 => {
            num_elts = num_elts.min(256);
            for c in p[..num_elts].chunks(4) {
                h = hash::mix_uint32(h, word(c) as u32);
            }
        }
        SINT16 | UINT16 => {
            num_elts = num_elts.min(128);
            for c in p[..2 * num_elts].chunks(4) {
                h = hash::mix_uint32(h, word(c) as u32);
            }
        }
        INT32 => {
            for c in p.as_chunks::<4>().0.iter().take(64) {
                h = hash::mix_uint32(h, word(c) as u32);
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

fn ba_create(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let vdim = a[2];
    let num_dims = rt.heap.wosize(vdim);
    if num_dims > MAX_NUM_DIMS {
        return invalid_argument("Bigarray.create: bad number of dimensions");
    }
    let mut dims = Vec::new();
    for i in 0..num_dims {
        let d = rt.heap.field(vdim, i).int();
        if d < 0 {
            return invalid_argument("Bigarray.create: negative dimension");
        }
        dims.push(d as usize);
    }
    let flags = a[0].int() as u64 | ((a[1].int() as u64) << 8);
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

fn ba_fill(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let kind = Ba::of_value(&rt.heap, a[0]).kind();
    let e = element_bytes(rt, kind, a[1]);
    for chunk in data_mut(&mut rt.heap, a[0]).chunks_exact_mut(e.len()) {
        chunk.copy_from_slice(&e);
    }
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

/// caml_ba_slice: fix the first indices (the last ones, in Fortran
/// layout).
fn ba_slice(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let b = Ba::of_value(&rt.heap, a[0]);
    let num_inds = rt.heap.wosize(a[1]);
    let nd = b.dims.len();
    if num_inds > nd {
        return invalid_argument("Bigarray.slice: too many indices");
    }
    let inds: Vec<i64> = (0..num_inds).map(|i| rt.heap.field(a[1], i).int()).collect();
    let (index, sub_dims): (Vec<i64>, &[usize]) = if b.flags & FORTRAN_LAYOUT == 0 {
        let mut index = inds;
        index.resize(nd, 0);
        (index, &b.dims[num_inds..])
    } else {
        let mut index = vec![1; nd - num_inds];
        index.extend(inds);
        (index, &b.dims[..nd - num_inds])
    };
    let offset = b.offset(&index)?;
    let sub_dims = sub_dims.to_vec();
    Ok(alloc_sub(&mut rt.heap, a[0], b.flags, &sub_dims, offset * element_size(b.kind())))
}

/// caml_ba_reshape: the same elements, other dimensions.
fn ba_reshape(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let b = Ba::of_value(&rt.heap, a[0]);
    let num_dims = rt.heap.wosize(a[1]);
    if num_dims > MAX_NUM_DIMS {
        return invalid_argument("Bigarray.reshape: bad number of dimensions");
    }
    let mut dims = Vec::new();
    let mut num_elts: usize = 1;
    for i in 0..num_dims {
        let d = rt.heap.field(a[1], i).int();
        if d < 0 {
            return invalid_argument("Bigarray.reshape: negative dimension");
        }
        match num_elts.checked_mul(d as usize) {
            Some(n) => num_elts = n,
            None => return invalid_argument("Bigarray.reshape: size mismatch"),
        }
        dims.push(d as usize);
    }
    if num_elts != b.num_elts() {
        return invalid_argument("Bigarray.reshape: size mismatch");
    }
    Ok(alloc_sub(&mut rt.heap, a[0], b.flags, &dims, 0))
}

/// caml_ba_change_layout: the same elements, the dimensions reversed, if
/// the layout changes.
fn ba_change_layout(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let b = Ba::of_value(&rt.heap, a[0]);
    let layout = (a[1].int() as u64) << 8;
    if layout == b.flags & FORTRAN_LAYOUT {
        return Ok(a[0]);
    }
    let dims: Vec<usize> = b.dims.iter().rev().copied().collect();
    Ok(alloc_sub(&mut rt.heap, a[0], (b.flags & KIND_MASK) | layout, &dims, 0))
}

/// caml_lxm_next (prng.c): the next number of a Random state, the L64X128
/// generator of the LXM family; the state: a, s, x0, x1.
fn lxm_next(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    const M: u64 = 0xd1342543de82ef95;
    let st = data(&rt.heap, a[0]);
    let w = |i: usize| u64::from_le_bytes(st[8 * i..8 * i + 8].try_into().unwrap());
    let (sa, s, mut q0, mut q1) = (w(0), w(1), w(2), w(3));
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
    st[8..16].copy_from_slice(&s.to_le_bytes());
    st[16..24].copy_from_slice(&q0.to_le_bytes());
    st[24..32].copy_from_slice(&q1.to_le_bytes());
    Ok(rt.heap.copy_int64(z as i64))
}

pub const PRIMITIVES: &[(&str, Prim)] = &[
    ("caml_ba_create", ba_create),
    ("caml_ba_get_1", |rt, a| get_n(rt, a[0], &a[1..2])),
    ("caml_ba_get_2", |rt, a| get_n(rt, a[0], &a[1..3])),
    ("caml_ba_get_3", |rt, a| get_n(rt, a[0], &a[1..4])),
    ("caml_ba_get_generic", |rt, a| {
        let index: Vec<Value> = (0..rt.heap.wosize(a[1])).map(|i| rt.heap.field(a[1], i)).collect();
        get_n(rt, a[0], &index)
    }),
    ("caml_ba_set_1", |rt, a| set_n(rt, a[0], &a[1..2], a[2])),
    ("caml_ba_set_2", |rt, a| set_n(rt, a[0], &a[1..3], a[3])),
    ("caml_ba_set_3", |rt, a| set_n(rt, a[0], &a[1..4], a[4])),
    ("caml_ba_set_generic", |rt, a| {
        let index: Vec<Value> = (0..rt.heap.wosize(a[1])).map(|i| rt.heap.field(a[1], i)).collect();
        set_n(rt, a[0], &index, a[2])
    }),
    ("caml_ba_uint8_get16", |rt, a| Ok(Value::of_int(uint8_get(rt, a[0], a[1], 2)? as i64))),
    ("caml_ba_uint8_get32", |rt, a| {
        let w = uint8_get(rt, a[0], a[1], 4)? as i32;
        Ok(rt.heap.copy_int32(w))
    }),
    ("caml_ba_uint8_get64", |rt, a| {
        let w = uint8_get(rt, a[0], a[1], 8)? as i64;
        Ok(rt.heap.copy_int64(w))
    }),
    ("caml_ba_uint8_set16", |rt, a| uint8_set(rt, a[0], a[1], 2, a[2].int() as u64)),
    ("caml_ba_uint8_set32", |rt, a| {
        let w = rt.heap.int32_val(a[2]) as u32 as u64;
        uint8_set(rt, a[0], a[1], 4, w)
    }),
    ("caml_ba_uint8_set64", |rt, a| {
        let w = rt.heap.int64_val(a[2]) as u64;
        uint8_set(rt, a[0], a[1], 8, w)
    }),
    ("caml_ba_num_dims", |rt, a| Ok(Value::of_int(Ba::of_value(&rt.heap, a[0]).dims.len() as i64))),
    ("caml_ba_dim", |rt, a| dim(rt, a[0], a[1].int() as usize)),
    ("caml_ba_dim_1", |rt, a| dim(rt, a[0], 0)),
    ("caml_ba_dim_2", |rt, a| dim(rt, a[0], 1)),
    ("caml_ba_dim_3", |rt, a| dim(rt, a[0], 2)),
    ("caml_ba_kind", |rt, a| Ok(Value::of_int(Ba::of_value(&rt.heap, a[0]).kind() as i64))),
    ("caml_ba_layout", |rt, a| Ok(Value::of_int((Ba::of_value(&rt.heap, a[0]).flags >> 8 & 1) as i64))),
    ("caml_ba_blit", ba_blit),
    ("caml_ba_fill", ba_fill),
    ("caml_ba_sub", ba_sub),
    ("caml_ba_slice", ba_slice),
    ("caml_ba_reshape", ba_reshape),
    ("caml_ba_change_layout", ba_change_layout),
    ("caml_lxm_next", lxm_next),
];
