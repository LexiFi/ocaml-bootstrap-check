//! lexdump [--positions] FILE...: prints the tokens of each FILE, one per
//! line, as byterun's lexdump does (and `tools/compare_lexer.py --dump`):
//! line:col KIND VALUE..., and with --positions, the column after the token
//! and its file (as set by line directives; - for the file given):
//! line:col-end_col file KIND...

use std::io::Write;
use std::rc::Rc;

use rustrun::lexer::{Bytes, Kind, Token, tokenize};

/// Printable and without spaces: bytes outside ! to ~, and the backslash,
/// are written \xx (hexadecimal).
fn escaped(s: &[u8], out: &mut Vec<u8>) {
    for &c in s {
        if (b'!'..=b'~').contains(&c) && c != b'\\' {
            out.push(c);
        } else {
            out.extend_from_slice(format!("\\{c:02x}").as_bytes());
        }
    }
}

/// Up to the first NUL, as C's %s prints.
fn c_string(s: &[u8]) -> &[u8] {
    &s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]
}

fn describe(t: &Token, positions: bool, given: &Bytes, out: &mut Vec<u8>) {
    if positions {
        let file: &[u8] = if Rc::ptr_eq(&t.file, given) { b"-" } else { c_string(&t.file) };
        write!(out, "{}:{}-{} ", t.line, t.col, t.end_col).unwrap();
        out.extend_from_slice(file);
        write!(out, " {}", t.kind.name()).unwrap();
    } else {
        write!(out, "{}:{} {}", t.line, t.col, t.kind.name()).unwrap();
    }
    if let Some(text) = &t.text {
        match t.kind {
            Kind::INT | Kind::FLOAT => {
                out.push(b' ');
                out.extend_from_slice(c_string(text));
                out.push(b' ');
                out.push(if t.modifier != 0 { t.modifier } else { b'-' });
            }
            Kind::STRING => {
                out.push(b' ');
                escaped(text, out);
                match &t.delim {
                    None => out.extend_from_slice(b" -"),
                    Some(d) => {
                        out.extend_from_slice(b" |");
                        out.extend_from_slice(c_string(d));
                        out.push(b'|');
                    }
                }
            }
            Kind::QUOTED_STRING_EXPR | Kind::QUOTED_STRING_ITEM => {
                out.push(b' ');
                out.extend_from_slice(c_string(t.ext.as_deref().unwrap()));
                out.push(b' ');
                escaped(text, out);
                out.extend_from_slice(b" |");
                out.extend_from_slice(c_string(t.delim.as_deref().unwrap()));
                out.push(b'|');
            }
            _ => {
                out.push(b' ');
                escaped(text, out);
            }
        }
    }
    out.push(b'\n');
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let positions = args.first().is_some_and(|a| a == "--positions");
    if positions {
        args.remove(0);
    }
    let mut out = vec![];
    for path in &args {
        let text = std::fs::read(path).unwrap_or_else(|e| {
            eprintln!("{path}: {e}");
            std::process::exit(2)
        });
        let given: Bytes = path.as_bytes().into();
        match tokenize(&text, &given) {
            Ok(tokens) => {
                for t in &tokens {
                    describe(t, positions, &given, &mut out);
                }
            }
            Err(e) => {
                let _ = std::io::stdout().write_all(&out);
                eprintln!("{e}");
                std::process::exit(2)
            }
        }
    }
    let _ = std::io::stdout().write_all(&out);
}
