//! The interpreter's integer and float formatting and parsing against the real
//! OCaml's: tests/data/oracle_format.txt, written by tests/oracle_format.ml.

use interpreter::runtime::fail::{Fail, Res};
use interpreter::runtime::{floats, ints, printf};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn hex(s: &[u8]) -> String {
    s.iter().map(|b| format!("{b:02x}")).collect()
}

fn float(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

fn bits(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}

/// The oracle's encoding of a result.
fn result(r: Res<String>) -> String {
    match r {
        Ok(s) => format!("={s}"),
        Err(Fail::Failure(m)) => format!("!F{}", hex(m.as_bytes())),
        Err(Fail::InvalidArgument(m)) => format!("!I{}", hex(m.as_bytes())),
        Err(e) => format!("!{e:?}"),
    }
}

fn hexed(r: Res<Vec<u8>>) -> Res<String> {
    r.map(|s| hex(&s))
}

#[test]
fn oracle_format() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/oracle_format.txt")).unwrap();
    let (mut checked, mut failed) = (0, 0);
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let (got, expected) = match f[0] {
            "int" | "int32" | "int64" | "nativeint" => {
                let fmt = unhex(f[1]);
                let r = match f[0] {
                    "int" => ints::format_int(&fmt, f[2].parse().unwrap()),
                    "int32" => ints::int32_format(&fmt, f[2].parse().unwrap()),
                    "int64" => ints::int64_format(&fmt, f[2].parse().unwrap()),
                    _ => ints::nativeint_format(&fmt, f[2].parse().unwrap()),
                };
                (result(hexed(r)), f[3])
            }
            "float" => (result(hexed(printf::format_float(&unhex(f[1]), float(f[2])))), f[3]),
            "hex" => {
                let s = floats::hexstring_of_float(float(f[1]), f[2].parse().unwrap(), f[3].parse().unwrap());
                (result(Ok(hex(s.as_bytes()))), f[4])
            }
            "of_string" => {
                let s = unhex(f[2]);
                let r = match f[1] {
                    "int" => ints::int_of_string(&s).map(|n| n.to_string()),
                    "int32" => ints::int32_of_string(&s).map(|n| n.to_string()),
                    "int64" => ints::int64_of_string(&s).map(|n| n.to_string()),
                    "nativeint" => ints::nativeint_of_string(&s).map(|n| n.to_string()),
                    _ => floats::float_of_string(&s).map(bits),
                };
                (result(r), f[3])
            }
            "conv" => {
                let x = float(f[1]);
                let (m, e) = floats::frexp(x);
                let (fr, i) = floats::modf(x);
                let got = [
                    ints::int_of_float(x).to_string(),
                    ints::int32_of_float(x).to_string(),
                    ints::int64_of_float(x).to_string(),
                    ints::int32_bits_of_float(x).to_string(),
                    bits(m),
                    e.to_string(),
                    bits(fr),
                    bits(i),
                    floats::classify_float(x).to_string(),
                    bits(floats::nextafter(x, f64::INFINITY)),
                    bits(floats::nextafter(x, f64::NEG_INFINITY)),
                ]
                .join(" ");
                (got, &line[f[0].len() + f[1].len() + 2..])
            }
            k => panic!("unknown test {k}"),
        };
        checked += 1;
        if got != expected {
            failed += 1;
            if failed <= 30 {
                eprintln!("{line}\n  got {got}");
            }
        }
    }
    assert_eq!(failed, 0, "{failed} of {checked} differ");
    eprintln!("{checked} checked");
}
