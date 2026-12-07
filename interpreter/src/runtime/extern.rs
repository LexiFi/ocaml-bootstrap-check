//! output_value: a port of runtime/extern.c (Marshal.to_string,
//! Marshal.to_channel). The bytes must be exactly OCaml's: the compiler
//! writes .cmi, .cmo and executables with it.
//!
//! The C records the objects already written in a hash table keyed by
//! their address, to share them; here, a HashMap keyed by the value. Only
//! the positions it gives end up in the output, not the table's layout.

use std::collections::HashMap;

use crate::runtime::Runtime;
use crate::runtime::alloc::Heap;
use crate::runtime::fail::{Fail, Res, failwith, invalid_argument};
use crate::runtime::mlvalues::{Value, closinfo, header, tag};

// The codes of the format (runtime/caml/intext.h)
pub const INTEXT_MAGIC_NUMBER_SMALL: u32 = 0x8495A6BE;
pub const INTEXT_MAGIC_NUMBER_BIG: u32 = 0x8495A6BF;
pub const INTEXT_MAGIC_NUMBER_COMPRESSED: u32 = 0x8495A6BD;
pub const PREFIX_SMALL_BLOCK: u8 = 0x80;
pub const PREFIX_SMALL_INT: u8 = 0x40;
pub const PREFIX_SMALL_STRING: u8 = 0x20;
pub const CODE_INT8: u8 = 0x0;
pub const CODE_INT16: u8 = 0x1;
pub const CODE_INT32: u8 = 0x2;
pub const CODE_INT64: u8 = 0x3;
pub const CODE_SHARED8: u8 = 0x4;
pub const CODE_SHARED16: u8 = 0x5;
pub const CODE_SHARED32: u8 = 0x6;
pub const CODE_SHARED64: u8 = 0x14;
pub const CODE_BLOCK32: u8 = 0x8;
pub const CODE_BLOCK64: u8 = 0x13;
pub const CODE_STRING8: u8 = 0x9;
pub const CODE_STRING32: u8 = 0xA;
pub const CODE_STRING64: u8 = 0x15;
pub const CODE_DOUBLE_BIG: u8 = 0xB;
pub const CODE_DOUBLE_LITTLE: u8 = 0xC;
pub const CODE_DOUBLE_ARRAY8_BIG: u8 = 0xD;
pub const CODE_DOUBLE_ARRAY8_LITTLE: u8 = 0xE;
pub const CODE_DOUBLE_ARRAY32_BIG: u8 = 0xF;
pub const CODE_DOUBLE_ARRAY32_LITTLE: u8 = 0x7;
pub const CODE_DOUBLE_ARRAY64_BIG: u8 = 0x16;
pub const CODE_DOUBLE_ARRAY64_LITTLE: u8 = 0x17;
pub const CODE_CODEPOINTER: u8 = 0x10;
pub const CODE_INFIXPOINTER: u8 = 0x11;
pub const OLD_CODE_CUSTOM: u8 = 0x12;
pub const CODE_CUSTOM_LEN: u8 = 0x18;
pub const CODE_CUSTOM_FIXED: u8 = 0x19;

/// The flags of Marshal (extern_flags), in the order of their constructors.
#[derive(Clone, Copy, Default, Debug)]
pub struct Flags {
    pub no_sharing: bool,
    pub closures: bool,
    pub compat_32: bool,
}

impl Flags {
    /// The flags of an OCaml list of constant constructors
    /// (caml_convert_flag_list), of Marshal.extern_flags (or of
    /// Compression.extern_flags, the same with Compression).
    pub fn of_list(rt: &Runtime, mut l: Value) -> Flags {
        const NAMES: &[&str] = &["No_sharing", "Closures", "Compat_32", "Compression"];
        let mut flags = Flags::default();
        while l.is_block() {
            match rt.constant_index(rt.heap.field(l, 0), NAMES) {
                0 => flags.no_sharing = true,
                1 => flags.closures = true,
                2 => flags.compat_32 = true,
                // Compression: ignored, as by an OCaml without zstd (the
                // bootstrap's)
                _ => {}
            }
            l = rt.heap.field(l, 1);
        }
        flags
    }
}

/// The largest stack: the C starts with 256 items, doubles the size, and
/// gives up when the new size would reach 100 * 1024 * 1024.
const STACK_MAX: usize = 64 * 1024 * 1024;

struct State<'h> {
    heap: &'h Heap,
    flags: Flags,
    /// The number of objects written so far (with sharing)
    obj_counter: u64,
    /// The size in words of the value read back on 32 and 64 bits
    size_32: u64,
    size_64: u64,
    /// The objects already written, and their numbers
    positions: HashMap<Value, u64>,
    out: Vec<u8>,
}

