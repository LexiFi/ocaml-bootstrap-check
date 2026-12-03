//! The interpreter's runtime against OCaml's: tests/data/oracle.{bin,txt}, written
//! by the real OCaml (tests/oracle.ml), say what OCaml computes on the
//! values marshalled in oracle.bin: hashes, comparisons, marshalling.

use interpreter::runtime::compare;
use interpreter::runtime::fail::Fail;
use interpreter::runtime::hash;
use interpreter::runtime::alloc::Heap;
use interpreter::runtime::intern::input_val_from_bytes;
use interpreter::runtime::r#extern::{Flags, output_value_to_bytes};
use interpreter::runtime::mlvalues::{Value, closinfo, tag};

fn data(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|c| format!("{c:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// The values of oracle.bin, and the cyclic ones.
fn oracle_values(heap: &mut Heap) -> (Vec<Value>, Vec<Value>) {
    let v = input_val_from_bytes(heap, &data("oracle.bin"), 0).unwrap();
    let array = |heap: &Heap, a: Value| (0..heap.wosize(a)).map(|i| heap.field(a, i)).collect::<Vec<_>>();
    let (values, cyclic) = (heap.field(v, 0), heap.field(v, 1));
    (array(heap, values), array(heap, cyclic))
}

fn hashes(heap: &Heap, v: Value) -> String {
    format!(
        "{} {} {} {}",
        hash::hash(heap, 10, 100, 0, v),
        hash::hash(heap, 1, 1, 0, v),
        hash::hash(heap, 100, 256, 0, v),
        hash::hash(heap, 10, 100, 42, v)
    )
}

fn result(r: Result<i64, Fail>) -> String {
    match r {
        Ok(n) => n.to_string(),
        Err(Fail::InvalidArgument(msg)) => format!("E:{}", msg.replace(' ', "_")),
        Err(e) => panic!("{e:?}"),
    }
}

#[test]
fn oracle() {
    let mut heap = Heap::new();
    let (values, cyclic) = oracle_values(&mut heap);
    let text = String::from_utf8(data("oracle.txt")).unwrap();
    let mut checked = 0;
    let sharing = Flags::default();
    let no_sharing = Flags { no_sharing: true, ..Flags::default() };
    for line in text.lines() {
        let w: Vec<&str> = line.split(' ').collect();
        match w[0] {
            "value" => {
                let v = values[w[1].parse::<usize>().unwrap()];
                assert_eq!(hashes(&heap, v), w[2..6].join(" "), "hashes: {line}");
                assert_eq!(hex(&output_value_to_bytes(&heap, v, sharing).unwrap()), w[6], "marshal: {line}");
                assert_eq!(hex(&output_value_to_bytes(&heap, v, no_sharing).unwrap()), w[7], "no sharing: {line}");
            }
            "cyclic" => {
                let v = cyclic[w[1].parse::<usize>().unwrap()];
                assert_eq!(hashes(&heap, v), w[2..6].join(" "), "hashes: {line}");
                assert_eq!(hex(&output_value_to_bytes(&heap, v, sharing).unwrap()), w[6], "marshal: {line}");
            }
            "pair" => {
                let x = values[w[1].parse::<usize>().unwrap()];
                let y = values[w[2].parse::<usize>().unwrap()];
                let b = |r: Result<bool, Fail>| r.map(|b| b as i64);
                let got = [
                    result(compare::compare(&heap, x, y)),
                    result(b(compare::equal(&heap, x, y))),
                    result(b(compare::notequal(&heap, x, y))),
                    result(b(compare::lessthan(&heap, x, y))),
                    result(b(compare::lessequal(&heap, x, y))),
                    result(b(compare::greaterthan(&heap, x, y))),
                    result(b(compare::greaterequal(&heap, x, y))),
                ];
                assert_eq!(got.join(" "), w[3..10].join(" "), "{line}");
            }
            "variant" => {
                assert_eq!(hash::hash_variant(w[1].as_bytes()).to_string(), w[2], "{line}");
            }
            "strhash" => {
                let seed: i64 = w[1].parse().unwrap();
                assert_eq!(hash::string_hash(seed, &unhex(w[2])).to_string(), w[3], "{line}");
            }
            _ => panic!("oracle.txt: {line}"),
        }
        checked += 1;
    }
    assert!(checked > 6000, "only {checked} lines");
}

/// A closure of one function with the given environment (its code
/// "pointer" is a number: the interpreter's closures point to no code).
fn closure(heap: &mut Heap, env: &[Value]) -> Value {
    let c = heap.alloc(2 + env.len(), tag::CLOSURE);
    heap.set_raw_field(c, 0, 1000);
    heap.set_raw_field(c, 1, closinfo::make(1, 2));
    for (i, &v) in env.iter().enumerate() {
        heap.set_field(c, 2 + i, v);
    }
    c
}

#[test]
fn functional_and_abstract_values() {
    let mut heap = Heap::new();
    let f = closure(&mut heap, &[Value::of_int(1)]);
    let g = closure(&mut heap, &[Value::of_int(2)]);
    let abs = heap.alloc(1, tag::ABSTRACT);
    let functional = Err(Fail::InvalidArgument("compare: functional value".into()));
    assert_eq!(compare::compare(&heap, f, g), functional);
    assert_eq!(compare::equal(&heap, f, g).map(|_| 0), functional);
    // Physically equal: compare does not look inside, = does
    assert_eq!(compare::compare(&heap, f, f), Ok(0));
    assert_eq!(compare::equal(&heap, f, f).map(|_| 0), functional);
    assert_eq!(compare::compare(&heap, abs, abs), Ok(0));
    assert_eq!(
        compare::equal(&heap, abs, abs).map(|_| 0),
        Err(Fail::InvalidArgument("compare: abstract value".into()))
    );
    // Marshalling
    let flags = Flags::default();
    assert_eq!(
        output_value_to_bytes(&heap, f, flags),
        Err(Fail::InvalidArgument("output_value: functional value".into()))
    );
    assert_eq!(
        output_value_to_bytes(&heap, f, Flags { closures: true, ..flags }),
        Err(Fail::InvalidArgument("output_value: private function".into()))
    );
    assert_eq!(
        output_value_to_bytes(&heap, abs, flags),
        Err(Fail::InvalidArgument("output_value: abstract value (Abstract)".into()))
    );
}

#[test]
fn bad_input() {
    let mut heap = Heap::new();
    let good = output_value_to_bytes(&heap, Value::of_int(5), Flags::default()).unwrap();
    assert_eq!(input_val_from_bytes(&mut heap, &good, 0), Ok(Value::of_int(5)));
    let fail = |msg: &str| Err(Fail::Failure(msg.into()));
    assert_eq!(input_val_from_bytes(&mut heap, b"not marshalled data", 0), fail("input_val_from_string: bad object"));
    assert_eq!(input_val_from_bytes(&mut heap, &good[..good.len() - 1], 0), fail("input_val_from_string: bad length"));
    assert_eq!(input_val_from_bytes(&mut heap, &good[..3], 0), fail("input_value: invalid read"));
    // A header announcing more data than there is in a block's fields
    let mut lying = good.clone();
    let n = lying.len() - 1;
    lying[n] = 0x80 + (7 << 4); // a block of 7 fields, with nothing after
    assert_eq!(input_val_from_bytes(&mut heap, &lying, 0), fail("input_value: invalid read"));
}
