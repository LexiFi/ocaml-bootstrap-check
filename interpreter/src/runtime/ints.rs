//! Integers: a port of runtime/ints.c's parsing and formatting
//! (int_of_string, Int32/Int64/Nativeint.of_string, Printf's %d...).
//! OCaml integers are 63 bits, Int32 32, Int64 and Nativeint 64.

use crate::runtime::fail::{Res, failwith, invalid_argument};
use crate::runtime::printf;

/// The sign, the base, whether the number is signed (decimal without
/// 0u), and where its digits start (parse_sign_and_base).
fn parse_sign_and_base(s: &[u8]) -> (i64, u64, bool, usize) {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut p = 0;
    let mut sign = 1;
    if at(p) == b'-' {
        sign = -1;
        p += 1;
    } else if at(p) == b'+' {
        p += 1;
    }
    let (mut base, mut signed) = (10, true);
    if at(p) == b'0' {
        match at(p + 1) {
            b'x' | b'X' => (base, signed, p) = (16, false, p + 2),
            b'o' | b'O' => (base, signed, p) = (8, false, p + 2),
            b'b' | b'B' => (base, signed, p) = (2, false, p + 2),
            b'u' | b'U' => (signed, p) = (false, p + 2),
            _ => {}
        }
    }
    (sign, base, signed, p)
}

fn parse_digit(c: u8) -> Option<u64> {
    match c {
        b'0'..=b'9' => Some((c - b'0') as u64),
        b'A'..=b'F' => Some((c - b'A' + 10) as u64),
        b'a'..=b'f' => Some((c - b'a' + 10) as u64),
        _ => None,
    }
}

/// The magnitude of the number (64 bits at most), its sign and whether it
/// is signed; errmsg if it is ill-formed or overflows.
fn parse_magnitude(s: &[u8], errmsg: &str) -> Res<(u64, i64, bool)> {
    let (sign, base, signed, mut p) = parse_sign_and_base(s);
    let threshold = u64::MAX / base;
    let digit = |c: Option<&u8>| c.and_then(|&c| parse_digit(c)).filter(|&d| d < base);
    let Some(d) = digit(s.get(p)) else {
        return failwith(errmsg);
    };
    let mut res = d;
    p += 1;
    loop {
        if s.get(p) == Some(&b'_') {
            p += 1;
            continue;
        }
        let Some(d) = digit(s.get(p)) else {
            break;
        };
        // Overflow in base * res, or in the addition
        if res > threshold {
            return failwith(errmsg);
        }
        res = res.wrapping_mul(base).wrapping_add(d);
        if res < d {
            return failwith(errmsg);
        }
        p += 1;
    }
    if p != s.len() {
        return failwith(errmsg);
    }
    Ok((res, sign, signed))
}

/// parse_intnat: an integer of nbits bits (63, 32 or 64), as an i64.
pub(crate) fn parse_intnat(s: &[u8], nbits: u32, errmsg: &str) -> Res<i64> {
    let (res, sign, signed) = parse_magnitude(s, errmsg)?;
    if signed {
        // -2^(nbits-1) to 2^(nbits-1) - 1
        let limit = 1u64 << (nbits - 1);
        if (sign >= 0 && res >= limit) || (sign < 0 && res > limit) {
            return failwith(errmsg);
        }
    } else if nbits < 64 && res >= 1 << nbits {
        // 0 to 2^nbits - 1, and -(2^nbits - 1) to 0
        return failwith(errmsg);
    }
    Ok(if sign < 0 { (res as i64).wrapping_neg() } else { res as i64 })
}

/// int_of_string (63 bits)
pub fn int_of_string(s: &[u8]) -> Res<i64> {
    // (the 63-bit result of an unsigned number wraps, as Val_long does)
    parse_intnat(s, 63, "int_of_string").map(|n| (n << 1) >> 1)
}

pub fn int32_of_string(s: &[u8]) -> Res<i32> {
    parse_intnat(s, 32, "Int32.of_string").map(|n| n as i32)
}

