//! The exceptions the runtime raises (runtime/fail.c), as Rust errors: the
//! interpreter turns them into OCaml's predefined exceptions.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// Failure msg (caml_failwith)
    Failure(String),
    /// Invalid_argument msg (caml_invalid_argument)
    InvalidArgument(String),
    /// Out_of_memory (caml_raise_out_of_memory)
    OutOfMemory,
}

pub type Res<T> = Result<T, Fail>;

pub fn failwith<T>(msg: impl Into<String>) -> Res<T> {
    Err(Fail::Failure(msg.into()))
}

pub fn invalid_argument<T>(msg: impl Into<String>) -> Res<T> {
    Err(Fail::InvalidArgument(msg.into()))
}
