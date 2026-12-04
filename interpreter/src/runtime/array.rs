//! Arrays: a port of runtime/array.c. An array of floats is flat: a
//! block of tag Double_array_tag, a float in each field (FLAT_FLOAT_ARRAY);
//! the empty array is the atom of tag 0, whatever its type. The "uniform"
//! primitives are those on arrays known not to be float arrays.

use crate::runtime::fail::{Res, bound_error, invalid_argument};
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::{Value, header, tag};

/// The index i in the array a, if it is in a.
fn index(rt: &Runtime, a: Value, i: Value) -> Res<usize> {
    let i = i.int();
    if i < 0 || i as u64 >= rt.heap.wosize(a) as u64 { bound_error() } else { Ok(i as usize) }
}

/// A size for a new block, if not too large (Max_wosize).
fn size(n: i64, what: &str) -> Res<usize> {
    if n as u64 > header::MAX_WOSIZE { invalid_argument(what) } else { Ok(n as usize) }
}

fn get_addr(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let i = index(rt, a[0], a[1])?;
    Ok(rt.heap.field(a[0], i))
}

fn floatarray_get(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let i = index(rt, a[0], a[1])?;
    let d = rt.heap.double_field(a[0], i);
    Ok(rt.box_double(d))
}

fn array_get(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    if rt.is_float_array(a[0]) { floatarray_get(rt, a) } else { get_addr(rt, a) }
}

fn set_addr(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let i = index(rt, a[0], a[1])?;
    rt.heap.set_field(a[0], i, a[2]);
    Ok(Value::UNIT)
}

fn floatarray_set(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let i = index(rt, a[0], a[1])?;
    let d = rt.double(a[2]);
    rt.heap.set_double_field(a[0], i, d);
    Ok(Value::UNIT)
}

fn array_set(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    if rt.is_float_array(a[0]) { floatarray_set(rt, a) } else { set_addr(rt, a) }
}

/// caml_floatarray_create: of len floats (0.0 here, unspecified in C).
fn floatarray_create(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let n = size(a[0].int(), "Float.Array.create")?;
    Ok(rt.heap.alloc(n, if n == 0 { 0 } else { tag::DOUBLE_ARRAY }))
}

fn floatarray_make(rt: &mut Runtime, len: i64, init: f64) -> Res<Value> {
    let n = size(len, "Array.make")?;
    if n == 0 {
        return Ok(rt.heap.atom(0));
    }
    let v = rt.heap.alloc(n, tag::DOUBLE_ARRAY);
    for i in 0..n {
        rt.heap.set_double_field(v, i, init);
    }
    Ok(v)
}

fn uniform_array_make(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let n = size(a[0].int(), "Array.make")?;
    let v = rt.heap.alloc(n, 0);
    for i in 0..n {
        rt.heap.set_field(v, i, a[1]);
    }
    Ok(v)
}

/// caml_array_make (caml_make_vect): a float array if init is a float.
fn array_make(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    if a[1].is_block() && rt.heap.tag(a[1]) == tag::DOUBLE {
        let d = rt.double(a[1]);
        floatarray_make(rt, a[0].int(), d)
    } else {
        uniform_array_make(rt, a)
    }
}

/// caml_array_blit(a1, ofs1, a2, ofs2, n), and the float and uniform ones:
/// the same copy of words (memmove), as the heap is not collected.
fn array_blit(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let n = a[4].int() as usize;
    if n > 0 {
        rt.heap.blit_fields(a[0], a[1].int() as usize, a[2], a[3].int() as usize, n);
    }
    Ok(Value::UNIT)
}

/// caml_array_gather: the concatenation of these slices (array, offset,
/// length). `float`: Some(true) for floatarray_gather, Some(false) for
/// uniform_array_gather, None to decide by the first non-empty array.
fn gather(rt: &mut Runtime, slices: &[(Value, usize, usize)], float: Option<bool>) -> Res<Value> {
    let float = float.unwrap_or_else(|| {
        slices.iter().find(|&&(a, _, _)| rt.heap.wosize(a) > 0).is_some_and(|&(a, _, _)| rt.is_float_array(a))
    });
    let mut total: usize = 0;
    for &(_, _, len) in slices {
        total = total.checked_add(len).ok_or(crate::runtime::fail::Fail::InvalidArgument("Array.concat".into()))?;
    }
    if total == 0 {
        return Ok(rt.heap.atom(0));
    }
    let total = size(total as i64, "Array.concat")?;
    let res = rt.heap.alloc(total, if float { tag::DOUBLE_ARRAY } else { 0 });
    let mut pos = 0;
    for &(a, ofs, len) in slices {
        if len > 0 {
            rt.heap.blit_fields(a, ofs, res, pos, len);
        }
        pos += len;
    }
    Ok(res)
}

fn sub(rt: &mut Runtime, a: &[Value], float: Option<bool>) -> Res<Value> {
    gather(rt, &[(a[0], a[1].int() as usize, a[2].int() as usize)], float)
}

fn append(rt: &mut Runtime, a: &[Value], float: Option<bool>) -> Res<Value> {
    let (l1, l2) = (rt.heap.wosize(a[0]), rt.heap.wosize(a[1]));
    gather(rt, &[(a[0], 0, l1), (a[1], 0, l2)], float)
}

/// caml_array_fill(array, ofs, len, val)
fn array_fill(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    if rt.is_float_array(a[0]) { floatarray_fill(rt, a) } else { uniform_array_fill(rt, a) }
}

fn floatarray_fill(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (ofs, len) = (a[1].int() as usize, a[2].int() as usize);
    let d = rt.double(a[3]);
    for i in ofs..ofs + len {
        rt.heap.set_double_field(a[0], i, d);
    }
    Ok(Value::UNIT)
}

fn uniform_array_fill(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (ofs, len) = (a[1].int() as usize, a[2].int() as usize);
    for i in ofs..ofs + len {
        rt.heap.set_field(a[0], i, a[3]);
    }
    Ok(Value::UNIT)
}

// -- let rec (obj.c) ------------------------------------------------------------------

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[&[
    ("caml_array_get_addr", get_addr),
    ("caml_array_get", array_get),
    ("caml_array_set_addr", set_addr),
    ("caml_floatarray_set", floatarray_set),
    ("caml_array_set", array_set),
    ("caml_array_unsafe_get", array_get),
    ("caml_floatarray_unsafe_set", floatarray_set),
    ("caml_array_unsafe_set", array_set),
    ("caml_floatarray_create", floatarray_create),
    ("caml_array_create_float", floatarray_create),
    ("caml_make_float_vect", floatarray_create),
    ("caml_uniform_array_make", uniform_array_make),
    ("caml_array_make", array_make),
    ("caml_make_vect", array_make),
    ("caml_floatarray_blit", array_blit),
    ("caml_uniform_array_blit", array_blit),
    ("caml_array_blit", array_blit),
    ("caml_array_sub", |rt, a| sub(rt, a, None)),
    ("caml_array_append", |rt, a| append(rt, a, None)),
    ("caml_uniform_array_fill", uniform_array_fill),
    ("caml_array_fill", array_fill),
]];
