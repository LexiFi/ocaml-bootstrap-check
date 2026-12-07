//! Sys: a port of runtime/sys.c (files, the environment, the command
//! line, the configuration), and the signal numbers of signals.c, for
//! Linux on x86-64 or arm64.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::runtime::fail::errno::{self, EINVAL, ENOENT};
use crate::runtime::fail::{Fail, Res, sys_io_error};
use crate::runtime::mlvalues::Value;
use crate::runtime::{Prim, Runtime};

/// A path, if it has no NUL (caml_sys_check_path: ENOENT otherwise).
fn path(rt: &Runtime, v: Value) -> Res<Vec<u8>> {
    let p = rt.bytes_of(v);
    if p.contains(&0) {
        return sys_io_error(Some(&p), &errno::error(ENOENT));
    }
    Ok(p)
}

fn os(p: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(p))
}

/// The constructors of Stdlib.open_flag, in the order of the declaration.
const OPEN_FLAGS: &[&str] = &[
    "Open_rdonly",
    "Open_wronly",
    "Open_append",
    "Open_creat",
    "Open_trunc",
    "Open_excl",
    "Open_binary",
    "Open_text",
    "Open_nonblock",
];

/// caml_sys_open(path, flags, perm).
fn sys_open(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let p = path(rt, a[0])?;
    let mut flags = [false; 9];
    for f in rt.list_elements(a[1]) {
        flags[rt.constant_index(f, OPEN_FLAGS)] = true;
    }
    let [_rdonly, wronly, append, creat, trunc, excl, _binary, _text, nonblock] = flags;
    let mode = a[2].int() as u32;
    // (O_RDONLY is 0: with O_WRONLY, O_WRONLY)
    let r = if wronly {
        let mut o = OpenOptions::new();
        o.write(true).append(append).truncate(trunc).mode(mode);
        if creat && excl {
            o.create_new(true);
        } else {
            o.create(creat);
        }
        // O_NONBLOCK (O_CLOEXEC is std's default)
        o.custom_flags(if nonblock { 0o4000 } else { 0 });
        o.open(os(&p))
    } else {
        open_readonly(&p, creat, excl, trunc, mode)
    };
    match r {
        Ok(f) => Ok(Value::of_int(rt.io.add_fd(f))),
        Err(e) => sys_io_error(Some(&p), &e),
    }
}

/// open(2) with O_RDONLY, and maybe O_CREAT, O_EXCL or O_TRUNC, which
/// std's OpenOptions does not allow without write access: creates or
/// truncates the file first, if asked, then opens it for reading.
fn open_readonly(p: &[u8], creat: bool, excl: bool, trunc: bool, mode: u32) -> io::Result<fs::File> {
    if creat || trunc {
        let mut o = OpenOptions::new();
        o.write(true).truncate(trunc).mode(mode);
        if creat && excl {
            o.create_new(true);
        } else {
            o.create(creat);
        }
        o.open(os(p))?;
    }
    OpenOptions::new().read(true).open(os(p))
}

/// stat(2): the metadata, following links.
fn stat(p: &[u8]) -> io::Result<fs::Metadata> {
    if p.contains(&0) {
        return Err(errno::error(ENOENT));
    }
    fs::metadata(os(p))
}

fn file_kind(rt: &mut Runtime, a: &[Value], test: fn(&fs::Metadata) -> bool) -> Res<Value> {
    let p = rt.bytes_of(a[0]);
    match stat(&p) {
        Ok(m) => Ok(Value::of_bool(test(&m))),
        Err(e) => sys_io_error(Some(&p), &e),
    }
}

/// A primitive on a path that returns unit (remove, rmdir, chdir...).
fn path_op(rt: &mut Runtime, v: Value, op: impl FnOnce(&Path) -> io::Result<()>) -> Res<Value> {
    let p = path(rt, v)?;
    match op(os(&p)) {
        Ok(()) => Ok(Value::UNIT),
        Err(e) => sys_io_error(Some(&p), &e),
    }
}

/// getenv: None for a name that is empty or has a NUL or a '='.
fn getenv(rt: &Runtime, v: Value) -> Option<Vec<u8>> {
    let var = rt.heap.bytes(v);
    if var.is_empty() || var.contains(&0) || var.contains(&b'=') {
        return None;
    }
    std::env::var_os(OsStr::from_bytes(var)).map(|s| s.into_vec())
}

/// caml_sys_system_command: sh -c command, its exit code (255 if killed).
fn system_command(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let cmd = rt.bytes_of(a[0]);
    if cmd.contains(&0) {
        return sys_io_error(Some(&cmd), &errno::error(EINVAL));
    }
    match std::process::Command::new("/bin/sh").arg("-c").arg(OsStr::from_bytes(&cmd)).status() {
        Ok(status) => Ok(Value::of_int(status.code().unwrap_or(255) as i64)),
        Err(e) => sys_io_error(Some(&cmd), &e),
    }
}

