//! The primitives of the parts of the runtime that the interpreter does not have,
//! or needs no more of than this: the garbage collector (there is none),
//! domains (there is one), backtraces (none are recorded), memprof,
//! runtime events, named values, zstd.

use crate::runtime::fail::Res;
use crate::runtime::mlvalues::Value;
use crate::runtime::{Prim, Runtime};

fn falsity(_: &mut Runtime, _: &[Value]) -> Res<Value> {
    Ok(Value::FALSE)
}

fn empty_array(rt: &mut Runtime, _: &[Value]) -> Res<Value> {
    Ok(rt.heap.atom(0))
}

/// A tuple of boxed floats then integers (Gc.stat and the like).
/// The words allocated so far: the size of the heap.
fn minor_words(rt: &Runtime) -> f64 {
    (rt.heap.size() / 8) as f64
}

const GC: &[(&str, Prim)] = &[
    ("caml_gc_quick_stat", |rt, _| {
        // (a record by name, see Runtime::descriptor, with the labels of
        // Gc.stat in all the supported versions: fields are read by label)
        let w = minor_words(rt);
        let floats = [("minor_words", w), ("promoted_words", 0.0), ("major_words", 0.0)];
        let ints = [
            "minor_collections",
            "major_collections",
            "heap_words",
            "heap_chunks",
            "live_words",
            "live_blocks",
            "free_words",
            "free_blocks",
            "largest_free",
            "fragments",
            "compactions",
            "top_heap_words",
            "stack_size",
            "forced_major_collections",
            "live_stacks_words",
        ];
        let mut fields: Vec<(&[u8], Value)> = Vec::new();
        for (l, d) in floats {
            fields.push((l.as_bytes(), rt.box_double(d)));
        }
        for l in ints {
            fields.push((l.as_bytes(), Value::of_int(0)));
        }
        Ok(rt.record(&fields))
    }),
    ("caml_memprof_is_sampling", falsity),
    ("caml_runtime_hashtbl_is_randomized", |rt, _| Ok(Value::of_bool(rt.hashtbl_randomized))),
];

const DOMAIN: &[(&str, Prim)] = &[
    ("caml_recommended_domain_count", |_, _| Ok(Value::of_int(1))),
    ("caml_domain_dls_get", |rt, _| Ok(rt.dls_root)),
    ("caml_domain_dls_set", |rt, a| {
        rt.dls_root = a[0];
        Ok(Value::UNIT)
    }),
    ("caml_domain_dls_compare_and_set", |rt, a| {
        if rt.dls_root == a[0] {
            rt.dls_root = a[1];
            Ok(Value::TRUE)
        } else {
            Ok(Value::FALSE)
        }
    }),
];

const BACKTRACE: &[(&str, Prim)] = &[
    ("caml_get_exception_raw_backtrace", empty_array),
    ("caml_convert_raw_backtrace", empty_array),
    ("caml_get_current_callstack", empty_array),
    ("caml_get_continuation_callstack", empty_array),
    // (no debugging information: 0, as caml_debug_info_status)
    ("caml_ml_debug_info_status", |_, _| Ok(Value::of_int(0))),
];

const EVENTS: &[(&str, Prim)] = &[("caml_ml_runtime_events_are_active", falsity)];

const MISC: &[(&str, Prim)] = &[
    ("caml_register_named_value", |rt, a| {
        let name = rt.bytes_of(a[0]);
        rt.named_values.insert(name, a[1]);
        Ok(Value::UNIT)
    }),
    // (no zstd: compressed marshalling is unavailable)
    ("caml_zstd_initialize", falsity),
];

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[GC, DOMAIN, BACKTRACE, EVENTS, MISC];
