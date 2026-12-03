//! Obj, lazy values and objects (runtime/obj.c), atomic references
//! (memory.c), weak arrays and ephemerons (weak.c).
//!
//! Nothing is collected, so a weak pointer is never erased: weak arrays and
//! ephemerons hold their keys and data as ordinary fields. An empty one
//! holds Value(0), which no value is (caml_ephe_none).

use std::collections::HashSet;

use crate::runtime::fail::{Res, invalid_argument};
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::{Value, closinfo, tag};

fn int(v: Value) -> i64 {
    v.int()
}

/// obj_tag: the tag of a block, 1000 for an integer.
pub fn obj_tag(rt: &Runtime, v: Value) -> i64 {
    if v.is_int() { 1000 } else { rt.heap.tag(v) as i64 }
}

/// caml_obj_block(tag, size)
fn obj_block(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (t, sz) = (int(a[0]), int(a[1]) as usize);
    let t = t as u8;
    match t {
        tag::CLOSURE => {
            if sz < 2 {
                return invalid_argument("Obj.new_block");
            }
            let v = rt.heap.alloc(sz, t);
            rt.heap.set_raw_field(v, 1, closinfo::make(0, 2));
            Ok(v)
        }
        tag::STRING => {
            if sz == 0 {
                return invalid_argument("Obj.new_block");
            }
            // (alloc fills the block with zeros: the last byte too)
            Ok(rt.heap.alloc(sz, t))
        }
        tag::CUSTOM => invalid_argument("Obj.new_block"),
        _ => Ok(rt.heap.alloc(sz, t)),
    }
}

/// caml_obj_with_tag(tag, v): a copy of v with this tag.
fn obj_with_tag(rt: &mut Runtime, t: u8, v: Value) -> Value {
    let sz = rt.heap.wosize(v);
    if sz == 0 {
        return rt.heap.atom(t);
    }
    let res = rt.heap.alloc(sz, t);
    rt.heap.blit_fields(v, 0, res, 0, sz);
    res
}

fn lazy_update_tag(rt: &mut Runtime, v: Value, old: u8, new: u8) -> bool {
    if v.is_block() && rt.heap.tag(v) == old {
        rt.heap.set_tag(v, new);
        true
    } else {
        false
    }
}

/// caml_get_public_method(obj, tag): a binary search in the methods of
/// obj, sorted by tag: (number of methods, _, method, tag, method, tag...)
fn get_public_method(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (obj, t) = (a[0], a[1].0 as i64);
    let meths = rt.heap.field(obj, 0);
    let field = |i: i64| rt.heap.field(meths, i as usize).0 as i64;
    let (mut li, mut hi) = (3, field(0));
    while li < hi {
        let mi = ((li + hi) >> 1) | 1;
        if t < field(mi) {
            hi = mi - 2;
        } else {
            li = mi;
        }
    }
    // (0, not a value, if the tag is not there)
    Ok(if t == field(li) { rt.heap.field(meths, li as usize - 1) } else { Value(0) })
}

/// caml_obj_reachable_words: the words of the blocks reachable from v,
/// headers included.
fn reachable_words(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let mut seen = HashSet::new();
    let mut stack = vec![a[0]];
    let mut words = 0;
    while let Some(mut v) = stack.pop() {
        if v.is_int() || rt.heap.wosize(v) == 0 {
            continue;
        }
        if rt.heap.tag(v) == tag::INFIX {
            v = Value(v.0 - 8 * rt.heap.wosize(v) as u64);
        }
        if !seen.insert(v) {
            continue;
        }
        let sz = rt.heap.wosize(v);
        words += sz as i64 + 1;
        let t = rt.heap.tag(v);
        if t < tag::NO_SCAN {
            let start = if t == tag::CLOSURE { closinfo::start_env(rt.heap.raw_field(v, 1)) as usize } else { 0 };
            for i in start..sz {
                stack.push(rt.heap.field(v, i));
            }
        }
    }
    Ok(Value::of_int(words))
}

// -- Weak arrays and ephemerons -------------------------------------------------------

const NONE: Value = Value(0);
const EPHE_DATA: usize = 1;
const EPHE_FIRST_KEY: usize = 2;

fn ephe_create(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let size = int(a[0]).wrapping_add(2);
    if size < EPHE_FIRST_KEY as i64 || size as u64 > crate::runtime::mlvalues::header::MAX_WOSIZE {
        return invalid_argument("Weak.create");
    }
    let e = rt.heap.alloc(size as usize, tag::ABSTRACT);
    for i in 0..size as usize {
        rt.heap.set_field(e, i, if i == 0 { Value::UNIT } else { NONE });
    }
    Ok(e)
}

/// The offset of key n, if in e.
fn key(rt: &Runtime, e: Value, n: Value, what: &str) -> Res<usize> {
    let offset = int(n).wrapping_add(EPHE_FIRST_KEY as i64);
    if offset < EPHE_FIRST_KEY as i64 || offset as u64 >= rt.heap.wosize(e) as u64 {
        return invalid_argument(what);
    }
    Ok(offset as usize)
}

