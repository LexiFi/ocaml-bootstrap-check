//! The functions of the C library that OCaml's runtime calls and whose
//! results must be exactly the same: printf's conversions of numbers
//! (caml_format_int, caml_format_float), strtod (float_of_string) and
//! ldexp. They are glibc's, which OCaml's runtime (ocamlrun, in stage 2 of
//! the bootstrap) uses too.
//!
//! This module is the only unsafe code of the crate (the others cannot
//! have any: see lib.rs). ldexp is declared `safe`: it takes and returns
//! numbers. snprintf and strtod take pointers, and
//! are wrapped: the wrappers build the C format themselves, from a parsed
//! conversion (printf::Spec), so that printf reads exactly the argument it
//! is given, and give strtod a NUL-terminated copy.

#![allow(unsafe_code)]

use std::ffi::{CString, c_char, c_int, c_long};

use crate::runtime::printf::{Length, Spec};

#[link(name = "m")]
unsafe extern "C" {
    fn snprintf(buf: *mut c_char, size: usize, fmt: *const c_char, ...) -> c_int;
    #[link_name = "strtod"]
    fn c_strtod(s: *const c_char, end: *mut *mut c_char) -> f64;
    // By its name for _Float64 (glibc 2.27 and later), the same function:
    // Rust's compiler_builtins defines some of the mathematical functions
    // under their usual names, and the linker would take those.
    #[link_name = "ldexpf64"]
    pub safe fn ldexp(x: f64, n: c_int) -> f64;
}

/// The argument of a conversion.
enum Arg {
    Int(c_int),
    Long(c_long),
    Double(f64),
}

/// The C format of a conversion: %[flags][width][.precision][length]conv,
/// with only the flags, length and conversions of `Spec` (no `*`, no %n),
/// or None if the conversion does not take the argument.
fn c_format(spec: &Spec, arg: &Arg) -> Option<CString> {
    let length = match (arg, &spec.length) {
        (Arg::Int(_), Length::Char) => "hh",
        (Arg::Int(_), Length::Short) => "h",
        (Arg::Int(_), Length::Int) => "",
        (Arg::Long(_), Length::Long) => "l",
        (Arg::Double(_), _) => "",
        _ => return None,
    };
    let conversions: &[u8] = match arg {
        Arg::Int(_) | Arg::Long(_) => b"diuxXo",
        Arg::Double(_) => b"fFeEgG",
    };
    if !conversions.contains(&spec.conv) {
        return None;
    }
    let mut f = String::from("%");
    for (on, c) in [(spec.minus, '-'), (spec.zero, '0'), (spec.plus, '+'), (spec.space, ' '), (spec.hash, '#')] {
        if on {
            f.push(c);
        }
    }
    if spec.width > 0 {
        f.push_str(&spec.width.to_string());
    }
    if let Some(p) = spec.precision {
        f.push('.');
        f.push_str(&p.to_string());
    }
    f.push_str(length);
    f.push(spec.conv as char);
    CString::new(f).ok()
}

/// snprintf of one conversion (None if it does not take the argument, or
/// if printf fails, e.g. for a width beyond INT_MAX).
fn sprintf(spec: &Spec, arg: Arg) -> Option<Vec<u8>> {
    let fmt = c_format(spec, &arg)?;
    let call = |buf: *mut c_char, size: usize| -> c_int {
        // SAFETY: fmt is NUL-terminated and has a single conversion,
        // which reads one argument, of the type passed (c_format); buf
        // has room for size bytes (or is null, with size 0).
        unsafe {
            match arg {
                Arg::Int(n) => snprintf(buf, size, fmt.as_ptr(), n),
                Arg::Long(n) => snprintf(buf, size, fmt.as_ptr(), n),
                Arg::Double(x) => snprintf(buf, size, fmt.as_ptr(), x),
            }
        }
    };
    let len = usize::try_from(call(std::ptr::null_mut(), 0)).ok()?;
    let mut buf = vec![0u8; len + 1];
    if call(buf.as_mut_ptr().cast(), buf.len()) != len as c_int {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

/// printf of an integer conversion: n as an int (for hh, h and no length
/// modifier: printf converts it to char or short) or a long (l).
pub fn format_int(spec: &Spec, n: i64) -> Option<Vec<u8>> {
    match spec.length {
        Length::Long => sprintf(spec, Arg::Long(n as c_long)),
        _ => sprintf(spec, Arg::Int(n as c_int)),
    }
}

/// printf of a float conversion (f F e E g G).
pub fn format_float(spec: &Spec, x: f64) -> Option<Vec<u8>> {
    sprintf(spec, Arg::Double(x))
}

/// strtod, on the whole of s (None if it does not read all of it, or if s
/// has a NUL byte: C would stop there).
pub fn strtod(s: &[u8]) -> Option<f64> {
    let c = CString::new(s).ok()?;
    let mut end: *mut c_char = std::ptr::null_mut();
    // SAFETY: c is NUL-terminated; strtod writes the end of what it read
    // (a pointer into c) to end.
    let x = unsafe { c_strtod(c.as_ptr(), &mut end) };
    (end.addr() == c.as_ptr().addr() + s.len()).then_some(x)
}