/// The processor time of the process (and of its children), from
/// /proc/self/stat: getrusage would take libc.
fn process_time(include_children: bool) -> f64 {
    let Ok(stat) = fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    // The fields after the command name, which is in parentheses: utime,
    // stime, cutime and cstime are fields 14 to 17, in clock ticks
    let Some(rest) = stat.rfind(')').map(|i| &stat[i + 2..]) else {
        return 0.0;
    };
    let fields: Vec<f64> = rest.split(' ').map(|f| f.parse().unwrap_or(0.0)).collect();
    let field = |n: usize| fields.get(n - 3).copied().unwrap_or(0.0);
    let ticks = field(14) + field(15) + if include_children { field(16) + field(17) } else { 0.0 };
    // (sysconf(_SC_CLK_TCK): 100 on Linux)
    ticks / 100.0
}

/// caml_unix_random_seed: 12 bytes of /dev/urandom, last first.
fn random_seed(rt: &mut Runtime, _: &[Value]) -> Res<Value> {
    let mut data: Vec<Value> = Vec::new();
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        let mut buf = [0u8; 12];
        if io::Read::read_exact(&mut f, &mut buf).is_ok() {
            data = buf.iter().rev().map(|&b| Value::of_int(b as i64)).collect();
        }
    }
    if data.is_empty() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        data.push(Value::of_int(now.subsec_micros() as i64));
        data.push(Value::of_int(now.as_secs() as i64));
        data.push(Value::of_int(std::process::id() as i64));
    }
    Ok(rt.tuple(&data))
}

pub const PRIMITIVES: &[&[(&str, Prim)]] = &[&[
    ("caml_sys_exit", |_, a| Err(Fail::Exit(a[0].int() as i32))),
    ("caml_sys_open", sys_open),
    ("caml_sys_close", |rt, a| match rt.io.close_fd(a[0].int()) {
        Ok(()) => Ok(Value::UNIT),
        Err(e) => Err(e.into()),
    }),
    ("caml_sys_file_exists", |rt, a| Ok(Value::of_bool(stat(rt.heap.bytes(a[0])).is_ok()))),
    ("caml_sys_is_regular_file", |rt, a| file_kind(rt, a, |m| m.is_file())),
    ("caml_sys_remove", |rt, a| path_op(rt, a[0], |p| fs::remove_file(p))),
    ("caml_sys_rename", |rt, a| {
        let (old, new) = (path(rt, a[0])?, path(rt, a[1])?);
        match fs::rename(os(&old), os(&new)) {
            Ok(()) => Ok(Value::UNIT),
            Err(e) => Err(e.into()),
        }
    }),
    ("caml_sys_getcwd", |rt, _| match std::env::current_dir() {
        Ok(d) => Ok(rt.string(d.as_os_str().as_bytes())),
        Err(e) => Err(e.into()),
    }),
    ("caml_sys_read_directory", |rt, a| {
        let p = path(rt, a[0])?;
        let mut names = Vec::new();
        let entries = fs::read_dir(os(&p)).or_else(|e| sys_io_error(Some(&p), &e))?;
        for entry in entries {
            let entry = entry.or_else(|e| sys_io_error(Some(&p), &e))?;
            names.push(entry.file_name().into_vec());
        }
        Ok(rt.string_array(&names))
    }),
    ("caml_sys_getenv", |rt, a| match getenv(rt, a[0]) {
        Some(s) => Ok(rt.string(&s)),
        None => Err(Fail::NotFound),
    }),
    ("caml_sys_getenv_opt", |rt, a| match getenv(rt, a[0]) {
        Some(s) => {
            let s = rt.string(&s);
            Ok(rt.some(s))
        }
        None => Ok(Value::of_int(0)),
    }),
    ("caml_sys_argv", |rt, _| Ok(rt.main_argv)),
    ("caml_sys_executable_name", |rt, _| {
        let exe = rt.executable_name.clone();
        Ok(rt.string(&exe))
    }),
    ("caml_sys_proc_self_exe", |rt, _| match std::env::current_exe() {
        Ok(p) => {
            let s = rt.string(p.as_os_str().as_bytes());
            Ok(rt.some(s))
        }
        Err(_) => Ok(Value::of_int(0)),
    }),
    ("caml_sys_system_command", system_command),
    ("caml_sys_time_include_children", |rt, a| Ok(rt.box_double(process_time(a[0] != Value::FALSE)))),
    ("caml_sys_random_seed", random_seed),
    ("caml_sys_io_buffer_size", |_, _| Ok(Value::of_int(crate::runtime::io::IO_BUFFER_SIZE as i64))),
    ("caml_sys_const_standard_library_default", |rt, _| {
        let s = rt.standard_library_default.clone();
        Ok(rt.string(&s))
    }),
    // (the default, without looking for it relative to the executable)
    ("caml_sys_get_stdlib_dirs", |rt, a| Ok(rt.tuple(&[a[0], Value::of_int(0)]))),
    ("caml_sys_get_config", |rt, _| {
        let os = rt.string(b"Unix");
        Ok(rt.tuple(&[os, Value::of_int(64), Value::FALSE]))
    }),
    ("caml_sys_temp_dir_name", |rt, _| Ok(rt.string(b""))),
]];