/// The field, as an option.
fn get_field(rt: &mut Runtime, e: Value, offset: usize, copy: bool) -> Value {
    let v = rt.heap.field(e, offset);
    if v == NONE {
        return Value::of_int(0);
    }
    let v = if copy { copy_value(rt, v) } else { v };
    rt.some(v)
}

/// The shallow copy of v that ephe_get_field_copy makes: not of integers
/// nor custom blocks; an infix pointer is copied as its closure.
fn copy_value(rt: &mut Runtime, v: Value) -> Value {
    if v.is_int() || rt.heap.tag(v) == tag::CUSTOM {
        return v;
    }
    let (closure, offset) =
        if rt.heap.tag(v) == tag::INFIX { (Value(v.0 - 8 * rt.heap.wosize(v) as u64), 8 * rt.heap.wosize(v) as u64) } else { (v, 0) };
    let t = rt.heap.tag(closure);
    let copy = obj_with_tag(rt, t, closure);
    Value(copy.0 + offset)
}

fn ephe_blit_key(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (es, ed) = (a[0], a[2]);
    let os = int(a[1]).wrapping_add(EPHE_FIRST_KEY as i64);
    let od = int(a[3]).wrapping_add(EPHE_FIRST_KEY as i64);
    let len = int(a[4]);
    let fits = |o: i64, e: Value| o >= EPHE_FIRST_KEY as i64 && (o as u64).wrapping_add(len as u64) <= rt.heap.wosize(e) as u64;
    if !fits(os, es) || !fits(od, ed) {
        return invalid_argument("Weak.blit");
    }
    if len > 0 {
        rt.heap.blit_fields(es, os as usize, ed, od as usize, len as usize);
    }
    Ok(Value::UNIT)
}

const WEAK: &[(&str, Prim)] = &[
    ("caml_ephe_create", ephe_create),
    ("caml_weak_create", ephe_create),
    ("caml_ephe_set_key", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.set")?;
        rt.heap.set_field(a[0], o, a[2]);
        Ok(Value::UNIT)
    }),
    ("caml_ephe_unset_key", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.set")?;
        rt.heap.set_field(a[0], o, NONE);
        Ok(Value::UNIT)
    }),
    ("caml_weak_set", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.set")?;
        let v = if a[2].is_block() { rt.heap.field(a[2], 0) } else { NONE };
        rt.heap.set_field(a[0], o, v);
        Ok(Value::UNIT)
    }),
    ("caml_ephe_set_data", |rt, a| {
        rt.heap.set_field(a[0], EPHE_DATA, a[1]);
        Ok(Value::UNIT)
    }),
    ("caml_ephe_unset_data", |rt, a| {
        rt.heap.set_field(a[0], EPHE_DATA, NONE);
        Ok(Value::UNIT)
    }),
    ("caml_ephe_get_key", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.get")?;
        Ok(get_field(rt, a[0], o, false))
    }),
    ("caml_weak_get", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.get")?;
        Ok(get_field(rt, a[0], o, false))
    }),
    ("caml_ephe_get_key_copy", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.get")?;
        Ok(get_field(rt, a[0], o, true))
    }),
    ("caml_weak_get_copy", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.get")?;
        Ok(get_field(rt, a[0], o, true))
    }),
    ("caml_ephe_get_data", |rt, a| Ok(get_field(rt, a[0], EPHE_DATA, false))),
    ("caml_ephe_get_data_copy", |rt, a| Ok(get_field(rt, a[0], EPHE_DATA, true))),
    ("caml_ephe_check_key", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.check")?;
        Ok(Value::of_bool(rt.heap.field(a[0], o) != NONE))
    }),
    ("caml_weak_check", |rt, a| {
        let o = key(rt, a[0], a[1], "Weak.check")?;
        Ok(Value::of_bool(rt.heap.field(a[0], o) != NONE))
    }),
    ("caml_ephe_check_data", |rt, a| Ok(Value::of_bool(rt.heap.field(a[0], EPHE_DATA) != NONE))),
    ("caml_ephe_blit_key", ephe_blit_key),
    ("caml_weak_blit", ephe_blit_key),
    ("caml_ephe_blit_data", |rt, a| {
        let v = rt.heap.field(a[0], EPHE_DATA);
        rt.heap.set_field(a[1], EPHE_DATA, v);
        Ok(Value::UNIT)
    }),
];

// -- Atomic references: one domain, so plain accesses --------------------------------

