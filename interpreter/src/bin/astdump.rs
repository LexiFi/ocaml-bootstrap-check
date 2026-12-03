//! astdump FILE...: parses each FILE (.ml or .mli) and prints its items,
//! one per line, as Rust's Debug prints them (see ast.rs), with the byte
//! strings (names, string literals: lists of numbers for Debug) written
//! "..." (bytes outside space to ~, the backslash and the quote as \xx).

#![forbid(unsafe_code)]

use std::fmt::Debug;

use interpreter::ast::Bytes;
use interpreter::parser::{parse_implementation, parse_interface};

/// Debug's text, with the lists of numbers below 256 that follow `[`
/// (byte strings) written as strings.
fn readable(debug: &str) -> String {
    let mut out = String::with_capacity(debug.len());
    let mut rest = debug;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(']').unwrap_or(0);
        let bytes: Option<Vec<u8>> = rest[1..end.max(1)].split(", ").map(|n| n.parse().ok()).collect();
        match bytes {
            Some(bytes) if end > 1 => {
                out.push('"');
                for c in bytes {
                    if (b' '..=b'~').contains(&c) && c != b'\\' && c != b'"' {
                        out.push(c as char);
                    } else {
                        out.push_str(&format!("\\{c:02x}"));
                    }
                }
                out.push('"');
                rest = &rest[end + 1..];
            }
            _ => {
                out.push('[');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn print_items<T: Debug>(items: &[T]) {
    for item in items {
        println!("{}", readable(&format!("{item:?}")));
    }
}

fn dump_file(path: &str) -> Result<(), String> {
    let text = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let file: Bytes = path.as_bytes().into();
    if path.ends_with(".mli") {
        print_items(&parse_interface(&text, &file).map_err(|e| e.0)?);
    } else {
        print_items(&parse_implementation(&text, &file).map_err(|e| e.0)?);
    }
    Ok(())
}

fn main() {
    // (deeply nested sources: the parser recurses)
    let child = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(|| {
            for path in std::env::args().skip(1) {
                if let Err(e) = dump_file(&path) {
                    eprintln!("{e}");
                    std::process::exit(2);
                }
            }
        })
        .unwrap();
    child.join().unwrap();
}
