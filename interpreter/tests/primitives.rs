//! The interpreter's primitives, called by name through the table: against the
//! real OCaml's results (tests/data/oracle_prims.txt, written by
//! tests/oracle_prims.ml), and channels on a file.

use interpreter::runtime::fail::{Fail, Res};
use interpreter::runtime::{Runtime, primitive, primitive_names};
use interpreter::runtime::mlvalues::Value;

fn runtime() -> Runtime {
    Runtime::new(&[b"test".to_vec()], b"test", b"/usr/lib/ocaml")
}

fn call(rt: &mut Runtime, name: &str, args: &[Value]) -> Res<Value> {
    let f = primitive(name).unwrap_or_else(|| panic!("no primitive {name}"));
    f(rt, args)
}

fn unhex(s: &str) -> Vec<u8> {
    if s == "-" {
        return vec![];
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn hex(s: &[u8]) -> String {
    s.iter().map(|b| format!("{b:02x}")).collect()
}

fn int(n: i64) -> Value {
    Value::of_int(n)
}

#[test]
fn table() {
    let names = primitive_names();
    assert!(names.len() > 450);
    for name in names {
        assert!(primitive(name).is_some(), "{name}");
    }
}

/// The float functions whose last bit may differ from glibc's, which Rust
/// computes itself.
const OWN_FLOAT_FUNCTIONS: [&str; 3] = ["asinh", "acosh", "atanh"];

#[test]
fn oracle_prims() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/oracle_prims.txt")).unwrap();
    let mut rt = runtime();
    let (mut checked, mut failed, mut own) = (0, 0, 0);
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let s = |rt: &mut Runtime, i: usize| rt.string(&unhex(f[i]));
        let float = |rt: &mut Runtime, i: usize| rt.box_double(f64::from_bits(u64::from_str_radix(f[i], 16).unwrap()));
        let (got, expected) = match f[0] {
            "md5" => {
                let v = s(&mut rt, 1);
                let len = rt.heap.string_length(v) as i64;
                let d = call(&mut rt, "caml_md5_string", &[v, int(0), int(len)]).unwrap();
                (hex(rt.heap.bytes(d)), f[2].to_string())
            }
            "blake" => {
                let (key, v) = (s(&mut rt, 2), s(&mut rt, 3));
                let len = rt.heap.string_length(v) as i64;
                let n = int(f[1].parse().unwrap());
                let d = call(&mut rt, "caml_blake2_string", &[n, key, v, int(0), int(len)]).unwrap();
                (hex(rt.heap.bytes(d)), f[4].to_string())
            }
            "blake_chunks" => {
                let n = int(f[1].parse().unwrap());
                let key = s(&mut rt, 2);
                let st = call(&mut rt, "caml_blake2_create", &[n, key]).unwrap();
                for i in 3..f.len() - 1 {
                    let c = s(&mut rt, i);
                    let len = rt.heap.string_length(c) as i64;
                    call(&mut rt, "caml_blake2_update", &[st, c, int(0), int(len)]).unwrap();
                }
                let d = call(&mut rt, "caml_blake2_final", &[st, n]).unwrap();
                (hex(rt.heap.bytes(d)), f[f.len() - 1].to_string())
            }
            "lxm" => {
                let kind = int(7); // Int64
                let dims = rt.tuple(&[int(4)]);
                let st = call(&mut rt, "caml_ba_create", &[kind, int(0), dims]).unwrap();
                for i in 0..4 {
                    let x = rt.heap.copy_int64(u64::from_str_radix(f[1 + i], 16).unwrap() as i64);
                    call(&mut rt, "caml_ba_set_1", &[st, int(i as i64), x]).unwrap();
                }
                let r: Vec<String> = (0..8)
                    .map(|_| {
                        let x = call(&mut rt, "caml_lxm_next", &[st]).unwrap();
                        format!("{:016x}", rt.heap.int64_val(x))
                    })
                    .collect();
                (r.join(" "), f[5..].join(" "))
            }
            "float1" | "float2" => {
                let name = format!("caml_{}_float", if f[1] == "pow" { "power" } else { f[1] });
                let args: Vec<Value> = (2..f.len() - 1).map(|i| float(&mut rt, i)).collect();
                let r = call(&mut rt, &name, &args).unwrap();
                let got = format!("{:016x}", rt.double(r).to_bits());
                let expected = f[f.len() - 1];
                if OWN_FLOAT_FUNCTIONS.contains(&f[1]) {
                    // (the same within an ulp: count those that differ)
                    let (a, b) = (rt.double(r), f64::from_bits(u64::from_str_radix(expected, 16).unwrap()));
                    if got != expected {
                        own += 1;
                        let ulps = (a.to_bits() as i64 - b.to_bits() as i64).abs();
                        assert!(a.is_nan() && b.is_nan() || ulps <= 1, "{line}: got {got}");
                    }
                    continue;
                }
                (got, expected.to_string())
            }
            k => panic!("unknown test {k}"),
        };
        checked += 1;
        if got != expected {
            failed += 1;
            if failed <= 20 {
                eprintln!("{line}\n  got {got}");
            }
        }
    }
    eprintln!("{checked} checked, {own} of asinh, acosh, atanh off by an ulp");
    assert_eq!(failed, 0, "{failed} of {checked} differ");
}