const ATOMIC: &[(&str, Prim)] = &[
    ("caml_atomic_make_contended", |rt, a| {
        // (a cache line: 8 words)
        let v = rt.heap.alloc(8, 0);
        rt.heap.set_field(v, 0, a[0]);
        Ok(v)
    }),
    ("caml_atomic_load", |rt, a| Ok(rt.heap.field(a[0], 0))),
    ("caml_atomic_load_field", |rt, a| Ok(rt.heap.field(a[0], int(a[1]) as usize))),
    ("caml_atomic_exchange", |rt, a| {
        let old = rt.heap.field(a[0], 0);
        rt.heap.set_field(a[0], 0, a[1]);
        Ok(old)
    }),
    ("caml_atomic_exchange_field", |rt, a| {
        let i = int(a[1]) as usize;
        let old = rt.heap.field(a[0], i);
        rt.heap.set_field(a[0], i, a[2]);
        Ok(old)
    }),
    ("caml_atomic_cas", |rt, a| Ok(cas(rt, a[0], 0, a[1], a[2]))),
    ("caml_atomic_cas_field", |rt, a| Ok(cas(rt, a[0], int(a[1]) as usize, a[2], a[3]))),
    ("caml_obj_compare_and_swap", |rt, a| Ok(cas(rt, a[0], int(a[1]) as usize, a[2], a[3]))),
    ("caml_atomic_fetch_add", |rt, a| Ok(fetch_add(rt, a[0], 0, a[1]))),
    ("caml_atomic_fetch_add_field", |rt, a| Ok(fetch_add(rt, a[0], int(a[1]) as usize, a[2]))),
];

/// Compare and swap: physical equality.
fn cas(rt: &mut Runtime, obj: Value, field: usize, old: Value, new: Value) -> Value {
    if rt.heap.field(obj, field) == old {
        rt.heap.set_field(obj, field, new);
        Value::TRUE
    } else {
        Value::FALSE
    }
}

fn fetch_add(rt: &mut Runtime, obj: Value, field: usize, incr: Value) -> Value {
    let old = rt.heap.field(obj, field);
    rt.heap.set_field(obj, field, Value::of_int(old.int().wrapping_add(incr.int())));
    old
}

const OBJ: &[(&str, Prim)] = &[
    ("caml_obj_tag", |rt, a| Ok(Value::of_int(obj_tag(rt, a[0])))),
    // (a field's bits as a native integer)
    ("caml_obj_raw_field", |rt, a| {
        let w = rt.heap.raw_field(a[0], int(a[1]) as usize);
        Ok(rt.heap.copy_nativeint(w as i64))
    }),
    ("caml_obj_set_raw_field", |rt, a| {
        let w = rt.heap.nativeint_val(a[2]) as u64;
        rt.heap.set_raw_field(a[0], int(a[1]) as usize, w);
        Ok(Value::UNIT)
    }),
    ("caml_obj_block", obj_block),
    ("caml_obj_with_tag", |rt, a| Ok(obj_with_tag(rt, int(a[0]) as u8, a[1]))),
    ("caml_obj_dup", |rt, a| {
        let t = rt.heap.tag(a[0]);
        Ok(obj_with_tag(rt, t, a[0]))
    }),
    ("caml_obj_add_offset", |rt, a| {
        let offset = rt.heap.int32_val(a[1]) as u32 as u64;
        Ok(Value(a[0].0.wrapping_add(offset)))
    }),
    // (all blocks are in the major heap, as far as Obj.is_shared knows)
    ("caml_obj_is_shared", |_, _| Ok(Value::TRUE)),
    ("caml_obj_reachable_words", reachable_words),
    ("caml_int_as_pointer", |_, a| Ok(Value(a[0].0.wrapping_sub(1)))),
    ("caml_lazy_make_forward", |rt, a| Ok(rt.block(tag::FORWARD, &[a[0]]))),
    ("caml_lazy_reset_to_lazy", |rt, a| {
        lazy_update_tag(rt, a[0], tag::FORCING, tag::LAZY);
        Ok(Value::UNIT)
    }),
    ("caml_lazy_update_to_forward", |rt, a| {
        lazy_update_tag(rt, a[0], tag::FORCING, tag::FORWARD);
        Ok(Value::UNIT)
    }),
    ("caml_lazy_update_to_forcing", |rt, a| {
        Ok(Value::of_int(if lazy_update_tag(rt, a[0], tag::LAZY, tag::FORCING) { 0 } else { 1 }))
    }),
    ("caml_lazy_read_result", |rt, a| {
        Ok(if obj_tag(rt, a[0]) == tag::FORWARD as i64 { rt.heap.field(a[0], 0) } else { a[0] })
    }),
    ("caml_get_public_method", get_public_method),
    ("caml_fresh_oo_id", |rt, _| Ok(Value::of_int(rt.heap.fresh_oo_id()))),
    ("caml_set_oo_id", |rt, a| {
        let id = rt.heap.fresh_oo_id();
        rt.heap.set_field(a[0], 1, Value::of_int(id));
        Ok(a[0])
    }),
];

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[OBJ, ATOMIC, WEAK];
