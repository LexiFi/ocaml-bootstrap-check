//! C's printf for one integer or float conversion, as the runtime calls it
//! (caml_format_int, caml_format_float: caml_alloc_sprintf with a format
//! from OCaml's Printf, such as "%5d", "%x", "%.12g"). glibc's behavior:
//! floats are converted exactly and rounded half to even (on the exact
//! binary value), "-nan" for a NaN with its sign bit set.

use crate::fail::{Res, invalid_argument};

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

/// Pads `sign`, `prefix` (0x...) and `body` to the width: with spaces on
/// the left, on the right (-), or with zeros after the prefix (0).
fn pad(spec: &Spec, sign: &str, prefix: &str, body: &str, zeros_allowed: bool) -> String {
    let len = sign.len() + prefix.len() + body.len();
    let fill = spec.width.saturating_sub(len);
    let mut s = String::with_capacity(len + fill);
    if spec.minus {
        s.push_str(sign);
        s.push_str(prefix);
        s.push_str(body);
        s.extend(std::iter::repeat_n(' ', fill));
    } else if spec.zero && zeros_allowed {
        s.push_str(sign);
        s.push_str(prefix);
        s.extend(std::iter::repeat_n('0', fill));
        s.push_str(body);
    } else {
        s.extend(std::iter::repeat_n(' ', fill));
        s.push_str(sign);
        s.push_str(prefix);
        s.push_str(body);
    }
    s
}

fn with_text(mut before: Vec<u8>, s: String, after: Vec<u8>) -> Vec<u8> {
    before.extend_from_slice(s.as_bytes());
    before.extend_from_slice(&after);
    before
}

/// An integer conversion (d i u x X o) of n, passed as a 64-bit integer:
/// printf sees as many of its bits as the length modifier says.
pub fn format_int(fmt: &[u8], n: i64) -> Res<Vec<u8>> {
    let (before, spec, after) = parse(fmt)?;
    let (n, unsigned) = match spec.length {
        Length::Char => (n as i8 as i64, n as u8 as u64),
        Length::Short => (n as i16 as i64, n as u16 as u64),
        Length::Int => (n as i32 as i64, n as u32 as u64),
        Length::Long => (n, n as u64),
    };
    let (sign, magnitude, radix) = match spec.conv {
        b'd' | b'i' => {
            let sign = if n < 0 {
                "-"
            } else if spec.plus {
                "+"
            } else if spec.space {
                " "
            } else {
                ""
            };
            (sign, n.unsigned_abs(), 10)
        }
        b'u' => ("", unsigned, 10),
        b'x' | b'X' => ("", unsigned, 16),
        b'o' => ("", unsigned, 8),
        _ => return invalid_argument("format_int: bad conversion"),
    };
    let mut digits = match radix {
        10 => magnitude.to_string(),
        16 if spec.conv == b'X' => format!("{magnitude:X}"),
        16 => format!("{magnitude:x}"),
        _ => format!("{magnitude:o}"),
    };
    if let Some(p) = spec.precision {
        if p == 0 && magnitude == 0 {
            digits.clear();
        }
        if digits.len() < p {
            digits = "0".repeat(p - digits.len()) + &digits;
        }
    }
    let mut prefix = "";
    if spec.hash {
        match spec.conv {
            b'x' if magnitude != 0 => prefix = "0x",
            b'X' if magnitude != 0 => prefix = "0X",
            b'o' if !digits.starts_with('0') => digits.insert(0, '0'),
            _ => {}
        }
    }
    let s = pad(&spec, sign, prefix, &digits, spec.precision.is_none());
    Ok(with_text(before, s, after))
}

// -- The exact decimal value of a float ---------------------------------------

/// A nonnegative decimal number 0.d1 d2 d3... x 10^point (digits as
/// numbers 0-9, without trailing zeros; none for 0).
#[derive(Clone, Debug)]
struct Decimal {
    digits: Vec<u8>,
    point: i32,
}

/// Multiplies the number with these digits (most significant first) by
/// `m` (small enough that 9 m + carry fits).
fn mul_small(digits: &mut Vec<u8>, m: u64) {
    let mut carry = 0u64;
    for d in digits.iter_mut().rev() {
        let x = *d as u64 * m + carry;
        *d = (x % 10) as u8;
        carry = x / 10;
    }
    while carry > 0 {
        digits.insert(0, (carry % 10) as u8);
        carry /= 10;
    }
}

impl Decimal {
    /// The exact value of |x|, x finite.
    fn of_float(x: f64) -> Decimal {
        let bits = x.to_bits();
        let biased = ((bits >> 52) & 0x7FF) as i32;
        let frac = bits & ((1 << 52) - 1);
        // x = m 2^e
        let (m, e) = if biased == 0 { (frac, -1074) } else { (frac | (1 << 52), biased - 1075) };
        if m == 0 {
            return Decimal { digits: vec![], point: 0 };
        }
        let mut digits: Vec<u8> = m.to_string().bytes().map(|c| c - b'0').collect();
        let point;
        if e >= 0 {
            // m 2^e, by 2^28 at a time
            let mut k = e;
            while k > 0 {
                let s = k.min(28);
                mul_small(&mut digits, 1 << s);
                k -= s;
            }
            point = digits.len() as i32;
        } else {
            // m 2^e = m 5^-e / 10^-e, by 5^12 at a time
            let mut k = -e;
            while k > 0 {
                let s = k.min(12);
                mul_small(&mut digits, 5u64.pow(s as u32));
                k -= s;
            }
            point = digits.len() as i32 + e;
        }
        while digits.last() == Some(&0) {
            digits.pop();
        }
        Decimal { digits, point }
    }