pub fn nativeint_of_string(s: &[u8]) -> Res<i64> {
    parse_intnat(s, 64, "Nativeint.of_string")
}

/// Int64.of_string: as parse_intnat on 64 bits (the C has its own copy).
pub fn int64_of_string(s: &[u8]) -> Res<i64> {
    parse_intnat(s, 64, "Int64.of_string")
}

/// parse_format: the format for printf, from the format of an OCaml
/// Printf conversion, with the suffix (the length modifier of the type)
/// before the last letter, which replaces an l, n or L there: "%5ld" ->
/// "%5" ^ suffix ^ "d". The last letter is the conversion, as the caller
/// sees it.
fn parse_format(fmt: &[u8], suffix: &[u8]) -> Res<(Vec<u8>, u8)> {
    // FORMAT_BUFFER_SIZE (32), with the suffix and a NUL
    if fmt.len() + suffix.len() + 1 >= 32 {
        return invalid_argument("format_int: format too long");
    }
    let Some((&last, mut f)) = fmt.split_last() else {
        return invalid_argument("format_int: empty format");
    };
    if let [rest @ .., b'l' | b'n' | b'L'] = f {
        f = rest;
    }
    let mut out = f.to_vec();
    out.extend_from_slice(suffix);
    out.push(last);
    Ok((out, last))
}

/// ARCH_INTNAT_PRINTF_FORMAT, ARCH_INT32_PRINTF_FORMAT and
/// ARCH_INT64_PRINTF_FORMAT on Linux x86-64 (int64_t: long long).
const INTNAT_SUFFIX: &[u8] = b"l";
const INT32_SUFFIX: &[u8] = b"";
const INT64_SUFFIX: &[u8] = b"ll";

/// caml_format_int: n, a 63-bit integer (the unsigned conversions see its
/// 63 bits, as Unsigned_long_val does)
pub fn format_int(fmt: &[u8], n: i64) -> Res<Vec<u8>> {
    let (f, conv) = parse_format(fmt, INTNAT_SUFFIX)?;
    match conv {
        b'u' | b'x' | b'X' | b'o' => printf::format_int(&f, (n as u64 & (u64::MAX >> 1)) as i64),
        _ => printf::format_int(&f, n),
    }
}

pub fn int32_format(fmt: &[u8], n: i32) -> Res<Vec<u8>> {
    printf::format_int(&parse_format(fmt, INT32_SUFFIX)?.0, n as i64)
}

pub fn int64_format(fmt: &[u8], n: i64) -> Res<Vec<u8>> {
    printf::format_int(&parse_format(fmt, INT64_SUFFIX)?.0, n)
}

pub fn nativeint_format(fmt: &[u8], n: i64) -> Res<Vec<u8>> {
    printf::format_int(&parse_format(fmt, INTNAT_SUFFIX)?.0, n)
}

/// Int32.bits_of_float: the bits of the float, rounded to single
/// precision.
pub fn int32_bits_of_float(d: f64) -> i32 {
    (d as f32).to_bits() as i32
}

pub fn int32_float_of_bits(i: i32) -> f64 {
    f32::from_bits(i as u32) as f64
}

/// The conversions of C from double to integer types truncate, and are
/// undefined out of range; on x86-64 an out-of-range conversion gives the
/// "indefinite integer" (the most negative one), which is what OCaml gives
/// there. Rust saturates instead: this gives x86-64's result.
pub fn int64_of_float(d: f64) -> i64 {
    if d.is_nan() || d >= 9223372036854775808.0 || d < -9223372036854775808.0 { i64::MIN } else { d as i64 }
}

/// int_of_float: (intnat) d, then tagged (the top bit is lost).
pub fn int_of_float(d: f64) -> i64 {
    (int64_of_float(d) << 1) >> 1
}

pub fn int32_of_float(d: f64) -> i32 {
    // (int32_t) d: x86-64 converts to a 32-bit integer directly
    if d.is_nan() || d >= 2147483648.0 || d < -2147483648.0 { i32::MIN } else { d as i32 }
}