impl State<'_> {
    fn writebyte(&mut self, c: u8) {
        self.out.push(c);
    }

    fn writecode8(&mut self, code: u8, val: i64) {
        self.out.push(code);
        self.out.push(val as u8);
    }

    fn writecode16(&mut self, code: u8, val: i64) {
        self.out.push(code);
        self.out.extend_from_slice(&(val as u16).to_be_bytes());
    }

    fn writecode32(&mut self, code: u8, val: i64) {
        self.out.push(code);
        self.out.extend_from_slice(&(val as u32).to_be_bytes());
    }

    fn writecode64(&mut self, code: u8, val: i64) {
        self.out.push(code);
        self.out.extend_from_slice(&val.to_be_bytes());
    }

    fn extern_int(&mut self, n: i64) -> Res<()> {
        if (0..0x40).contains(&n) {
            self.writebyte(PREFIX_SMALL_INT + n as u8);
        } else if (-(1 << 7)..(1 << 7)).contains(&n) {
            self.writecode8(CODE_INT8, n);
        } else if (-(1 << 15)..(1 << 15)).contains(&n) {
            self.writecode16(CODE_INT16, n);
        } else if !(-(1 << 30)..(1 << 30)).contains(&n) {
            if self.flags.compat_32 {
                return failwith("output_value: integer cannot be read back on 32-bit platform");
            }
            self.writecode64(CODE_INT64, n);
        } else {
            self.writecode32(CODE_INT32, n);
        }
        Ok(())
    }

    /// A reference to the object written `d` objects ago (or number d).
    fn extern_shared_reference(&mut self, d: u64) {
        if d < 0x100 {
            self.writecode8(CODE_SHARED8, d as i64);
        } else if d < 0x10000 {
            self.writecode16(CODE_SHARED16, d as i64);
        } else if d >= 1 << 32 {
            self.writecode64(CODE_SHARED64, d as i64);
        } else {
            self.writecode32(CODE_SHARED32, d as i64);
        }
    }

    fn extern_header(&mut self, sz: u64, tag: u8) -> Res<()> {
        if tag < 16 && sz < 8 {
            self.writebyte(PREFIX_SMALL_BLOCK + tag + ((sz as u8) << 4));
        } else {
            let hd = header::make(sz, tag) | header::NOT_MARKABLE;
            if sz > 0x3FFFFF && self.flags.compat_32 {
                return failwith("output_value: array cannot be read back on 32-bit platform");
            }
            if hd < 1 << 32 {
                self.writecode32(CODE_BLOCK32, hd as i64);
            } else {
                self.writecode64(CODE_BLOCK64, hd as i64);
            }
        }
        Ok(())
    }

    fn extern_string(&mut self, v: Value) -> Res<()> {
        let len = self.heap.string_length(v) as u64;
        if len < 0x20 {
            self.writebyte(PREFIX_SMALL_STRING + len as u8);
        } else if len < 0x100 {
            self.writecode8(CODE_STRING8, len as i64);
        } else {
            if len > 0xFFFFFB && self.flags.compat_32 {
                return failwith("output_value: string cannot be read back on 32-bit platform");
            }
            if len < 1 << 32 {
                self.writecode32(CODE_STRING32, len as i64);
            } else {
                self.writecode64(CODE_STRING64, len as i64);
            }
        }
        self.out.extend_from_slice(self.heap.bytes(v));
        Ok(())
    }

    fn extern_double(&mut self, v: Value) {
        self.writebyte(CODE_DOUBLE_LITTLE);
        self.out.extend_from_slice(&self.heap.raw_field(v, 0).to_le_bytes());
    }

    fn extern_double_array(&mut self, v: Value, nfloats: u64) -> Res<()> {
        if nfloats < 0x100 {
            self.writecode8(CODE_DOUBLE_ARRAY8_LITTLE, nfloats as i64);
        } else {
            if nfloats > 0x1FFFFF && self.flags.compat_32 {
                return failwith("output_value: float array cannot be read back on 32-bit platform");
            }
            if nfloats < 1 << 32 {
                self.writecode32(CODE_DOUBLE_ARRAY32_LITTLE, nfloats as i64);
            } else {
                self.writecode64(CODE_DOUBLE_ARRAY64_LITTLE, nfloats as i64);
            }
        }
        for i in 0..nfloats as usize {
            self.out.extend_from_slice(&self.heap.raw_field(v, i).to_le_bytes());
        }
        Ok(())
    }

    /// Writes a custom block, returns the sizes of its data on 32 and 64
    /// bits.
    fn extern_custom(&mut self, v: Value) -> (u64, u64) {
        let ops = self.heap.custom_ops(v);
        let ident = ops.identifier().as_bytes();
        match ops.fixed_length() {
            None => {
                self.writebyte(CODE_CUSTOM_LEN);
                self.out.extend_from_slice(ident);
                self.out.push(0);
                // 12 bytes for the lengths (sz_32 and sz_64), before the data
                let size_header = self.out.len();
                self.out.extend_from_slice(&[0; 12]);
                let (sz_32, sz_64) = ops.serialize(self.heap, v, &mut self.out);
                self.out[size_header..size_header + 4].copy_from_slice(&(sz_32 as u32).to_be_bytes());
                self.out[size_header + 4..size_header + 12].copy_from_slice(&sz_64.to_be_bytes());
                (sz_32, sz_64)
            }
            Some(fixed) => {
                self.writebyte(CODE_CUSTOM_FIXED);
                self.out.extend_from_slice(ident);
                self.out.push(0);
                let sizes = ops.serialize(self.heap, v, &mut self.out);
                assert_eq!(sizes, fixed, "output_value: incorrect fixed sizes specified by {}", ops.identifier());
                sizes
            }
        }
    }

    /// Code pointers: those of the interpreter's closures are in
    /// no code fragment with a digest.
    fn extern_code_pointer(&mut self) -> Res<()> {
        if !self.flags.closures {
            return invalid_argument("output_value: functional value");
        }
        invalid_argument("output_value: private function")
    }

    /// The part of a closure before its environment; returns where the
    /// environment starts.
    fn extern_closure_up_to_env(&mut self, v: Value) -> Res<usize> {
        let startenv = closinfo::start_env(self.heap.raw_field(v, 1)) as usize;
        let mut i = 0;
        loop {
            // The infix header
            if i > 0 {
                self.extern_int(self.heap.field(v, i).int())?;
                i += 1;
            }
            // The default entry point
            self.extern_code_pointer()?;
            i += 1;
            // The closure info
            let info = self.heap.raw_field(v, i);
            i += 1;
            self.extern_int(Value(info).int())?;
            // The direct entry point if the arity is neither 0 nor 1
            let arity = closinfo::arity(info);
            if arity != 0 && arity != 1 {
                self.extern_code_pointer()?;
                i += 1;
            }
            if i >= startenv {
                break;
            }
        }
        Ok(startenv)
    }

    /// The object v, already written: its number (in `pos`).
    fn lookup_position(&self, v: Value) -> Option<u64> {
        self.positions.get(&v).copied()
    }

    fn record_location(&mut self, v: Value) {
        if self.flags.no_sharing {
            return;
        }
        self.positions.insert(v, self.obj_counter);
        self.obj_counter += 1;
    }

    /// Writes v: the C's extern_rec, with an explicit stack of the blocks
    /// whose remaining fields are to write (block, next field, count).
    fn extern_rec(&mut self, mut v: Value) -> Res<()> {
        let heap = self.heap;
        let mut stack: Vec<(Value, usize, usize)> = Vec::new();
        'write: loop {
            'next_item: {
                if v.is_int() {
                    self.extern_int(v.int())?;
                    break 'next_item;
                }
                let hd = heap.header(v);
                let tag = header::tag(hd);
                let sz = header::wosize(hd);
                if tag == tag::FORWARD {
                    let f = heap.field(v, 0);
                    // (FLAT_FLOAT_ARRAY: Double_tag too)
                    let keep =
                        f.is_block() && matches!(heap.tag(f), tag::FORWARD | tag::LAZY | tag::FORCING | tag::DOUBLE);
                    if !keep {
                        v = f;
                        continue 'write;
                    }
                }
                // Atoms are not allocated in the output, and are shared
                if sz == 0 {
                    self.extern_header(0, tag)?;
                    break 'next_item;
                }
                // Already written?
                if !self.flags.no_sharing
                    && let Some(pos) = self.lookup_position(v)
                {
                    // #4056: absolute references compress better
                    self.extern_shared_reference(self.obj_counter - pos);
                    break 'next_item;
                }
                // The contents of the object
                match tag {
                    tag::STRING => {
                        let len = heap.string_length(v) as u64;
                        self.extern_string(v)?;
                        self.size_32 += 1 + (len + 4) / 4;
                        self.size_64 += 1 + (len + 8) / 8;
                        self.record_location(v);
                    }
                    tag::DOUBLE => {
                        self.extern_double(v);
                        self.size_32 += 1 + 2;
                        self.size_64 += 1 + 1;
                        self.record_location(v);
                    }
                    tag::DOUBLE_ARRAY => {
                        let nfloats = sz;
                        self.extern_double_array(v, nfloats)?;
                        self.size_32 += 1 + nfloats * 2;
                        self.size_64 += 1 + nfloats;
                        self.record_location(v);
                    }
                    tag::ABSTRACT => return invalid_argument("output_value: abstract value (Abstract)"),
                    tag::INFIX => {
                        let offset = 8 * sz;
                        self.writecode32(CODE_INFIXPOINTER, offset as i64);
                        v = Value(v.0 - offset); // PR#5772
                        continue 'write;
                    }
                    tag::CUSTOM => {
                        if !self.heap.custom_ops(v).serializable() {
                            return invalid_argument("output_value: abstract value (Custom)");
                        }
                        let (sz_32, sz_64) = self.extern_custom(v);
                        self.size_32 += 2 + ((sz_32 + 3) >> 2); // header + ops + data
                        self.size_64 += 2 + ((sz_64 + 7) >> 3);
                        self.record_location(v);
                    }
                    tag::CLOSURE => {
                        self.extern_header(sz, tag)?;
                        self.size_32 += 1 + sz;
                        self.size_64 += 1 + sz;
                        self.record_location(v);
                        let i = self.extern_closure_up_to_env(v)?;
                        let sz = sz as usize;
                        if i >= sz {
                            break 'next_item;
                        }
                        // Fields i + 1 ... sz - 1 remain to write
                        if i < sz - 1 {
                            if stack.len() + 1 >= STACK_MAX {
                                return Err(Fail::OutOfMemory);
                            }
                            stack.push((v, i + 1, sz - i - 1));
                        }
                        // Continue with the first field of the environment
                        v = heap.field(v, i);
                        continue 'write;
                    }
                    tag::CONT => return invalid_argument("output_value: continuation value"),
                    _ => {
                        self.extern_header(sz, tag)?;
                        self.size_32 += 1 + sz;
                        self.size_64 += 1 + sz;
                        self.record_location(v);
                        // Fields 1 ... sz - 1 remain to write
                        if sz > 1 {
                            if stack.len() + 1 >= STACK_MAX {
                                return Err(Fail::OutOfMemory);
                            }
                            stack.push((v, 1, sz as usize - 1));
                        }
                        // Continue with the first field
                        v = heap.field(v, 0);
                        continue 'write;
                    }
                }
            }
            // next_item: pop one more item to write, if any
            let Some(top) = stack.last_mut() else {
                return Ok(());
            };
            v = heap.field(top.0, top.1);
            top.1 += 1;
            top.2 -= 1;
            if top.2 == 0 {
                stack.pop();
            }
        }
    }
}

