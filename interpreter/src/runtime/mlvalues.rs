//! OCaml values, encoded as in runtime/caml/mlvalues.h (64 bits).

/// A value: the integer n is `(n << 1) | 1`; a block is the address, in
/// the heap (see alloc.rs), of its first field: a multiple of 8, never 0.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Value(pub u64);

impl Value {
    pub const UNIT: Value = Value(1);
    pub const FALSE: Value = Value(1);
    pub const TRUE: Value = Value(3);

    pub const fn of_int(n: i64) -> Value {
        Value(((n as u64) << 1) | 1)
    }

    pub const fn of_bool(b: bool) -> Value {
        if b { Value::TRUE } else { Value::FALSE }
    }

    pub const fn is_int(self) -> bool {
        self.0 & 1 == 1
    }

    pub const fn is_block(self) -> bool {
        self.0 & 1 == 0
    }

    /// The integer (Long_val).
    pub const fn int(self) -> i64 {
        (self.0 as i64) >> 1
    }
}

/// The tags of blocks with a meaning for the runtime.
pub mod tag {
    /// The constructors of variant types (but a few, see
    /// env.rs, Constructor), represented by their names: [name; arg1; ...;
    /// argn], or [name] without arguments. Not a tag of OCaml's runtime.
    pub const BY_NAME: u8 = 243;
    /// The labels of records (the interpreter's representation, see
    /// Runtime::descriptor): a block of strings, in order. Not a tag of
    /// OCaml's runtime.
    pub const LABELS: u8 = 242;
    pub const FORCING: u8 = 244;
    pub const CONT: u8 = 245;
    pub const LAZY: u8 = 246;
    pub const CLOSURE: u8 = 247;
    pub const OBJECT: u8 = 248;
    pub const INFIX: u8 = 249;
    pub const FORWARD: u8 = 250;
    /// Blocks from this tag on hold no values.
    pub const NO_SCAN: u8 = 251;
    pub const ABSTRACT: u8 = 251;
    pub const STRING: u8 = 252;
    pub const DOUBLE: u8 = 253;
    pub const DOUBLE_ARRAY: u8 = 254;
    pub const CUSTOM: u8 = 255;
}

/// Block headers: the size in words from bit 10, the tag in bits 0-7. The
/// heap stores no color (bits 8-9): there is no garbage collector.
pub mod header {
    pub const fn make(wosize: u64, tag: u8) -> u64 {
        (wosize << 10) | tag as u64
    }

    pub const fn wosize(hd: u64) -> u64 {
        hd >> 10
    }

    pub const fn tag(hd: u64) -> u8 {
        hd as u8
    }

    /// The color of the headers that output_value writes.
    pub const NOT_MARKABLE: u64 = 3 << 8;

    pub const MAX_WOSIZE: u64 = (1 << 54) - 1;
}

/// The information word of a closure (field 1): its arity, and where its
/// environment starts (runtime/caml/mlvalues.h, 64 bits).
pub mod closinfo {
    pub const fn arity(info: u64) -> i64 {
        (info as i64) >> 56
    }

    pub const fn start_env(info: u64) -> u64 {
        (info << 8) >> 9
    }

    pub const fn make(arity: i64, delta: u64) -> u64 {
        ((arity as u64) << 56) + (delta << 1) + 1
    }
}
