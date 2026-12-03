//! Floats: a port of runtime/floats.c (float_of_string, Printf's %f %e %g
//! and %h, and the float primitives that are not arithmetic).

use crate::runtime::fail::{Res, failwith};
use crate::runtime::printf;

/// caml_format_float
pub fn format_float(fmt: &[u8], d: f64) -> Res<Vec<u8>> {
    printf::format_float(fmt, d)
}

/// x 2^n, rounded once (C's ldexp, as musl's scalbn).
pub fn ldexp(mut y: f64, mut n: i32) -> f64 {
    let p2 = |e: i32| f64::from_bits(((0x3FF + e) as u64) << 52);
    if n > 1023 {
        y *= p2(1023);
        n -= 1023;
        if n > 1023 {
            y *= p2(1023);
            n -= 1023;
            if n > 1023 {
                n = 1023;
            }
        }
    } else if n < -1022 {
        // (scaled by 2^-1022 2^53, not 2^-1022 alone, so that the result is
        // rounded once, when it is subnormal)
        y *= p2(-1022) * p2(53);
        n += 1022 - 53;
        if n < -1022 {
            y *= p2(-1022) * p2(53);
            n += 1022 - 53;
            if n < -1022 {
                n = -1022;
            }
        }
    }
    y * p2(n)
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

/// strtoull with base 0 (0x: hexadecimal, 0: octal, decimal otherwise),
/// on the whole of s, saturated; None if it does not read all of s.
fn strtoull0(s: &[u8]) -> Option<u64> {
    let (base, digits) = match s {
        [b'0', b'x' | b'X', rest @ ..] if rest.first().is_some_and(|c| c.is_ascii_hexdigit()) => (16, rest),
        [b'0', ..] => (8, s),
        _ => (10, s),
    };
    if digits.is_empty() {
        return None;
    }
    let mut n: u64 = 0;
    for &c in digits {
        let d = (c as char).to_digit(base)? as u64;
        n = n.saturating_mul(base as u64).saturating_add(d);
    }
    Some(n)
}

/// strtod, on the whole of s (None if it does not read all of it).
fn strtod(s: &[u8]) -> Option<f64> {
    let s = &s[s.iter().position(|&c| !is_c_space(c)).unwrap_or(s.len())..];
    let (neg, body) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let lower: Vec<u8> = body.to_ascii_lowercase();
    let x = if lower == b"inf" || lower == b"infinity" {
        f64::INFINITY
    } else if lower.starts_with(b"nan") {
        // nan, or nan(n-char-sequence)
        let rest = &body[3..];
        if rest.is_empty() {
            f64::NAN
        } else {
            let [b'(', chars @ .., b')'] = rest else {
                return None;
            };
            if !chars.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_') {
                return None;
            }
            // glibc puts the number, if it is one, in the mantissa, below
            // the quiet bit
            let payload = strtoull0(chars).unwrap_or(0);
            f64::from_bits(f64::NAN.to_bits() | (payload & ((1 << 51) - 1)))
        }
    } else if lower.starts_with(b"0x") {
        // (strtod's hexadecimal floats: those after spaces)
        float_of_hex(&body[2..])?
    } else {
        // Decimal: digits, a point, digits (one at least), an exponent
        let ok_char = |c: &u8| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-');
        // (and no second sign, which Rust's parse would take)
        if body.is_empty() || matches!(body[0], b'+' | b'-') || !body.iter().all(ok_char) {
            return None;
        }
        std::str::from_utf8(body).ok()?.parse::<f64>().ok()?
    };
    Some(if neg { -x } else { x })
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
        strtod(&buf)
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

/// Float.frexp: (m, e) with x = m 2^e, 0.5 <= |m| < 1 (or x itself if 0,
/// infinite or NaN).
pub fn frexp(x: f64) -> (f64, i32) {
    if x == 0.0 || !x.is_finite() {
        return (x, 0);
    }
    let bits = x.to_bits();
    let biased = ((bits >> 52) & 0x7FF) as i32;
    if biased == 0 {
        // subnormal: scale it up first
        let (m, e) = frexp(x * f64::from_bits((0x3FF + 64) << 52));
        return (m, e - 64);
    }
    let m = f64::from_bits((bits & !(0x7FF << 52)) | (0x3FE << 52));
    (m, biased - 0x3FE)
}

/// glibc's cbrt (sysdeps/ieee754/dbl-64/s_cbrt.c): a polynomial, then a
/// step of Halley's method. (Rust's own is correctly rounded, glibc's is
/// not always: they differ by an ulp at times.) The constants are glibc's,
/// digit for digit.
#[allow(clippy::excessive_precision)]
pub fn cbrt(x: f64) -> f64 {
    const CBRT2: f64 = 1.2599210498948731648; // 2^(1/3)
    const SQR_CBRT2: f64 = 1.5874010519681994748; // 2^(2/3)
    const FACTOR: [f64; 5] = [1.0 / SQR_CBRT2, 1.0 / CBRT2, 1.0, CBRT2, SQR_CBRT2];
    // x = xm 2^xe, xm in [0.5, 1)
    let (xm, xe) = frexp(x.abs());
    if x == 0.0 || !x.is_finite() {
        return x + x;
    }
    let u = 0.354895765043919860
        + (1.50819193781584896
            + (-2.11499494167371287
                + (2.44693122563534430
                    + (-1.83469277483613086 + (0.784932344976639262 - 0.145263899385486377 * xm) * xm) * xm)
                    * xm)
                * xm)
            * xm;
    let t2 = u * u * u;
    let ym = u * (t2 + 2.0 * xm) / (2.0 * t2 + xm) * FACTOR[(2 + xe % 3) as usize];
    ldexp(if x > 0.0 { ym } else { -ym }, xe / 3)
}

/// Float.modf: the fractional and integral parts, with the sign of x.
pub fn modf(x: f64) -> (f64, f64) {
    if x.is_infinite() {
        return (0.0f64.copysign(x), x);
    }
    let i = x.trunc();
    ((x - i).copysign(x), i)
}

/// C's nextafter.
pub fn nextafter(x: f64, y: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        return x + y;
    }
    if x == y {
        return y;
    }
    if x == 0.0 {
        // the smallest subnormal, with the sign of y
        return f64::from_bits(1).copysign(y);
    }
    let bits = x.to_bits();
    let away = (y > x) == (x > 0.0);
    f64::from_bits(if away { bits + 1 } else { bits - 1 })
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