/// The header and the data of the marshalled v (extern_value).
pub fn extern_value(heap: &Heap, v: Value, flags: Flags) -> Res<(Vec<u8>, Vec<u8>)> {
    let mut s =
        State { heap, flags, obj_counter: 0, size_32: 0, size_64: 0, positions: HashMap::new(), out: Vec::new() };
    s.extern_rec(v)?;
    let res_len = s.out.len() as u64;
    let mut header = Vec::with_capacity(32);
    if res_len >= 1 << 32 || s.size_32 >= 1 << 32 || s.size_64 >= 1 << 32 {
        // Too big for the small header format
        if flags.compat_32 {
            return failwith("output_value: object too big to be read back on 32-bit platform");
        }
        header.extend_from_slice(&INTEXT_MAGIC_NUMBER_BIG.to_be_bytes());
        header.extend_from_slice(&0u32.to_be_bytes());
        header.extend_from_slice(&res_len.to_be_bytes());
        header.extend_from_slice(&s.obj_counter.to_be_bytes());
        header.extend_from_slice(&s.size_64.to_be_bytes());
    } else {
        header.extend_from_slice(&INTEXT_MAGIC_NUMBER_SMALL.to_be_bytes());
        header.extend_from_slice(&(res_len as u32).to_be_bytes());
        header.extend_from_slice(&(s.obj_counter as u32).to_be_bytes());
        header.extend_from_slice(&(s.size_32 as u32).to_be_bytes());
        header.extend_from_slice(&(s.size_64 as u32).to_be_bytes());
    }
    Ok((header, s.out))
}

/// Marshal.to_bytes (caml_output_value_to_bytes): the header and the data.
pub fn output_value_to_bytes(heap: &Heap, v: Value, flags: Flags) -> Res<Vec<u8>> {
    let (mut header, data) = extern_value(heap, v, flags)?;
    header.extend_from_slice(&data);
    Ok(header)
}
