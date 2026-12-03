//! Floats: a port of runtime/floats.c (float_of_string, Printf's %f %e %g
//! and %h, and the float primitives that are not arithmetic).

use crate::runtime::fail::{Res, failwith};
use crate::runtime::printf;

pub use crate::runtime::ffi::{cbrt, frexp, ldexp, modf, nextafter};

/// caml_format_float
pub fn format_float(fmt: &[u8], d: f64) -> Res<Vec<u8>> {
    printf::format_float(fmt, d)
}

/// caml_float_of_hex: the digits after "0x" (no sign); None if
/// ill-formed.
fn float_of_hex(s: &[u8]) -> Option<f64> {
    let mut m: i64 = 0; // the mantissa: 60 bits at most
    let mut n_bits: i32 = 0; // bits read
    let mut m_bits = 0; // bits in m
    let mut x_bits: i32 = 0; // bits after m
    let mut dec_point: i32 = -1; // bits before the point, if any
    let mut exp: i32 = 0;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        i += 1;
        match c {
            b'.' => {
                if dec_point >= 0 {
                    return None; // two points
                }
                dec_point = n_bits;
            }
            b'p' | b'P' => {
                if i >= s.len() {
                    return None; // nothing after the exponent mark
                }
                // strtol: spaces, an optional sign and decimal digits, to the
                // end
                let rest = &s[i..];
                let rest = &rest[rest.iter().position(|&c| !is_c_space(c)).unwrap_or(rest.len())..];
                if rest.is_empty() {
                    return None;
                }
                let (neg, digits) = match rest[0] {
                    b'-' => (true, &rest[1..]),
                    b'+' => (false, &rest[1..]),
                    _ => (false, rest),
                };
                if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
                    return None; // ill-formed exponent
                }
                // (saturating, as strtol, then as the C's tests on int)
                let mut e: i64 = 0;
                for &d in digits {
                    e = (e * 10 + (d - b'0') as i64).min(i64::MAX / 20);
                }
                let e = if neg { -e } else { e };
                if e <= i32::MIN as i64 {
                    return Some(0.0);
                } else if e >= i32::MAX as i64 {
                    return Some(if m == 0 { 0.0 } else { f64::INFINITY });
                }
                exp = e as i32;
                i = s.len();
            }
            _ => {
                let d = match c {
                    b'0'..=b'9' => c - b'0',
                    b'A'..=b'F' => c - b'A' + 10,
                    b'a'..=b'f' => c - b'a' + 10,
                    _ => return None, // bad digit
                } as i64;
                n_bits += 4;
                if d == 0 && m == 0 {
                    continue; // leading zeros are skipped
                }
                if m_bits < 60 {
                    m = (m << 4) + d;
                    m_bits += 4;
                } else {
                    // 60 significant bits already: round to odd, so that
                    // the conversion of m to a float rounds correctly
                    if d != 0 {
                        m |= 1;
                    }
                    x_bits += 4;
                }
            }
        }
    }
    if n_bits == 0 {
        return None;
    }
    let mut f = m as f64;
    // The exponent, adjusted for the point and the extra digits (saturated)
    let mut adj = x_bits;
    if dec_point >= 0 {
        adj += dec_point - n_bits;
    }
    exp = exp.saturating_add(adj);
    if exp != 0 {
        f = ldexp(f, exp);
    }
    Some(f)
}

fn is_c_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

/// caml_float_of_string
pub fn float_of_string(s: &[u8]) -> Res<f64> {
    // Remove the '_' characters
    let buf: Vec<u8> = s.iter().copied().filter(|&c| c != b'_').collect();
    if buf.is_empty() {
        return failwith("float_of_string");
    }
    // A hexadecimal float, after the sign
    let (sign, rest) = match buf[0] {
        b'-' => (-1.0, &buf[1..]),
        b'+' => (1.0, &buf[1..]),
        _ => (1.0, &buf[..]),
    };
    let d = if rest.len() >= 2 && rest[0] == b'0' && (rest[1] == b'x' || rest[1] == b'X') {
        float_of_hex(&rest[2..]).map(|d| sign * d)
    } else {
        crate::runtime::ffi::strtod(&buf)
    };
    match d {
        Some(d) => Ok(d),
        None => failwith("float_of_string"),
    }
}

/// caml_hexstring_of_float: Printf's %h; prec < 0 for as many digits as
/// needed, style '+', ' ' or '-'.
pub fn hexstring_of_float(x: f64, prec: i64, style: u8) -> String {
    let bits = x.to_bits();
    let negative = bits >> 63 != 0;
    let mut exp = ((bits >> 52) & 0x7FF) as i32;
    let mut m = bits & ((1 << 52) - 1);
    let mut s = String::new();
    if negative {
        s.push('-');
    } else if style == b'+' || style == b' ' {
        s.push(style as char);
    }
    if exp == 0x7FF {
        s.push_str(if m == 0 { "infinity" } else { "nan" });
        return s;
    }
    s.push_str("0x");
    if exp == 0 {
        if m != 0 {
            exp = -1022; // subnormal
        }
    } else {
        exp -= 1023;
        m |= 1 << 52;
    }
    // A small precision: round the mantissa, to nearest, ties to even
    if (0..13).contains(&prec) {
        let i = 52 - prec * 4;
        let unit = 1u64 << i;
        let half = unit >> 1;
        let mask = unit - 1;
        let frac = m & mask;
        m &= !mask;
        if frac > half || (frac == half && (m & unit) != 0) {
            m += unit;
        }
    }
    let hex = |d: u64| char::from_digit(d as u32, 16).unwrap();
    // The leading digit
    s.push(hex(m >> 52));
    m = (m << 4) & ((1 << 56) - 1);
    // The fractional digits: prec of them, or as many as needed
    let mut prec = prec;
    let more = |prec: i64, m: u64| if prec >= 0 { prec > 0 } else { m != 0 };
    if more(prec, m) {
        s.push('.');
        while more(prec, m) {
            s.push(hex(m >> 52));
            m = (m << 4) & ((1 << 56) - 1);
            prec -= 1;
        }
    }
    s.push_str(&format!("p{exp:+}"));
    s
}

/// Float.classify_float: FP_normal, FP_subnormal, FP_zero, FP_infinite,
/// FP_nan (the constructors' numbers).
pub fn classify_float(x: f64) -> i64 {
    use std::num::FpCategory::*;
    match x.classify() {
        Normal => 0,
        Subnormal => 1,
        Zero => 2,
        Infinite => 3,
        Nan => 4,
    }
}

/// caml_float_compare: compare on floats (NaN equal to itself and less
/// than any other float).
pub fn float_compare(f: f64, g: f64) -> i64 {
    (f > g) as i64 - (f < g) as i64 + (!f.is_nan()) as i64 - (!g.is_nan()) as i64
}
