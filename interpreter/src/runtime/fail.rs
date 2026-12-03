//! The exceptions the runtime raises (runtime/fail.c), as Rust errors: the
//! interpreter turns them into OCaml's predefined exceptions. An exception
//! raised by OCaml code is `Raise`, with its value.

use crate::runtime::mlvalues::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// Failure msg (caml_failwith)
    Failure(String),
    /// Invalid_argument msg (caml_invalid_argument)
    InvalidArgument(String),
    /// Out_of_memory (caml_raise_out_of_memory)
    OutOfMemory,
    /// Stack_overflow (caml_raise_stack_overflow)
    StackOverflow,
    /// Not_found (caml_raise_not_found)
    NotFound,
    /// End_of_file (caml_raise_end_of_file)
    EndOfFile,
    /// Division_by_zero (caml_raise_zero_divide)
    DivisionByZero,
    /// Sys_error msg (caml_sys_error)
    SysError(String),
    /// Sys_blocked_io (caml_raise_sys_blocked_io)
    SysBlockedIo,
    /// Not an exception: the program exits with this code (caml_sys_exit),
    /// which no handler can catch.
    Exit(i32),
    /// An OCaml exception (caml_raise): its value.
    Raise(Value),
}

pub type Res<T> = Result<T, Fail>;

pub fn failwith<T>(msg: impl Into<String>) -> Res<T> {
    Err(Fail::Failure(msg.into()))
}

pub fn invalid_argument<T>(msg: impl Into<String>) -> Res<T> {
    Err(Fail::InvalidArgument(msg.into()))
}

/// caml_array_bound_error
pub fn bound_error<T>() -> Res<T> {
    invalid_argument("index out of bounds")
}

pub fn sys_error<T>(msg: impl Into<String>) -> Res<T> {
    Err(Fail::SysError(msg.into()))
}

/// caml_sys_error: "arg: error" (or the error alone), as strerror says it.
pub fn sys_io_error<T>(arg: Option<&[u8]>, err: &std::io::Error) -> Res<T> {
    let msg = strerror(err);
    match arg {
        Some(a) => sys_error(format!("{}: {msg}", String::from_utf8_lossy(a))),
        None => sys_error(msg),
    }
}

/// glibc's strerror for an I/O error (Rust's message adds " (os error N)").
fn strerror(err: &std::io::Error) -> String {
    let s = err.to_string();
    match s.rfind(" (os error ") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// caml_sys_error(NO_ARG)
impl From<std::io::Error> for Fail {
    fn from(err: std::io::Error) -> Fail {
        Fail::SysError(strerror(&err))
    }
}

/// The error numbers the runtime raises itself (Linux's).
pub mod errno {
    pub const ENOENT: i32 = 2;
    pub const EBADF: i32 = 9;
    pub const ENOTDIR: i32 = 20;
    pub const EINVAL: i32 = 22;
    pub const EPIPE: i32 = 32;
    pub const EOVERFLOW: i32 = 75;
    pub const ECONNRESET: i32 = 104;

    pub fn error(code: i32) -> std::io::Error {
        std::io::Error::from_raw_os_error(code)
    }
}
