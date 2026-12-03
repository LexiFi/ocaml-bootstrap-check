//! What the tests share: a runtime, calls of primitives by name, hex
//! encoding (as the oracles write bytes), and the oracles' data
//! (tests/data/).
#![allow(dead_code)]

use interpreter::runtime::fail::Res;
use interpreter::runtime::mlvalues::Value;
use interpreter::runtime::{Runtime, primitive};

pub fn runtime() -> Runtime {
    Runtime::new(&[b"test".to_vec()], b"test", b"/usr/lib/ocaml")
}

pub fn call(rt: &mut Runtime, name: &str, args: &[Value]) -> Res<Value> {
    let f = primitive(name).unwrap_or_else(|| panic!("no primitive {name}"));
    f(rt, args)
}

pub fn int(n: i64) -> Value {
    Value::of_int(n)
}

pub fn hex(s: &[u8]) -> String {
    s.iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes written in hexadecimal; `-` for none.
pub fn unhex(s: &str) -> Vec<u8> {
    if s == "-" {
        return vec![];
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// The file tests/data/name.
pub fn data(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

pub fn data_text(name: &str) -> String {
    String::from_utf8(data(name)).unwrap()
}
