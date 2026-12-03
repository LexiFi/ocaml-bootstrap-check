//! Arrays: a port of runtime/array.c. An array of floats is flat: a
//! block of tag Double_array_tag, a float in each field (FLAT_FLOAT_ARRAY);
//! the empty array is the atom of tag 0, whatever its type. The "uniform"
//! primitives are those on arrays known not to be float arrays.

use crate::runtime::fail::{Res, bound_error, invalid_argument};
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::{Value, header, tag};

fn int(v: Value) -> i64 {
    v.int()
}

/// The index i in the array a, if it is in a.
fn index(rt: &Runtime, a: Value, i: Value) -> Res<usize> {
    let i = int(i);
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

/// The unsafe accesses: the index is not checked by OCaml, but it is here
/// (by the heap's bounds, then by the debug assertions).
fn unsafe_get(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let i = int(a[1]) as usize;
    if rt.is_float_array(a[0]) {
        let d = rt.heap.double_field(a[0], i);
        Ok(rt.box_double(d))
    } else {
        Ok(rt.heap.field(a[0], i))
    }
}

fn unsafe_set(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let i = int(a[1]) as usize;
    if rt.is_float_array(a[0]) {
        let d = rt.double(a[2]);
        rt.heap.set_double_field(a[0], i, d);
    } else {
        rt.heap.set_field(a[0], i, a[2]);
    }
    Ok(Value::UNIT)
}

/// caml_floatarray_create: of len floats (0.0 here, unspecified in C).
fn floatarray_create(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let n = size(int(a[0]), "Float.Array.create")?;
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
    let n = size(int(a[0]), "Array.make")?;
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
        floatarray_make(rt, int(a[0]), d)
    } else {
        uniform_array_make(rt, a)
    }
}

/// caml_array_of_uniform_array (caml_make_array): the flat float array of
/// an array of boxed floats, the array itself otherwise.
fn array_of_uniform_array(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let init = a[0];
    let n = rt.heap.wosize(init);
    if n == 0 {
        return Ok(init);
    }
    let v = rt.heap.field(init, 0);
    if v.is_int() || rt.heap.tag(v) != tag::DOUBLE {
        return Ok(init);
    }
    let res = rt.heap.alloc(n, tag::DOUBLE_ARRAY);
    for i in 0..n {
        let d = rt.heap.double(rt.heap.field(init, i));
        rt.heap.set_double_field(res, i, d);
    }
    Ok(res)
}

