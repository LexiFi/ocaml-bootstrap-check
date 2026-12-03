//! The primitives of the parts of the runtime that the interpreter does not have,
//! or needs no more of than this: the garbage collector (there is none),
//! domains and threads (there is one), backtraces (none are recorded),
//! memprof, runtime events, finalisers (never run), named values, the
//! bytecode toplevel and Dynlink (not supported), effects (not supported).

use crate::runtime::fail::{Res, bound_error, failwith, sys_error};
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::{Value, tag};

fn unit(_: &mut Runtime, _: &[Value]) -> Res<Value> {
    Ok(Value::UNIT)
}

fn falsity(_: &mut Runtime, _: &[Value]) -> Res<Value> {
    Ok(Value::FALSE)
}

fn zero(_: &mut Runtime, _: &[Value]) -> Res<Value> {
    Ok(Value::of_int(0))
}

fn empty_array(rt: &mut Runtime, _: &[Value]) -> Res<Value> {
    Ok(rt.heap.atom(0))
}

fn unsupported(what: &str) -> Res<Value> {
    failwith(format!("{what}: not supported by this interpreter"))
}

/// A tuple of boxed floats then integers (Gc.stat and the like).
fn floats_then_ints(rt: &mut Runtime, floats: &[f64], ints: usize) -> Value {
    let mut fields: Vec<Value> = floats.iter().map(|&d| rt.box_double(d)).collect();
    fields.extend(std::iter::repeat_n(Value::of_int(0), ints));
    rt.tuple(&fields)
}

/// The words allocated so far: the size of the heap.
fn minor_words(rt: &Runtime) -> f64 {
    (rt.heap.size() / 8) as f64
}

const GC: &[(&str, Prim)] = &[
    ("caml_gc_minor", unit),
    ("caml_gc_major", unit),
    ("caml_gc_full_major", unit),
    ("caml_gc_compaction", unit),
    ("caml_gc_major_slice", zero),
    ("caml_gc_set", unit),
    // (minor_heap_size, _, space_overhead, verbose, _, stack_limit, _, _,
    // custom_major_ratio, custom_minor_ratio, custom_minor_max_size: the
    // defaults)
    ("caml_gc_get", |rt, _| {
        let fields = [262144, 0, 120, 0, 0, 134217728, 0, 0, 44, 100, 70000].map(Value::of_int);
        Ok(rt.tuple(&fields))
    }),
    ("caml_gc_stat", |rt, _| {
        let w = minor_words(rt);
        Ok(floats_then_ints(rt, &[w, 0.0, 0.0], 15))
    }),
    ("caml_gc_quick_stat", |rt, _| {
        let w = minor_words(rt);
        Ok(floats_then_ints(rt, &[w, 0.0, 0.0], 15))
    }),
    ("caml_gc_counters", |rt, _| {
        let w = minor_words(rt);
        Ok(floats_then_ints(rt, &[w, 0.0, 0.0], 0))
    }),
    ("caml_gc_minor_words", |rt, _| {
        let w = minor_words(rt);
        Ok(rt.box_double(w))
    }),
    ("caml_get_minor_free", zero),
    ("caml_gc_tweak_get", |_, _| unsupported("Gc.Tweak")),
    ("caml_gc_tweak_set", |_, _| unsupported("Gc.Tweak")),
    ("caml_gc_tweak_list_active", |_, _| Ok(Value::of_int(0))),
    ("caml_final_register", unit),
    ("caml_final_register_called_without_value", unit),
    ("caml_final_release", unit),
    ("caml_memprof_start", unit),
    ("caml_memprof_stop", unit),
    ("caml_memprof_discard", unit),
    ("caml_memprof_is_sampling", falsity),
    ("caml_process_pending_actions_with_root", |_, a| Ok(a[0])),
    ("caml_ensure_stack_capacity", unit),
    // (Gc.ramp_up calls an OCaml function: the interpreter's to do; the
    // compiler does not use it)
    ("caml_runtime_hashtbl_randomize", |rt, _| {
        rt.hashtbl_randomized = true;
        Ok(Value::UNIT)
    }),
    ("caml_runtime_hashtbl_is_randomized", |rt, _| Ok(Value::of_bool(rt.hashtbl_randomized))),
    ("caml_ml_gc_ramp_down", unit),
];

/// A mutex: an abstract block, its field 1 if locked. (Error-checking, as
/// OCaml's: locking it twice is an error.)
const MUTEX: &[(&str, Prim)] = &[
    ("caml_ml_mutex_new", |rt, _| {
        let m = rt.heap.alloc(1, tag::ABSTRACT);
        Ok(m)
    }),
    ("caml_ml_mutex_lock", |rt, a| {
        if rt.heap.raw_field(a[0], 0) != 0 {
            return sys_error("Mutex.lock: Resource deadlock avoided");
        }
        rt.heap.set_raw_field(a[0], 0, 1);
        Ok(Value::UNIT)
    }),
    ("caml_ml_mutex_try_lock", |rt, a| {
        if rt.heap.raw_field(a[0], 0) != 0 {
            return Ok(Value::FALSE);
        }
        rt.heap.set_raw_field(a[0], 0, 1);
        Ok(Value::TRUE)
    }),
    ("caml_ml_mutex_unlock", |rt, a| {
        if rt.heap.raw_field(a[0], 0) == 0 {
            return sys_error("Mutex.unlock: Operation not permitted");
        }
        rt.heap.set_raw_field(a[0], 0, 0);
        Ok(Value::UNIT)
    }),
    ("caml_ml_condition_new", |rt, _| Ok(rt.heap.alloc(1, tag::ABSTRACT))),
    ("caml_ml_condition_signal", unit),
    ("caml_ml_condition_broadcast", unit),
    // (with one thread, a wait never ends)
    ("caml_ml_condition_wait", |_, _| unsupported("Condition.wait")),
];

