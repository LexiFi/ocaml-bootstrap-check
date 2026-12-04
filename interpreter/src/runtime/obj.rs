//! Obj and lazy values (runtime/obj.c).

use crate::runtime::fail::{Res, invalid_argument};
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::{Value, closinfo, tag};

/// obj_tag: the tag of a block, 1000 for an integer.
pub fn obj_tag(rt: &Runtime, v: Value) -> i64 {
    if v.is_int() { 1000 } else { rt.heap.tag(v) as i64 }
}

/// caml_obj_block(tag, size)
fn obj_block(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (t, sz) = (a[0].int(), a[1].int() as usize);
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

fn lazy_update_tag(rt: &mut Runtime, v: Value, old: u8, new: u8) -> bool {
    if v.is_block() && rt.heap.tag(v) == old {
        rt.heap.set_tag(v, new);
        true
    } else {
        false
    }
}

const OBJ: &[(&str, Prim)] = &[
    ("caml_obj_tag", |rt, a| Ok(Value::of_int(obj_tag(rt, a[0])))),
    ("caml_obj_block", obj_block),
    // (for the tests)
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
];

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[OBJ];