#[test]
fn channels() -> Res<()> {
    let mut rt = runtime();
    let dir = std::env::temp_dir().join(format!("interpreter-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("channels.bin");
    let path_v = rt.string(path.to_str().unwrap().as_bytes());
    // Open_wronly, Open_creat, Open_trunc, Open_binary
    let flags = rt.list(&[int(1), int(3), int(4), int(6)]);
    let fd = call(&mut rt, "caml_sys_open", &[path_v, flags, int(0o644)])?;
    let oc = call(&mut rt, "caml_ml_open_descriptor_out", &[fd])?;
    let text = rt.string(b"first line\nsecond line\nno newline");
    call(&mut rt, "caml_ml_output", &[oc, text, int(0), int(33)])?;
    call(&mut rt, "caml_ml_output_char", &[oc, int(b'\n' as i64)])?;
    call(&mut rt, "caml_ml_output_int", &[oc, int(-2)])?;
    assert_eq!(call(&mut rt, "caml_ml_pos_out", &[oc])?, int(38));
    let s = rt.string(b"a marshalled string");
    let pair = rt.tuple(&[int(42), s]);
    call(&mut rt, "caml_output_value", &[oc, pair, int(0)])?;
    // Out channels: oc, the most recent
    let l = call(&mut rt, "caml_ml_out_channels_list", &[Value::UNIT])?;
    assert_eq!(rt.list_elements(l).len(), 1);
    call(&mut rt, "caml_ml_flush", &[oc])?;
    call(&mut rt, "caml_ml_close_channel", &[oc])?;
    // Writing to a closed channel: Sys_error
    assert_eq!(
        call(&mut rt, "caml_ml_output_char", &[oc, int(0)]),
        Err(Fail::SysError("Bad file descriptor".into()))
    );
    call(&mut rt, "caml_ml_flush", &[oc])?;
    call(&mut rt, "caml_ml_close_channel", &[oc])?;

    // Open_rdonly
    let flags = rt.list(&[int(0)]);
    let fd = call(&mut rt, "caml_sys_open", &[path_v, flags, int(0)])?;
    let ic = call(&mut rt, "caml_ml_open_descriptor_in", &[fd])?;
    assert_eq!(call(&mut rt, "caml_ml_input_scan_line", &[ic])?, int(11));
    let buf = call(&mut rt, "caml_create_bytes", &[int(11)])?;
    assert_eq!(call(&mut rt, "caml_ml_input", &[ic, buf, int(0), int(11)])?, int(11));
    assert_eq!(rt.heap.bytes(buf), b"first line\n");
    assert_eq!(call(&mut rt, "caml_ml_input_char", &[ic])?, int(b's' as i64));
    assert_eq!(call(&mut rt, "caml_ml_pos_in", &[ic])?, int(12));
    call(&mut rt, "caml_ml_seek_in", &[ic, int(23)])?;
    assert_eq!(call(&mut rt, "caml_ml_input_scan_line", &[ic])?, int(11));
    call(&mut rt, "caml_ml_seek_in", &[ic, int(34)])?;
    assert_eq!(call(&mut rt, "caml_ml_input_int", &[ic])?, int(-2));
    let v = call(&mut rt, "caml_input_value", &[ic])?;
    assert_eq!(rt.heap.field(v, 0), int(42));
    assert_eq!(rt.heap.bytes(rt.heap.field(v, 1)), b"a marshalled string");
    assert_eq!(call(&mut rt, "caml_input_value", &[ic]), Err(Fail::EndOfFile));
    assert_eq!(call(&mut rt, "caml_ml_input_char", &[ic]), Err(Fail::EndOfFile));
    // At the end of the file: no line
    let size = call(&mut rt, "caml_ml_channel_size", &[ic])?;
    assert_eq!(call(&mut rt, "caml_ml_pos_in", &[ic])?, size);
    assert_eq!(call(&mut rt, "caml_ml_input_scan_line", &[ic])?, int(0));
    call(&mut rt, "caml_ml_close_channel", &[ic])?;

    // Sys
    let exists = call(&mut rt, "caml_sys_file_exists", &[path_v])?;
    assert_eq!(exists, Value::TRUE);
    let dir_v = rt.string(dir.to_str().unwrap().as_bytes());
    let names = call(&mut rt, "caml_sys_read_directory", &[dir_v])?;
    assert_eq!(rt.heap.wosize(names), 1);
    call(&mut rt, "caml_sys_remove", &[path_v])?;
    let msg = format!("{}: No such file or directory", path.to_str().unwrap());
    assert_eq!(call(&mut rt, "caml_sys_remove", &[path_v]), Err(Fail::SysError(msg)));
    assert_eq!(call(&mut rt, "caml_sys_is_directory", &[dir_v])?, Value::TRUE);
    call(&mut rt, "caml_sys_rmdir", &[dir_v])?;
    Ok(())
}