/// caml_array_blit(a1, ofs1, a2, ofs2, n), and the float and uniform ones:
/// the same copy of words (memmove), as the heap is not collected.
fn array_blit(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let n = int(a[4]) as usize;
    if n > 0 {
        rt.heap.blit_fields(a[0], int(a[1]) as usize, a[2], int(a[3]) as usize, n);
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
    gather(rt, &[(a[0], int(a[1]) as usize, int(a[2]) as usize)], float)
}

fn append(rt: &mut Runtime, a: &[Value], float: Option<bool>) -> Res<Value> {
    let (l1, l2) = (rt.heap.wosize(a[0]), rt.heap.wosize(a[1]));
    gather(rt, &[(a[0], 0, l1), (a[1], 0, l2)], float)
}

fn concat(rt: &mut Runtime, a: &[Value], float: Option<bool>) -> Res<Value> {
    let arrays = rt.list_elements(a[0]);
    let slices: Vec<_> = arrays.iter().map(|&x| (x, 0, rt.heap.wosize(x))).collect();
    gather(rt, &slices, float)
}

/// caml_array_fill(array, ofs, len, val)
fn array_fill(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    if rt.is_float_array(a[0]) { floatarray_fill(rt, a) } else { uniform_array_fill(rt, a) }
}

fn floatarray_fill(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (ofs, len) = (int(a[1]) as usize, int(a[2]) as usize);
    let d = rt.double(a[3]);
    for i in ofs..ofs + len {
        rt.heap.set_double_field(a[0], i, d);
    }
    Ok(Value::UNIT)
}

fn uniform_array_fill(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (ofs, len) = (int(a[1]) as usize, int(a[2]) as usize);
    for i in ofs..ofs + len {
        rt.heap.set_field(a[0], i, a[3]);
    }
    Ok(Value::UNIT)
}

// -- let rec (obj.c) ------------------------------------------------------------------

/// caml_alloc_dummy(size): a block to fill later with caml_update_dummy.
fn alloc_dummy(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    Ok(rt.heap.alloc(int(a[0]) as usize, 0))
}

/// caml_update_dummy(dummy, newval): dummy becomes a copy of newval.
fn update_dummy(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (dummy, newval) = (a[0], a[1]);
    if rt.heap.wosize(dummy) == 0 {
        // An atom: so is newval
        return Ok(Value::UNIT);
    }
    let t = rt.heap.tag(newval);
    rt.heap.set_tag(dummy, t);
    let n = rt.heap.wosize(newval);
    rt.heap.blit_fields(newval, 0, dummy, 0, n);
    Ok(Value::UNIT)
}

/// caml_update_dummy_lazy(dummy, newval)
fn update_dummy_lazy(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let t = if a[1].is_int() { 1000 } else { rt.heap.tag(a[1]) as i64 };
    if t == tag::LAZY as i64 || t == tag::FORCING as i64 || t == tag::FORWARD as i64 {
        update_dummy(rt, a)
    } else {
        // A forward block that was short-circuited
        rt.heap.set_field(a[0], 0, a[1]);
        rt.heap.set_tag(a[0], tag::FORWARD);
        Ok(Value::UNIT)
    }
}

pub const PRIMITIVES: &[(&str, Prim)] = &[
    ("caml_array_get_addr", get_addr),
    ("caml_floatarray_get", floatarray_get),
    ("caml_array_get", array_get),
    ("caml_array_set_addr", set_addr),
    ("caml_floatarray_set", floatarray_set),
    ("caml_array_set", array_set),
    ("caml_floatarray_unsafe_get", unsafe_get),
    ("caml_array_unsafe_get", unsafe_get),
    ("caml_floatarray_unsafe_set", unsafe_set),
    ("caml_array_unsafe_set", unsafe_set),
    ("caml_floatarray_create", floatarray_create),
    ("caml_array_create_float", floatarray_create),
    ("caml_make_float_vect", floatarray_create),
    ("caml_floatarray_make", |rt, a| {
        let d = rt.double(a[1]);
        floatarray_make(rt, int(a[0]), d)
    }),
    ("caml_floatarray_make_unboxed", |rt, a| {
        let d = rt.double(a[1]);
        floatarray_make(rt, int(a[0]), d)
    }),
    ("caml_uniform_array_make", uniform_array_make),
    ("caml_array_make", array_make),
    ("caml_make_vect", array_make),
    ("caml_array_of_uniform_array", array_of_uniform_array),
    ("caml_make_array", array_of_uniform_array),
    ("caml_floatarray_blit", array_blit),
    ("caml_uniform_array_blit", array_blit),
    ("caml_array_blit", array_blit),
    ("caml_floatarray_sub", |rt, a| sub(rt, a, Some(true))),
    ("caml_uniform_array_sub", |rt, a| sub(rt, a, Some(false))),
    ("caml_array_sub", |rt, a| sub(rt, a, None)),
    ("caml_floatarray_append", |rt, a| append(rt, a, Some(true))),
    ("caml_uniform_array_append", |rt, a| append(rt, a, Some(false))),
    ("caml_array_append", |rt, a| append(rt, a, None)),
    ("caml_floatarray_concat", |rt, a| concat(rt, a, Some(true))),
    ("caml_uniform_array_concat", |rt, a| concat(rt, a, Some(false))),
    ("caml_array_concat", |rt, a| concat(rt, a, None)),
    ("caml_floatarray_fill", floatarray_fill),
    // (the names of the unboxed versions: here the arguments are boxed)
    ("caml_floatarray_fill_unboxed", floatarray_fill),
    ("caml_uniform_array_fill", uniform_array_fill),
    ("caml_array_fill", array_fill),
    ("caml_alloc_dummy", alloc_dummy),
    ("caml_alloc_dummy_float", alloc_dummy),
    ("caml_alloc_dummy_lazy", |rt, _| Ok(rt.heap.alloc(1, 0))),
    ("caml_update_dummy", update_dummy),
    ("caml_update_dummy_lazy", update_dummy_lazy),
];
