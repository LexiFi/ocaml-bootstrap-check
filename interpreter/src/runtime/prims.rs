//! The primitives on values and numbers: comparison and hashing
//! (compare.c, hash.c), marshalling to strings (extern.c, intern.c), the
//! boxed integers (ints.c) and floats (floats.c).

use crate::runtime::fail::{Fail, Res, failwith};
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::Value;
use crate::runtime::{compare, floats, hash, ints, intern, r#extern};

fn int(v: Value) -> i64 {
    v.int()
}

fn bool(b: bool) -> Res<Value> {
    Ok(Value::of_bool(b))
}

fn string(rt: &mut Runtime, s: &[u8]) -> Res<Value> {
    Ok(rt.string(s))
}

// -- Comparison, hashing ------------------------------------------------------------

fn cmp<T: PartialOrd>(a: T, b: T) -> Value {
    Value::of_int((a > b) as i64 - (a < b) as i64)
}

const COMPARE: &[(&str, Prim)] = &[
    ("caml_compare", |rt, a| Ok(Value::of_int(compare::compare(&rt.heap, a[0], a[1])?))),
    ("caml_equal", |rt, a| bool(compare::equal(&rt.heap, a[0], a[1])?)),
    ("caml_notequal", |rt, a| bool(compare::notequal(&rt.heap, a[0], a[1])?)),
    ("caml_lessthan", |rt, a| bool(compare::lessthan(&rt.heap, a[0], a[1])?)),
    ("caml_lessequal", |rt, a| bool(compare::lessequal(&rt.heap, a[0], a[1])?)),
    ("caml_greaterthan", |rt, a| bool(compare::greaterthan(&rt.heap, a[0], a[1])?)),
    ("caml_greaterequal", |rt, a| bool(compare::greaterequal(&rt.heap, a[0], a[1])?)),
    ("caml_int_compare", |_, a| Ok(cmp(int(a[0]), int(a[1])))),
    // (OCaml >= 5.6) on the 64 bits of the value, tagged (clz), or of the
    // integer, with the bit above it set (ctz) or shifted out (popcount)
    ("caml_int_clz", |_, a| Ok(Value::of_int(a[0].0.leading_zeros() as i64))),
    ("caml_int_ctz", |_, a| Ok(Value::of_int((int(a[0]) as u64 | 1 << 63).trailing_zeros() as i64))),
    ("caml_int_popcount", |_, a| Ok(Value::of_int(((int(a[0]) as u64) << 1).count_ones() as i64))),
    ("caml_hash", |rt, a| Ok(Value::of_int(hash::hash(&rt.heap, int(a[0]), int(a[1]), int(a[2]), a[3])))),
    ("caml_string_hash", |rt, a| Ok(Value::of_int(hash::string_hash(int(a[0]), rt.heap.bytes(a[1]))))),
];

// -- Marshalling to and from strings ----------------------------------------------

fn output_value_to_bytes(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let flags = r#extern::Flags::of_list(&rt.heap, a[1]);
    let s = r#extern::output_value_to_bytes(&rt.heap, a[0], flags)?;
    string(rt, &s)
}

/// caml_output_value_to_buffer(buf, ofs, len, v, flags)
fn output_value_to_buffer(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let (ofs, len) = (int(a[1]) as usize, int(a[2]) as usize);
    let flags = r#extern::Flags::of_list(&rt.heap, a[4]);
    let s = r#extern::output_value_to_bytes(&rt.heap, a[3], flags)?;
    if s.len() > len {
        return failwith("Marshal.to_buffer: buffer overflow");
    }
    rt.heap.bytes_mut(a[0])[ofs..ofs + s.len()].copy_from_slice(&s);
    Ok(Value::of_int(s.len() as i64))
}

fn input_value_from_bytes(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let s = rt.bytes_of(a[0]);
    intern::input_val_from_bytes(&mut rt.heap, &s, int(a[1]) as usize)
}

/// caml_marshal_data_size(buff, ofs): the size of the data after the 16
/// bytes that Marshal.header_size says the header has.
fn marshal_data_size(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let s = rt.heap.bytes(a[0]);
    let mut r = intern::Reader::new(s.get(int(a[1]) as usize..).unwrap_or(&[]));
    let h = intern::parse_header(&mut r, "Marshal.data_size").map_err(|e| match e {
        // (the C reads past the end without checking; the result is the
        // same as a bad object)
        Fail::Failure(m) if m.contains("truncated") => Fail::Failure("Marshal.data_size: bad object".into()),
        e => e,
    })?;
    let total = (h.header_len as u64).checked_add(h.data_len).filter(|&t| t <= (i64::MAX >> 1) as u64 + 20);
    match total {
        Some(t) => Ok(Value::of_int(t as i64 - 16)),
        None => failwith("Marshal.data_size: object too large to be read back on this platform"),
    }
}

const MARSHAL: &[(&str, Prim)] = &[
    ("caml_output_value_to_bytes", output_value_to_bytes),
    ("caml_output_value_to_string", output_value_to_bytes),
    ("caml_output_value_to_buffer", output_value_to_buffer),
    ("caml_input_value_from_bytes", input_value_from_bytes),
    ("caml_input_value_from_string", input_value_from_bytes),
    ("caml_marshal_data_size", marshal_data_size),
];

// -- Integers -------------------------------------------------------------------------

/// Division_by_zero on a zero divisor (min_int / -1 wraps, as the C makes
/// it).
fn divisor<T: Default + PartialEq>(d: T) -> Res<T> {
    if d == T::default() { Err(Fail::DivisionByZero) } else { Ok(d) }
}

const INTS: &[(&str, Prim)] = &[
    ("caml_format_int", |rt, a| {
        let s = ints::format_int(rt.heap.bytes(a[0]), int(a[1]))?;
        string(rt, &s)
    }),
    ("caml_int_of_string", |rt, a| Ok(Value::of_int(ints::int_of_string(rt.heap.bytes(a[0]))?))),
];

/// The primitives of Int32, Int64 and Nativeint: the same operations on
/// each, on custom blocks.
macro_rules! boxed_int {
    ($name:ident, $p:literal, $t:ty, $get:ident, $copy:ident, $of_float:path, $format:path, $of_string:path) => {
        const $name: &[(&str, Prim)] = &[
            (concat!($p, "_neg"), |rt, a| {
                let r = rt.heap.$get(a[0]).wrapping_neg();
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_add"), |rt, a| {
                let r = rt.heap.$get(a[0]).wrapping_add(rt.heap.$get(a[1]));
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_sub"), |rt, a| {
                let r = rt.heap.$get(a[0]).wrapping_sub(rt.heap.$get(a[1]));
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_mul"), |rt, a| {
                let r = rt.heap.$get(a[0]).wrapping_mul(rt.heap.$get(a[1]));
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_div"), |rt, a| {
                let r = rt.heap.$get(a[0]).wrapping_div(divisor(rt.heap.$get(a[1]))?);
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_mod"), |rt, a| {
                let r = rt.heap.$get(a[0]).wrapping_rem(divisor(rt.heap.$get(a[1]))?);
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_and"), |rt, a| {
                let r = rt.heap.$get(a[0]) & rt.heap.$get(a[1]);
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_or"), |rt, a| {
                let r = rt.heap.$get(a[0]) | rt.heap.$get(a[1]);
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_xor"), |rt, a| {
                let r = rt.heap.$get(a[0]) ^ rt.heap.$get(a[1]);
                Ok(rt.heap.$copy(r))
            }),
            // (the count masked, as x86-64's shifts do)
            (concat!($p, "_shift_left"), |rt, a| {
                let r = rt.heap.$get(a[0]).wrapping_shl(int(a[1]) as u32);
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_shift_right"), |rt, a| {
                let r = rt.heap.$get(a[0]).wrapping_shr(int(a[1]) as u32);
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_shift_right_unsigned"), |rt, a| {
                let r = (rt.heap.$get(a[0]) as <$t as Unsigned>::U).wrapping_shr(int(a[1]) as u32) as $t;
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_bswap"), |rt, a| {
                let r = rt.heap.$get(a[0]).swap_bytes();
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_of_int"), |rt, a| Ok(rt.heap.$copy(int(a[0]) as $t))),
            (concat!($p, "_to_int"), |rt, a| Ok(Value::of_int(rt.heap.$get(a[0]) as i64))),
            (concat!($p, "_of_float"), |rt, a| {
                let r = $of_float(rt.double(a[0])) as $t;
                Ok(rt.heap.$copy(r))
            }),
            (concat!($p, "_to_float"), |rt, a| {
                let d = rt.heap.$get(a[0]) as f64;
                Ok(rt.box_double(d))
            }),
            (concat!($p, "_compare"), |rt, a| Ok(cmp(rt.heap.$get(a[0]), rt.heap.$get(a[1])))),
            (concat!($p, "_format"), |rt, a| {
                let s = $format(rt.heap.bytes(a[0]), rt.heap.$get(a[1]))?;
                string(rt, &s)
            }),
            (concat!($p, "_of_string"), |rt, a| {
                let n = $of_string(rt.heap.bytes(a[0]))?;
                Ok(rt.heap.$copy(n))
            }),
        ];
    };
}

trait Unsigned {
    type U;
}
impl Unsigned for i32 {
    type U = u32;
}
impl Unsigned for i64 {
    type U = u64;
}

boxed_int!(
    INT32,
    "caml_int32",
    i32,
    int32_val,
    copy_int32,
    ints::int32_of_float,
    ints::int32_format,
    ints::int32_of_string
);
boxed_int!(
    INT64,
    "caml_int64",
    i64,
    int64_val,
    copy_int64,
    ints::int64_of_float,
    ints::int64_format,
    ints::int64_of_string
);
boxed_int!(
    NATIVEINT,
    "caml_nativeint",
    i64,
    nativeint_val,
    copy_nativeint,
    ints::int64_of_float,
    ints::nativeint_format,
    ints::nativeint_of_string
);

const INT_CONVERSIONS: &[(&str, Prim)] = &[
    ("caml_int32_bits_of_float", |rt, a| {
        let i = ints::int32_bits_of_float(rt.double(a[0]));
        Ok(rt.heap.copy_int32(i))
    }),
    ("caml_int32_float_of_bits", |rt, a| {
        let d = ints::int32_float_of_bits(rt.heap.int32_val(a[0]));
        Ok(rt.box_double(d))
    }),
    ("caml_int64_bits_of_float", |rt, a| {
        let i = rt.double(a[0]).to_bits() as i64;
        Ok(rt.heap.copy_int64(i))
    }),
    ("caml_int64_float_of_bits", |rt, a| {
        let d = f64::from_bits(rt.heap.int64_val(a[0]) as u64);
        Ok(rt.box_double(d))
    }),
    ("caml_int64_of_int32", |rt, a| {
        let i = rt.heap.int32_val(a[0]) as i64;
        Ok(rt.heap.copy_int64(i))
    }),
    ("caml_int64_to_int32", |rt, a| {
        let i = rt.heap.int64_val(a[0]) as i32;
        Ok(rt.heap.copy_int32(i))
    }),
    ("caml_int64_of_nativeint", |rt, a| {
        let i = rt.heap.nativeint_val(a[0]);
        Ok(rt.heap.copy_int64(i))
    }),
    ("caml_int64_to_nativeint", |rt, a| {
        let i = rt.heap.int64_val(a[0]);
        Ok(rt.heap.copy_nativeint(i))
    }),
    ("caml_nativeint_of_int32", |rt, a| {
        let i = rt.heap.int32_val(a[0]) as i64;
        Ok(rt.heap.copy_nativeint(i))
    }),
    ("caml_nativeint_to_int32", |rt, a| {
        let i = rt.heap.nativeint_val(a[0]) as i32;
        Ok(rt.heap.copy_int32(i))
    }),
    // (Bswap16: of an int, its low 16 bits)
    ("caml_bswap16", |_, a| {
        let x = int(a[0]);
        Ok(Value::of_int(((x & 0x00FF) << 8) | ((x & 0xFF00) >> 8)))
    }),
];

// -- Floats ---------------------------------------------------------------------------

/// A primitive from a float to a float.
macro_rules! float1 {
    ($name:literal, $f:expr) => {
        ($name, |rt: &mut Runtime, a: &[Value]| {
            let f: fn(f64) -> f64 = $f;
            let r = f(rt.double(a[0]));
            Ok(rt.box_double(r))
        })
    };
}

/// A primitive from two floats to a float.
macro_rules! float2 {
    ($name:literal, $f:expr) => {
        ($name, |rt: &mut Runtime, a: &[Value]| {
            let f: fn(f64, f64) -> f64 = $f;
            let r = f(rt.double(a[0]), rt.double(a[1]));
            Ok(rt.box_double(r))
        })
    };
}

/// A comparison of two floats.
macro_rules! float_test {
    ($name:literal, $f:expr) => {
        ($name, |rt: &mut Runtime, a: &[Value]| {
            let f: fn(f64, f64) -> bool = $f;
            Ok(Value::of_bool(f(rt.double(a[0]), rt.double(a[1]))))
        })
    };
}

const FLOATS: &[(&str, Prim)] = &[
    ("caml_format_float", |rt, a| {
        let s = floats::format_float(rt.heap.bytes(a[0]), rt.double(a[1]))?;
        string(rt, &s)
    }),
    ("caml_hexstring_of_float", |rt, a| {
        let s = floats::hexstring_of_float(rt.double(a[0]), int(a[1]), int(a[2]) as u8);
        string(rt, s.as_bytes())
    }),
    ("caml_float_of_string", |rt, a| {
        let d = floats::float_of_string(rt.heap.bytes(a[0]))?;
        Ok(rt.box_double(d))
    }),
    ("caml_float_of_int", |rt, a| Ok(rt.box_double(int(a[0]) as f64))),
    ("caml_int_of_float", |rt, a| Ok(Value::of_int(ints::int_of_float(rt.double(a[0]))))),
    float1!("caml_neg_float", |x| -x),
    float1!("caml_abs_float", f64::abs),
    float2!("caml_add_float", |x, y| x + y),
    float2!("caml_sub_float", |x, y| x - y),
    float2!("caml_mul_float", |x, y| x * y),
    float2!("caml_div_float", |x, y| x / y),
    // (Rust's % on floats is C's fmod)
    float2!("caml_fmod_float", |x, y| x % y),
    float2!("caml_power_float", f64::powf),
    float1!("caml_sqrt_float", f64::sqrt),
    float1!("caml_exp_float", f64::exp),
    float1!("caml_exp2_float", f64::exp2),
    float1!("caml_expm1_float", f64::exp_m1),
    float1!("caml_log_float", f64::ln),
    float1!("caml_log10_float", f64::log10),
    float1!("caml_log2_float", f64::log2),
    float1!("caml_log1p_float", f64::ln_1p),
    float1!("caml_cbrt_float", floats::cbrt),
    float2!("caml_hypot_float", f64::hypot),
    float1!("caml_sin_float", f64::sin),
    float1!("caml_cos_float", f64::cos),
    float1!("caml_tan_float", f64::tan),
    float1!("caml_asin_float", f64::asin),
    float1!("caml_acos_float", f64::acos),
    float1!("caml_atan_float", f64::atan),
    float2!("caml_atan2_float", f64::atan2),
    float1!("caml_sinh_float", f64::sinh),
    float1!("caml_cosh_float", f64::cosh),
    float1!("caml_tanh_float", f64::tanh),
    // (Rust computes these three itself, where C calls libm: the last bit
    // may differ)
    float1!("caml_asinh_float", f64::asinh),
    float1!("caml_acosh_float", f64::acosh),
    float1!("caml_atanh_float", f64::atanh),
    ("caml_erf_float", |_, _| failwith("Float.erf: not implemented by this interpreter")),
    ("caml_erfc_float", |_, _| failwith("Float.erfc: not implemented by this interpreter")),
    float1!("caml_ceil_float", f64::ceil),
    float1!("caml_floor_float", f64::floor),
    float1!("caml_trunc_float", f64::trunc),
    // (C's round: half away from zero, as Rust's)
    float1!("caml_round_float", f64::round),
    float2!("caml_copysign_float", f64::copysign),
    float2!("caml_nextafter_float", floats::nextafter),
    ("caml_fma_float", |rt, a| {
        let r = rt.double(a[0]).mul_add(rt.double(a[1]), rt.double(a[2]));
        Ok(rt.box_double(r))
    }),
    ("caml_signbit_float", |rt, a| bool(rt.double(a[0]).is_sign_negative())),
    ("caml_signbit", |rt, a| bool(rt.double(a[0]).is_sign_negative())),
    ("caml_classify_float", |rt, a| Ok(Value::of_int(floats::classify_float(rt.double(a[0]))))),
    ("caml_frexp_float", |rt, a| {
        let (m, e) = floats::frexp(rt.double(a[0]));
        let m = rt.box_double(m);
        Ok(rt.tuple(&[m, Value::of_int(e as i64)]))
    }),
    ("caml_ldexp_float", |rt, a| {
        // (the exponent as Int_val gives it: its low 32 bits)
        let n = int(a[1]) as i32;
        let r = floats::ldexp(rt.double(a[0]), n);
        Ok(rt.box_double(r))
    }),
    ("caml_modf_float", |rt, a| {
        let (f, i) = floats::modf(rt.double(a[0]));
        let (f, i) = (rt.box_double(f), rt.box_double(i));
        Ok(rt.tuple(&[f, i]))
    }),
    float_test!("caml_eq_float", |x, y| x == y),
    float_test!("caml_neq_float", |x, y| x != y),
    float_test!("caml_lt_float", |x, y| x < y),
    float_test!("caml_le_float", |x, y| x <= y),
    float_test!("caml_gt_float", |x, y| x > y),
    float_test!("caml_ge_float", |x, y| x >= y),
    ("caml_float_compare", |rt, a| Ok(Value::of_int(floats::float_compare(rt.double(a[0]), rt.double(a[1]))))),
];

pub const PRIMITIVES: &[&[(&str, Prim)]] =
    &[COMPARE, MARSHAL, INTS, INT32, INT64, NATIVEINT, INT_CONVERSIONS, FLOATS];
