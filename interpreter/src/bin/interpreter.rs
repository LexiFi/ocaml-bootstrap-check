//! The command line:
//!
//!     interpreter [--stdlib DIR] [--hints FILE] [--argv0 NAME] FILE.ml... [-- ARG...]
//!
//! Runs the program made of the given .ml files, in link order (see
//! driver.rs), with the standard library from the OCaml sources in DIR
//! (default: ocaml/stdlib in the repository). The ARGs are the program's
//! command-line arguments (Sys.argv; --argv0: the program name, by default
//! the last file without .ml). --hints: see disambiguate.rs, load_hints.
//! OCAML_ORACLE and OCAML_ORACLE_LOG (development): see disambiguate.rs.

#![forbid(unsafe_code)]

use std::os::unix::ffi::OsStrExt;

use interpreter::driver::Program;
use interpreter::env::strip_extension;
use interpreter::interp::Interp;
use interpreter::lexer::Bytes;
use interpreter::runtime::Runtime;

/// OCaml programs recurse deeply (e.g. List.map on a long list): the
/// interpreter runs in a thread with a big stack (virtual memory, only
/// used if needed).
const STACK_SIZE: usize = 1 << 30;

fn usage() -> ! {
    eprintln!("usage: interpreter [--stdlib DIR] [--hints FILE] [--argv0 NAME] FILE.ml... [-- ARG...]");
    std::process::exit(2)
}

fn main() {
    let args: Vec<Vec<u8>> = std::env::args_os().skip(1).map(|a| a.as_bytes().to_vec()).collect();
    let mut stdlib: Vec<u8> = concat!(env!("CARGO_MANIFEST_DIR"), "/../ocaml/stdlib").as_bytes().to_vec();
    let mut argv0: Option<Vec<u8>> = None;
    let mut hints: Option<String> = None;
    let mut i = 0;
    while i < args.len() && args[i].starts_with(b"--") && args[i].len() > 2 {
        if i + 1 >= args.len() {
            usage();
        }
        match &args[i][..] {
            b"--stdlib" => stdlib = args[i + 1].clone(),
            b"--hints" => hints = Some(String::from_utf8_lossy(&args[i + 1]).into_owned()),
            b"--argv0" => argv0 = Some(args[i + 1].clone()),
            _ => usage(),
        }
        i += 2;
    }
    let start = i;
    while i < args.len() && args[i] != b"--" {
        i += 1;
    }
    let files: Vec<Vec<u8>> = args[start..i].to_vec();
    if files.is_empty() {
        usage();
    }
    let name = argv0.unwrap_or_else(|| strip_extension(files.last().unwrap()).to_vec());
    let mut argv = vec![name.clone()];
    if i < args.len() {
        argv.extend(args[i + 1..].iter().cloned());
    }
    let thread = std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || {
            // (the interpreter's state, hints included, is per thread)
            if let Some(h) = &hints {
                interpreter::disambiguate::load_hints(h);
            }
            // (development: see disambiguate.rs, the oracle)
            if let Some(o) = std::env::var_os("OCAML_ORACLE") {
                let log = std::env::var("OCAML_ORACLE_LOG").unwrap_or_else(|_| "oracle.log".to_string());
                interpreter::disambiguate::set_oracle(&o.to_string_lossy(), &log);
            }
            let rt = Runtime::new(&argv, &name, &stdlib);
            let mut it = Interp::new(rt);
            it.set_stack_limit(STACK_SIZE);
            let files: Vec<Bytes> = files.iter().map(|f| Bytes::from(&f[..])).collect();
            let program = Program::new(&files, &stdlib);
            it.run_program(program)
        })
        .unwrap_or_else(|_| {
            eprintln!("interpreter: cannot create the interpreter's thread");
            std::process::exit(2)
        });
    let status = thread.join().unwrap_or(2);
    std::process::exit(status);
}