    /// Rounds to the first `keep` digits (possibly 0 or fewer), half to
    /// even.
    fn round(&mut self, keep: i32) {
        if keep >= self.digits.len() as i32 {
            return;
        }
        if keep < 0 {
            // below half of the last place kept
            self.digits.clear();
            return;
        }
        let k = keep as usize;
        let first = self.digits[k];
        let rest_nonzero = self.digits[k + 1..].iter().any(|&d| d != 0);
        let last_odd = k > 0 && self.digits[k - 1] % 2 == 1;
        let up = first > 5 || (first == 5 && (rest_nonzero || last_odd));
        self.digits.truncate(k);
        if up {
            // add one unit in the last place kept
            let mut i = k;
            loop {
                if i == 0 {
                    self.digits.insert(0, 1);
                    self.point += 1;
                    break;
                }
                i -= 1;
                if self.digits[i] == 9 {
                    self.digits[i] = 0;
                } else {
                    self.digits[i] += 1;
                    break;
                }
            }
        }
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }
        if self.digits.is_empty() {
            self.point = 0;
        }
    }

    fn digit(&self, i: i32) -> char {
        if i >= 0 && (i as usize) < self.digits.len() { (b'0' + self.digits[i as usize]) as char } else { '0' }
    }

    /// %.<p>e, without the sign: d.ddde+XX
    fn exponential(mut self, p: usize, hash: bool, e_char: char) -> String {
        self.round(p as i32 + 1);
        let exp = if self.digits.is_empty() { 0 } else { self.point - 1 };
        let mut s = String::new();
        s.push(self.digit(0));
        if p > 0 || hash {
            s.push('.');
        }
        for i in 1..=p as i32 {
            s.push(self.digit(i));
        }
        s.push(e_char);
        s.push(if exp < 0 { '-' } else { '+' });
        s.push_str(&format!("{:02}", exp.unsigned_abs()));
        s
    }

    /// %.<p>f, without the sign.
    fn fixed(mut self, p: usize, hash: bool) -> String {
        self.round(self.point + p as i32);
        let mut s = String::new();
        if self.point <= 0 {
            s.push('0');
        } else {
            for i in 0..self.point {
                s.push(self.digit(i));
            }
        }
        if p > 0 || hash {
            s.push('.');
        }
        for i in 0..p as i32 {
            s.push(self.digit(self.point + i));
        }
        s
    }
}

/// A float conversion (f F e E g G) of x.
pub fn format_float(fmt: &[u8], x: f64) -> Res<Vec<u8>> {
    let (before, spec, after) = parse(fmt)?;
    let upper = matches!(spec.conv, b'F' | b'E' | b'G');
    if !matches!(spec.conv, b'f' | b'F' | b'e' | b'E' | b'g' | b'G') {
        return invalid_argument("format_float: bad conversion");
    }
    let sign = if x.is_sign_negative() {
        "-"
    } else if spec.plus {
        "+"
    } else if spec.space {
        " "
    } else {
        ""
    };
    if !x.is_finite() {
        let body = match (x.is_nan(), upper) {
            (true, false) => "nan",
            (true, true) => "NAN",
            (false, false) => "inf",
            (false, true) => "INF",
        };
        return Ok(with_text(before, pad(&spec, sign, "", body, false), after));
    }
    let d = Decimal::of_float(x);
    let p = spec.precision.unwrap_or(6);
    let e_char = if upper { 'E' } else { 'e' };
    let body = match spec.conv {
        b'f' | b'F' => d.fixed(p, spec.hash),
        b'e' | b'E' => d.exponential(p, spec.hash, e_char),
        _ => {
            // %g: %e or %f, with p significant digits, trailing zeros
            // removed (unless #)
            let p = if p == 0 { 1 } else { p };
            let x0 = if d.digits.is_empty() { 0 } else { d.point - 1 };
            let mut r = d.clone();
            r.round(p as i32);
            let x = if r.digits.is_empty() { 0 } else { r.point - 1 };
            let mut s = if (p as i32) > x && x >= -4 {
                r.fixed((p as i32 - 1 - x) as usize, spec.hash)
            } else if (p as i32) > x0 && x0 >= -4 {
                // Rounding carried into a new digit, and the number no
                // longer fits in p digits: glibc writes the exponential with
                // the digits of the fixed form after the point, none (it
                // only shows with #: "%#g" of 999999.5 is "1.e+06")
                r.exponential(0, spec.hash, e_char)
            } else {
                r.exponential(p - 1, spec.hash, e_char)
            };
            if !spec.hash {
                // the mantissa's trailing zeros, and its point if bare
                let exp_at = s.find(e_char).unwrap_or(s.len());
                let (mantissa, exponent) = s.split_at(exp_at);
                let mut m = mantissa.to_string();
                if m.contains('.') {
                    while m.ends_with('0') {
                        m.pop();
                    }
                    if m.ends_with('.') {
                        m.pop();
                    }
                }
                s = m + exponent;
            }
            s
        }
    };
    Ok(with_text(before, pad(&spec, sign, "", &body, true), after))
}
