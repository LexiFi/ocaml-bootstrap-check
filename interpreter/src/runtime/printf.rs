//! C's printf for one integer or float conversion, as the runtime calls it
//! (caml_format_int, caml_format_float: caml_alloc_sprintf with a format
//! from OCaml's Printf, such as "%5d", "%x", "%.12g"): the format is
//! parsed here, the conversion is the C library's (see ffi.rs), and the
//! text around it is copied as printf would.

use crate::runtime::fail::{Res, invalid_argument};
use crate::runtime::ffi;

/// The length modifier of an integer conversion: the size of the
/// argument printf reads.
#[derive(Default, Debug, PartialEq)]
pub enum Length {
    /// hh: a char
    Char,
    /// h: a short
    Short,
    /// none: an int
    #[default]
    Int,
    /// l, ll, L, q, j, z, t: a long (64 bits)
    Long,
}

/// A conversion: %[flags][width][.precision][length]conv
#[derive(Default, Debug)]
pub struct Spec {
    pub minus: bool,
    pub zero: bool,
    pub plus: bool,
    pub space: bool,
    pub hash: bool,
    pub width: usize,
    pub precision: Option<usize>,
    pub length: Length,
    pub conv: u8,
}

/// The text of a format around the conversion: "%%" stands for "%", and
/// so does "%l%" (glibc ignores flags, width and length there; the suffix
/// of parse_format in ints.rs can end up there).
fn literal(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        out.push(text[i]);
        i += 1;
        if text[i - 1] == b'%' {
            let skip = text[i..].iter().take_while(|&&c| b"-+ #'0123456789.hlLqjzt".contains(&c)).count();
            if text.get(i + skip) == Some(&b'%') {
                i += skip + 1;
            }
        }
    }
    out
}

/// The text before the conversion, the conversion, the text after (the
/// format has one conversion: the text after it is printed as it is).
pub fn parse(fmt: &[u8]) -> Res<(Vec<u8>, Spec, Vec<u8>)> {
    // The first % that is not %%
    let mut start = 0;
    loop {
        match fmt[start..].iter().position(|&c| c == b'%') {
            None => return invalid_argument("format: no conversion"),
            Some(i) if fmt.get(start + i + 1) == Some(&b'%') => start += i + 2, // %%
            Some(i) => {
                start += i;
                break;
            }
        }
    }
    let mut spec = Spec::default();
    let mut i = start + 1;
    while i < fmt.len() {
        match fmt[i] {
            b'-' => spec.minus = true,
            b'0' => spec.zero = true,
            b'+' => spec.plus = true,
            b' ' => spec.space = true,
            b'#' => spec.hash = true,
            b'\'' => {}
            _ => break,
        }
        i += 1;
    }
    while i < fmt.len() && fmt[i].is_ascii_digit() {
        spec.width = spec.width * 10 + (fmt[i] - b'0') as usize;
        i += 1;
    }
    if i < fmt.len() && fmt[i] == b'.' {
        i += 1;
        let mut p = 0;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            p = p * 10 + (fmt[i] - b'0') as usize;
            i += 1;
        }
        spec.precision = Some(p);
    }
    // The length modifier
    let mut h = 0;
    while i < fmt.len() && matches!(fmt[i], b'h' | b'l' | b'L' | b'q' | b'j' | b'z' | b't') {
        if fmt[i] == b'h' {
            h += 1;
        } else {
            spec.length = Length::Long;
        }
        i += 1;
    }
    if spec.length != Length::Long {
        spec.length = match h {
            0 => Length::Int,
            1 => Length::Short,
            _ => Length::Char,
        };
    }
    if i >= fmt.len() {
        return invalid_argument("format: no conversion");
    }
    spec.conv = fmt[i];
    Ok((literal(&fmt[..start]), spec, literal(&fmt[i + 1..])))
}

fn with_text(mut before: Vec<u8>, s: Vec<u8>, after: Vec<u8>) -> Vec<u8> {
    before.extend_from_slice(&s);
    before.extend_from_slice(&after);
    before
}

/// An integer conversion (d i u x X o) of n, passed as a 64-bit integer:
/// printf sees as many of its bits as the length modifier says.
pub fn format_int(fmt: &[u8], n: i64) -> Res<Vec<u8>> {
    let (before, spec, after) = parse(fmt)?;
    match ffi::format_int(&spec, n) {
        Some(s) => Ok(with_text(before, s, after)),
        None => invalid_argument("format_int: bad conversion"),
    }
}

/// A float conversion (f F e E g G) of x.
pub fn format_float(fmt: &[u8], x: f64) -> Res<Vec<u8>> {
    let (before, spec, after) = parse(fmt)?;
    match ffi::format_float(&spec, x) {
        Some(s) => Ok(with_text(before, s, after)),
        None => invalid_argument("format_float: bad conversion"),
    }
}
