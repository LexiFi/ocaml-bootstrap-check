//! Strings and bytes: a port of runtime/str.c. (Bounds are checked by the
//! OCaml code that calls the blits and fills; here an out-of-bounds index
//! panics, where the C would write anywhere.)

use crate::runtime::fail::{Res, bound_error, invalid_argument};
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::{Value, header};

fn int(v: Value) -> i64 {
    v.int()
}

/// The index of `width` bytes at index i of s, if they are in s.
fn index(rt: &Runtime, s: Value, i: Value, width: usize) -> Res<usize> {
    let i = int(i);
    if i < 0 || i as u64 + width as u64 > rt.heap.string_length(s) as u64 {
        return bound_error();
    }
    Ok(i as usize)
}

/// The bytes at index i, little-endian (the architecture's order).
fn get(rt: &Runtime, s: Value, i: Value, width: usize) -> Res<u64> {
    let i = index(rt, s, i, width)?;
    let b = &rt.heap.bytes(s)[i..i + width];
    Ok(b.iter().rev().fold(0, |w, &b| (w << 8) | b as u64))
}

fn set(rt: &mut Runtime, s: Value, i: Value, width: usize, w: u64) -> Res<Value> {
    let i = index(rt, s, i, width)?;
    rt.heap.bytes_mut(s)[i..i + width].copy_from_slice(&w.to_le_bytes()[..width]);
    Ok(Value::UNIT)
}

/// caml_create_bytes: uninitialized in the C, zeros here.
fn create_bytes(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let size = int(a[0]) as u64;
    if size > 8 * header::MAX_WOSIZE - 1 {
        return invalid_argument("Bytes.create");
    }
    Ok(rt.heap.alloc_string(size as usize))
}

fn string_get(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    Ok(Value::of_int(get(rt, a[0], a[1], 1)? as i64))
}

fn bytes_set(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    set(rt, a[0], a[1], 1, int(a[2]) as u64)
}

fn get16(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    Ok(Value::of_int(get(rt, a[0], a[1], 2)? as i64))
}

fn get32(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let w = get(rt, a[0], a[1], 4)? as i32;
    Ok(rt.heap.copy_int32(w))
}

fn get64(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let w = get(rt, a[0], a[1], 8)? as i64;
    Ok(rt.heap.copy_int64(w))
}

/// caml_string_compare, as memcmp then the lengths.
fn compare(rt: &Runtime, s1: Value, s2: Value) -> std::cmp::Ordering {
    rt.heap.bytes(s1).cmp(rt.heap.bytes(s2))
}

fn string_compare(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    Ok(Value::of_int(compare(rt, a[0], a[1]) as i64))
}

/// A comparison of strings, as a boolean.
macro_rules! test {
    ($name:literal, $f:expr) => {
        ($name, |rt: &mut Runtime, a: &[Value]| {
            let f: fn(std::cmp::Ordering) -> bool = $f;
            Ok(Value::of_bool(f(compare(rt, a[0], a[1]))))
        })
    };
}

/// caml_blit_bytes(s1, ofs1, s2, ofs2, n)
fn blit_bytes(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let n = int(a[4]) as usize;
    rt.heap.blit_bytes(a[0], int(a[1]) as usize, a[2], int(a[3]) as usize, n);
    Ok(Value::UNIT)
}

/// caml_fill_bytes(s, offset, len, init)
fn fill_bytes(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (ofs, len) = (int(a[1]) as usize, int(a[2]) as usize);
    rt.heap.bytes_mut(a[0])[ofs..ofs + len].fill(int(a[3]) as u8);
    Ok(Value::UNIT)
}

pub const PRIMITIVES: &[(&str, Prim)] = &[
    ("caml_ml_string_length", |rt, a| Ok(Value::of_int(rt.heap.string_length(a[0]) as i64))),
    ("caml_ml_bytes_length", |rt, a| Ok(Value::of_int(rt.heap.string_length(a[0]) as i64))),
    ("caml_create_bytes", create_bytes),
    ("caml_create_string", create_bytes),
    ("caml_string_get", string_get),
    ("caml_bytes_get", string_get),
    ("caml_bytes_set", bytes_set),
    ("caml_string_set", bytes_set),
    ("caml_string_get16", get16),
    ("caml_bytes_get16", get16),
    ("caml_string_get32", get32),
    ("caml_bytes_get32", get32),
    ("caml_string_get64", get64),
    ("caml_bytes_get64", get64),
    ("caml_bytes_set16", |rt, a| set(rt, a[0], a[1], 2, int(a[2]) as u64)),
    ("caml_bytes_set32", |rt, a| {
        let w = rt.heap.int32_val(a[2]) as u32 as u64;
        set(rt, a[0], a[1], 4, w)
    }),
    ("caml_bytes_set64", |rt, a| {
        let w = rt.heap.int64_val(a[2]) as u64;
        set(rt, a[0], a[1], 8, w)
    }),
    ("caml_string_compare", string_compare),
    ("caml_bytes_compare", string_compare),
    test!("caml_string_equal", |o| o.is_eq()),
    test!("caml_bytes_equal", |o| o.is_eq()),
    test!("caml_string_notequal", |o| o.is_ne()),
    test!("caml_bytes_notequal", |o| o.is_ne()),
    test!("caml_string_lessthan", |o| o.is_lt()),
    test!("caml_bytes_lessthan", |o| o.is_lt()),
    test!("caml_string_lessequal", |o| o.is_le()),
    test!("caml_bytes_lessequal", |o| o.is_le()),
    test!("caml_string_greaterthan", |o| o.is_gt()),
    test!("caml_bytes_greaterthan", |o| o.is_gt()),
    test!("caml_string_greaterequal", |o| o.is_ge()),
    test!("caml_bytes_greaterequal", |o| o.is_ge()),
    ("caml_blit_bytes", blit_bytes),
    ("caml_blit_string", blit_bytes),
    ("caml_fill_bytes", fill_bytes),
    ("caml_fill_string", fill_bytes),
    // (the same block: the conversions are unsafe in the C as well)
    ("caml_string_of_bytes", |_, a| Ok(a[0])),
    ("caml_bytes_of_string", |_, a| Ok(a[0])),
];
