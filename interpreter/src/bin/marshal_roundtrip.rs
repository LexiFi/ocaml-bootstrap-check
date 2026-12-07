//! marshal_roundtrip FILE...: reads every value marshalled in the given
//! .cmi files, .cmo files and bytecode executables (their DATA, CRCS
//! and SYMB sections) with input_value, writes it back with
//! output_value, and checks that the bytes are those of the file: a test
//! of intern.rs and extern.rs on what the compiler writes.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use interpreter::runtime::alloc::Heap;
use interpreter::runtime::r#extern::{Flags, output_value_to_bytes};
use interpreter::runtime::intern::{input_val_from_bytes, total_size};

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

/// Reads the value at `ofs`, writes it back, compares. Returns the size of
/// the marshalled data.
fn roundtrip(heap: &mut Heap, data: &[u8], ofs: usize) -> Result<usize, String> {
    let size = total_size(data, ofs).map_err(|e| format!("at {ofs}: {e:?}"))?;
    let v = input_val_from_bytes(heap, data, ofs, None).map_err(|e| format!("at {ofs}: input: {e:?}"))?;
    let out = output_value_to_bytes(heap, v, Flags::default()).map_err(|e| format!("at {ofs}: output: {e:?}"))?;
    let orig = &data[ofs..ofs + size];
    if out != orig {
        let first = out.iter().zip(orig).position(|(a, b)| a != b).unwrap_or(out.len().min(orig.len()));
        return Err(format!(
            "at {ofs}: {} bytes written for {} read, first difference at byte {first}",
            out.len(),
            orig.len()
        ));
    }
    Ok(size)
}

/// The values one after the other from `start` to `end`.
fn sequence(heap: &mut Heap, data: &[u8], start: usize, end: usize) -> Result<usize, String> {
    let (mut ofs, mut n) = (start, 0);
    while ofs < end {
        ofs += roundtrip(heap, data, ofs)?;
        n += 1;
    }
    Ok(n)
}

fn check(path: &str) -> Result<usize, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut heap = Heap::new();
    if data.starts_with(b"Caml1999I") {
        // .cmi: the magic number, then the values
        return sequence(&mut heap, &data, 12, data.len());
    }
    if data.starts_with(b"Caml1999O") {
        // .cmo: the magic number, the position of the compilation unit, the
        // code, the debugging information if any, the compilation unit
        let pos_compunit = be32(&data, 12);
        let n = sequence(&mut heap, &data, pos_compunit, data.len())?;
        // The code size is field 2 of the compilation unit (cu_codesize),
        // the debugging information follows the code
        let cu = input_val_from_bytes(&mut heap, &data, pos_compunit, None).map_err(|e| format!("{e:?}"))?;
        let codesize = heap.field(cu, 2).int() as usize;
        return Ok(n + sequence(&mut heap, &data, 16 + codesize, pos_compunit)?);
    }
    if data.len() >= 16 && data[data.len() - 12..].starts_with(b"Caml1999X") {
        // An executable: the sections, their table, the number of sections
        // and the magic number
        let num_sections = be32(&data, data.len() - 16);
        let toc = data.len() - 16 - 8 * num_sections;
        let lengths: usize = (0..num_sections).map(|i| be32(&data, toc + 8 * i + 4)).sum();
        let mut pos = toc - lengths;
        let mut n = 0;
        for i in 0..num_sections {
            let name = &data[toc + 8 * i..toc + 8 * i + 4];
            let len = be32(&data, toc + 8 * i + 4);
            if name == b"DATA" || name == b"CRCS" || name == b"SYMB" {
                n += sequence(&mut heap, &data, pos, pos + len)?;
            }
            pos += len;
        }
        return Ok(n);
    }
    Err("not a .cmi, .cmo or bytecode executable".into())
}

fn main() -> ExitCode {
    let mut failed = 0;
    let mut values = 0;
    let paths: Vec<String> = std::env::args().skip(1).collect();
    for path in &paths {
        match check(path) {
            Ok(n) => values += n,
            Err(e) => {
                failed += 1;
                eprintln!("{path}: {e}");
            }
        }
    }
    println!("{} files, {values} values identical, {failed} files failed", paths.len());
    if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