const DOMAIN: &[(&str, Prim)] = &[
    ("caml_ml_domain_id", zero),
    ("caml_ml_domain_index", zero),
    ("caml_domain_count", |_, _| Ok(Value::of_int(1))),
    ("caml_recommended_domain_count", |_, _| Ok(Value::of_int(1))),
    ("caml_ml_domain_cpu_relax", unit),
    ("caml_domain_spawn", |_, _| unsupported("Domain.spawn")),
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
    ("caml_record_backtrace", |rt, a| {
        rt.record_backtrace = a[0] != Value::FALSE;
        Ok(Value::UNIT)
    }),
    ("caml_backtrace_status", |rt, _| Ok(Value::of_bool(rt.record_backtrace))),
    ("caml_get_exception_raw_backtrace", empty_array),
    ("caml_get_exception_backtrace", zero),
    ("caml_convert_raw_backtrace", empty_array),
    ("caml_raw_backtrace_length", zero),
    ("caml_raw_backtrace_slot", |_, _| bound_error()),
    ("caml_raw_backtrace_next_slot", zero),
    ("caml_convert_raw_backtrace_slot", |_, _| failwith("No debug information available")),
    ("caml_restore_raw_backtrace", unit),
    ("caml_get_current_callstack", empty_array),
    ("caml_get_continuation_callstack", empty_array),
    ("caml_ml_debug_info_status", zero),
];

const EVENTS: &[(&str, Prim)] = &[
    ("caml_ml_runtime_events_start", unit),
    ("caml_ml_runtime_events_pause", unit),
    ("caml_ml_runtime_events_resume", unit),
    ("caml_ml_runtime_events_are_active", falsity),
    ("caml_ml_runtime_events_path", zero),
    ("caml_runtime_events_user_register", |rt, a| Ok(rt.tuple(&[a[0], a[1], a[2]]))),
    ("caml_runtime_events_user_write", unit),
];

const MISC: &[(&str, Prim)] = &[
    ("caml_register_named_value", |rt, a| {
        let name = rt.bytes_of(a[0]);
        rt.named_values.insert(name, a[1]);
        Ok(Value::UNIT)
    }),
    ("caml_ml_enable_runtime_warnings", |rt, a| {
        rt.runtime_warnings = a[0] != Value::FALSE;
        Ok(Value::UNIT)
    }),
    ("caml_ml_runtime_warnings_enabled", |rt, _| Ok(Value::of_bool(rt.runtime_warnings))),
    ("caml_runtime_variant", |rt, _| Ok(rt.string(b""))),
    ("caml_runtime_parameters", |rt, _| Ok(rt.string(b""))),
    ("caml_reset_afl_instrumentation", unit),
    // (no zstd: compressed marshalling is unavailable)
    ("caml_zstd_initialize", falsity),
    ("caml_alloc_stack", |_, _| unsupported("Effects")),
    ("caml_continuation_use", |_, _| unsupported("Effects")),
    ("caml_continuation_use_noexc", |_, _| unsupported("Effects")),
    ("caml_continuation_use_and_update_handler_noexc", |_, _| unsupported("Effects")),
    ("caml_get_global_data", |_, _| unsupported("The bytecode toplevel")),
    ("caml_realloc_global", |_, _| unsupported("The bytecode toplevel")),
    ("caml_reify_bytecode", |_, _| unsupported("The bytecode toplevel")),
    ("caml_static_release_bytecode", |_, _| unsupported("The bytecode toplevel")),
    ("caml_invoke_traced_function", |_, _| unsupported("The bytecode toplevel")),
    ("caml_get_current_environment", |_, _| unsupported("The bytecode toplevel")),
    ("caml_dynlink_open_lib", |_, _| unsupported("Dynlink")),
    ("caml_dynlink_close_lib", |_, _| unsupported("Dynlink")),
    ("caml_dynlink_lookup_symbol", |_, _| unsupported("Dynlink")),
    ("caml_dynlink_add_primitive", |_, _| unsupported("Dynlink")),
    ("caml_dynlink_get_current_libs", |_, _| unsupported("Dynlink")),
    ("caml_dynlink_get_bytecode_sections", |_, _| unsupported("Dynlink")),
    ("caml_dynlink_parse_ld_conf", |_, _| unsupported("Dynlink")),
];

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[GC, MUTEX, DOMAIN, BACKTRACE, EVENTS, MISC];
