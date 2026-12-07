//! input_value: a port of runtime/intern.c (Marshal.from_string,
//! input_value): the compiler reads .cmi and .cmo files with it.
//!
//! As in the C, the reading is iterative: a stack of operations says
//! where the next values go (`ReadItems`), and what to do once some are
//! read (refresh an object's identifier, shift an infix pointer, check a
//! closure).

use crate::runtime::Interned;
use crate::runtime::alloc::Heap;
use crate::runtime::custom::CustomOps;
use crate::runtime::r#extern::*;
use crate::runtime::fail::{Fail, Res, failwith};
use crate::runtime::mlvalues::{Value, closinfo, header, tag};

/// The bytes being read.
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

fn invalid_read<T>() -> Res<T> {
    failwith("input_value: invalid read")
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if n > self.data.len() - self.pos {
            return invalid_read();
        }
        let b = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(b)
    }

    pub fn read8u(&mut self) -> Res<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn read8s(&mut self) -> Res<i8> {
        Ok(self.read8u()? as i8)
    }

    pub fn read16u(&mut self) -> Res<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    pub fn read16s(&mut self) -> Res<i16> {
        Ok(self.read16u()? as i16)
    }

    pub fn read32u(&mut self) -> Res<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    pub fn read32s(&mut self) -> Res<i32> {
        Ok(self.read32u()? as i32)
    }

    pub fn read64u(&mut self) -> Res<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    pub fn readblock(&mut self, n: usize) -> Res<&'a [u8]> {
        self.take(n)
    }

    /// A variable-length number (in compressed headers), and whether it
    /// overflowed.
    fn readvlq(&mut self) -> Res<(u64, bool)> {
        let mut c = self.read8u()?;
        let mut n = (c & 0x7F) as u64;
        let mut overflow = false;
        while c & 0x80 != 0 {
            c = self.read8u()?;
            let n7 = n << 7;
            if n != n7 >> 7 {
                overflow = true;
            }
            n = n7 | (c & 0x7F) as u64;
        }
        Ok((n, overflow))
    }
}

/// The header of marshalled data.
pub struct MarshalHeader {
    pub header_len: usize,
    pub data_len: u64,
    pub num_objects: u64,
    pub whsize: u64,
    pub compressed: bool,
}

fn failwith2<T>(fun_name: &str, msg: &str) -> Res<T> {
    failwith(format!("{fun_name}: {msg}"))
}

/// caml_parse_header
pub fn parse_header(r: &mut Reader, fun_name: &str) -> Res<MarshalHeader> {
    match r.read32u()? {
        INTEXT_MAGIC_NUMBER_SMALL => {
            let data_len = r.read32u()? as u64;
            let num_objects = r.read32u()? as u64;
            r.read32u()?;
            let whsize = r.read32u()? as u64;
            Ok(MarshalHeader { header_len: 20, data_len, num_objects, whsize, compressed: false })
        }
        INTEXT_MAGIC_NUMBER_BIG => {
            r.read32u()?;
            let data_len = r.read64u()?;
            let num_objects = r.read64u()?;
            let whsize = r.read64u()?;
            Ok(MarshalHeader { header_len: 32, data_len, num_objects, whsize, compressed: false })
        }
        INTEXT_MAGIC_NUMBER_COMPRESSED => {
            let header_len = (r.read8u()? & 0x3F) as usize;
            let (data_len, o1) = r.readvlq()?;
            let (_uncompressed_data_len, o2) = r.readvlq()?;
            let (num_objects, o3) = r.readvlq()?;
            r.readvlq()?;
            let (whsize, o4) = r.readvlq()?;
            if o1 || o2 || o3 || o4 {
                return failwith2(fun_name, "object too large to be read back on this platform");
            }
            Ok(MarshalHeader { header_len, data_len, num_objects, whsize, compressed: true })
        }
        _ => failwith2(fun_name, "bad object"),
    }
}

/// Where a value read goes: the result, or a field of a block.
#[derive(Clone, Copy)]
enum Dest {
    Root,
    Field(Value, usize),
}

enum Op {
    /// Read `count` values into the fields of `base` from `index` (or into
    /// the result); code pointers are allowed in closures.
    ReadItems { base: Option<Value>, index: usize, count: usize, code_pointers: bool },
    /// Give the object a fresh identifier (unless it is a predefined
    /// exception)
    FreshOid(Value),
    /// Shift the pointer at `dest` by `ofs` bytes (an infix pointer)
    Shift { dest: Dest, ofs: u64 },
    /// Check that the closure is well formed
    CheckClosure(Value),
    /// Take the shared constructor or descriptor (see Interned) for the
    /// block v at `dest`, the object `index` of the table
    Intern { dest: Dest, v: Value, index: Option<usize> },
}

struct State<'a, 'h> {
    heap: &'h mut Heap,
    r: Reader<'a>,
    fun_name: &'a str,
    /// The objects read so far, for shared references (None if there are
    /// none: no table)
    obj_table: Option<Vec<Value>>,
    num_objects: u64,
    root: Value,
    /// the shared values, to take for those read (see Op::Intern)
    interned: Option<&'h mut Interned>,
}

impl State<'_, '_> {
    fn set(&mut self, dest: Dest, v: Value) {
        match dest {
            Dest::Root => self.root = v,
            Dest::Field(b, i) => self.heap.set_field(b, i, v),
        }
    }

    fn get(&self, dest: Dest) -> Value {
        match dest {
            Dest::Root => self.root,
            Dest::Field(b, i) => self.heap.field(b, i),
        }
    }

    fn record_obj(&mut self, v: Value) -> Res<()> {
        if let Some(table) = &mut self.obj_table {
            if table.len() as u64 >= self.num_objects {
                return failwith("input_value: too many objects");
            }
            table.push(v);
        }
        Ok(())
    }

    fn fail<T>(&self, msg: &str) -> Res<T> {
        failwith2(self.fun_name, msg)
    }

    /// intern_rec: reads one value into the result.
    fn intern_rec(&mut self) -> Res<()> {
        let mut stack = vec![Op::ReadItems { base: None, index: 0, count: 1, code_pointers: false }];
        while let Some(op) = stack.last_mut() {
            let (dest, code_pointers) = match op {
                Op::FreshOid(v) => {
                    let v = *v;
                    stack.pop();
                    // (not for predefined exceptions)
                    if self.heap.field(v, 1).int() >= 0 {
                        let id = self.heap.fresh_oo_id();
                        self.heap.set_field(v, 1, Value::of_int(id));
                    }
                    continue;
                }
                Op::Shift { dest, ofs } => {
                    let (dest, ofs) = (*dest, *ofs);
                    stack.pop();
                    let v = self.get(dest);
                    let ok = v.is_block()
                        && ofs % 8 == 0
                        && ofs < 8 * self.heap.wosize(v) as u64
                        && self.heap.tag(Value(v.0 + ofs)) == tag::INFIX
                        && 8 * self.heap.wosize(Value(v.0 + ofs)) as u64 == ofs;
                    if !ok {
                        return self.fail("bad infix offset");
                    }
                    self.set(dest, Value(v.0 + ofs));
                    continue;
                }
                Op::Intern { dest, v, index } => {
                    let (dest, v, index) = (*dest, *v, *index);
                    stack.pop();
                    let w = self.interned_value(v);
                    if w != v {
                        self.set(dest, w);
                        if let (Some(i), Some(table)) = (index, &mut self.obj_table) {
                            table[i] = w;
                        }
                    }
                    continue;
                }
                Op::CheckClosure(v) => {
                    let v = *v;
                    stack.pop();
                    if !well_formed_closure(self.heap, v) {
                        return self.fail("ill-formed function closure");
                    }
                    continue;
                }
                Op::ReadItems { base, index, count, code_pointers } => {
                    let dest = match base {
                        None => Dest::Root,
                        Some(b) => Dest::Field(*b, *index),
                    };
                    let code_pointers = *code_pointers;
                    *index += 1;
                    *count -= 1;
                    if *count == 0 {
                        stack.pop();
                    }
                    (dest, code_pointers)
                }
            };
            // Read a value into dest
            let v;
            let code = self.r.read8u()?;
            if code >= PREFIX_SMALL_INT {
                if code >= PREFIX_SMALL_BLOCK {
                    let tag = code & 0xF;
                    let size = ((code >> 4) & 0x7) as u64;
                    v = self.read_block(&mut stack, tag, size, dest)?;
                } else {
                    v = Value::of_int((code & 0x3F) as i64);
                }
            } else if code >= PREFIX_SMALL_STRING {
                v = self.read_string((code & 0x1F) as u64)?;
            } else {
                match code {
                    CODE_INT8 => v = Value::of_int(self.r.read8s()? as i64),
                    CODE_INT16 => v = Value::of_int(self.r.read16s()? as i64),
                    CODE_INT32 => v = Value::of_int(self.r.read32s()? as i64),
                    CODE_INT64 => v = Value::of_int(self.r.read64u()? as i64),
                    CODE_SHARED8 | CODE_SHARED16 | CODE_SHARED32 | CODE_SHARED64 => {
                        let ofs = match code {
                            CODE_SHARED8 => self.r.read8u()? as u64,
                            CODE_SHARED16 => self.r.read16u()? as u64,
                            CODE_SHARED32 => self.r.read32u()? as u64,
                            _ => self.r.read64u()?,
                        };
                        let table = self.obj_table.as_deref().unwrap_or(&[]);
                        let counter = table.len() as u64;
                        // (not compressed: relative references)
                        let ofs = counter.wrapping_sub(ofs);
                        if ofs >= counter {
                            return self.fail("invalid shared reference");
                        }
                        v = table[ofs as usize];
                    }
                    CODE_BLOCK32 | CODE_BLOCK64 => {
                        let hd = if code == CODE_BLOCK32 { self.r.read32u()? as u64 } else { self.r.read64u()? };
                        let tag = header::tag(hd);
                        if tag >= tag::NO_SCAN || tag == tag::INFIX || tag == tag::CONT {
                            return self.fail(if code == CODE_BLOCK32 { "invalid block32" } else { "invalid block64" });
                        }
                        v = self.read_block(&mut stack, tag, header::wosize(hd), dest)?;
                    }
                    CODE_STRING8 => {
                        let len = self.r.read8u()? as u64;
                        v = self.read_string(len)?;
                    }
                    CODE_STRING32 => {
                        let len = self.r.read32u()? as u64;
                        v = self.read_string(len)?;
                    }
                    CODE_STRING64 => {
                        let len = self.r.read64u()?;
                        v = self.read_string(len)?;
                    }
                    CODE_DOUBLE_LITTLE | CODE_DOUBLE_BIG => {
                        let d = read_float(&mut self.r, code == CODE_DOUBLE_BIG)?;
                        v = self.heap.copy_double(d);
                        self.record_obj(v)?;
                    }
                    CODE_DOUBLE_ARRAY8_LITTLE
                    | CODE_DOUBLE_ARRAY8_BIG
                    | CODE_DOUBLE_ARRAY32_LITTLE
                    | CODE_DOUBLE_ARRAY32_BIG
                    | CODE_DOUBLE_ARRAY64_LITTLE
                    | CODE_DOUBLE_ARRAY64_BIG => {
                        let len = match code {
                            CODE_DOUBLE_ARRAY8_LITTLE | CODE_DOUBLE_ARRAY8_BIG => self.r.read8u()? as u64,
                            CODE_DOUBLE_ARRAY32_LITTLE | CODE_DOUBLE_ARRAY32_BIG => self.r.read32u()? as u64,
                            _ => self.r.read64u()?,
                        };
                        if len == 0 {
                            return self.fail("invalid double_array");
                        }
                        if len > header::MAX_WOSIZE || len as usize > self.r.data.len() / 8 {
                            return invalid_read();
                        }
                        let big =
                            matches!(code, CODE_DOUBLE_ARRAY8_BIG | CODE_DOUBLE_ARRAY32_BIG | CODE_DOUBLE_ARRAY64_BIG);
                        v = self.heap.alloc(len as usize, tag::DOUBLE_ARRAY);
                        self.record_obj(v)?;
                        for i in 0..len as usize {
                            let d = read_float(&mut self.r, big)?;
                            self.heap.set_double_field(v, i, d);
                        }
                    }
                    CODE_CODEPOINTER => {
                        if !code_pointers {
                            return self.fail("code pointer outside closure");
                        }
                        let _ofs = self.r.read32u()?;
                        let digest = self.r.readblock(16)?;
                        // No code fragment has a digest here
                        let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
                        return failwith(format!("input_value: unknown code module {hex}"));
                    }
                    CODE_INFIXPOINTER => {
                        let ofs = self.r.read32u()? as u64;
                        // Read a value into dest, then shift it by ofs
                        stack.push(Op::Shift { dest, ofs });
                        let (base, index) = match dest {
                            Dest::Root => (None, 0),
                            Dest::Field(b, i) => (Some(b), i),
                        };
                        stack.push(Op::ReadItems { base, index, count: 1, code_pointers: false });
                        continue; // (without setting dest)
                    }
                    OLD_CODE_CUSTOM => {
                        return self
                            .fail("custom blocks serialized with OCaml 4.08.0 (or prior) are no longer supported");
                    }
                    CODE_CUSTOM_LEN | CODE_CUSTOM_FIXED => v = self.read_custom(code)?,
                    _ => return self.fail("ill-formed message"),
                }
            }
            self.set(dest, v);
        }
        Ok(())
    }

    /// The shared value (see Interned) for v, a constructor by name or a
    /// descriptor (once read): the constant constructor of its name, the
    /// constructor with the name shared, or the descriptor of its labels; v
    /// itself (then shared) if it is the first.
    fn interned_value(&mut self, v: Value) -> Value {
        let Some(interned) = self.interned.as_deref_mut() else { return v };
        let heap = &mut *self.heap;
        if heap.tag(v) == tag::LABELS {
            let labels: Vec<Vec<u8>> = (0..heap.wosize(v)).map(|i| heap.bytes(heap.field(v, i)).to_vec()).collect();
            return *interned.descriptors.entry(labels).or_insert(v);
        }
        let s = heap.field(v, 0);
        let constant = heap.wosize(v) == 1;
        let (s, c) = match interned.names.get(heap.bytes(s)) {
            Some(&x) => x,
            None => {
                let c = if constant { v } else { heap.alloc(1, tag::BY_NAME) };
                heap.set_field(c, 0, s);
                interned.names.insert(heap.bytes(s).to_vec(), (s, c));
                (s, c)
            }
        };
        if constant {
            return c;
        }
        heap.set_field(v, 0, s);
        v
    }

    /// A block of `size` fields: allocated, recorded, and its fields to be
    /// read (pushed on the stack), into `dest`.
    fn read_block(&mut self, stack: &mut Vec<Op>, tag: u8, size: u64, dest: Dest) -> Res<Value> {
        if size == 0 {
            if tag >= tag::FORCING {
                return self.fail("bad atom tag");
            }
            return Ok(self.heap.atom(tag));
        }
        // (Each field takes at least one byte of the input.)
        if size as usize > self.r.data.len() - self.r.pos {
            return invalid_read();
        }
        let size = size as usize;
        let v = self.heap.alloc(size, tag);
        self.record_obj(v)?;
        if self.interned.is_some() && (tag == tag::BY_NAME || tag == tag::LABELS) {
            // (after its fields)
            let index = self.obj_table.as_ref().map(|t| t.len() - 1);
            stack.push(Op::Intern { dest, v, index });
        }
        match tag {
            tag::CLOSURE => {
                // Check the closure once read; code pointers are allowed
                stack.push(Op::CheckClosure(v));
                stack.push(Op::ReadItems { base: Some(v), index: 0, count: size, code_pointers: true });
            }
            tag::OBJECT => {
                if size < 2 {
                    return self.fail("bad object block");
                }
                // The fields from 2, after refreshing the identifier, read
                // after fields 0 and 1 (method table, old identifier)
                if size > 2 {
                    stack.push(Op::ReadItems { base: Some(v), index: 2, count: size - 2, code_pointers: false });
                }
                stack.push(Op::FreshOid(v));
                stack.push(Op::ReadItems { base: Some(v), index: 0, count: 2, code_pointers: false });
            }
            tag::INFIX | tag::CONT | tag::ABSTRACT | tag::STRING | tag::DOUBLE | tag::DOUBLE_ARRAY | tag::CUSTOM => {
                return self.fail("bad block tag");
            }
            _ => stack.push(Op::ReadItems { base: Some(v), index: 0, count: size, code_pointers: false }),
        }
        Ok(v)
    }

    fn read_string(&mut self, len: u64) -> Res<Value> {
        if len > 8 * header::MAX_WOSIZE - 1 {
            return self.fail("string too large");
        }
        let bytes = self.r.readblock(len as usize)?;
        let v = self.heap.copy_string(bytes);
        self.record_obj(v)?;
        Ok(v)
    }

    fn read_custom(&mut self, code: u8) -> Res<Value> {
        let data = self.r.data;
        let rest = &data[self.r.pos..];
        let Some(name_len) = rest.iter().position(|&c| c == 0) else {
            return self.fail("unterminated custom block identifier");
        };
        let name = &rest[..name_len];
        let name_str = String::from_utf8_lossy(name).into_owned();
        let Some(ops) = CustomOps::find(name) else {
            return failwith(format!("{}: unknown custom block identifier {name_str}", self.fun_name));
        };
        if (code == CODE_CUSTOM_FIXED) != ops.fixed_length().is_some() {
            return failwith(format!("{}: wrong custom block kind {name_str}", self.fun_name));
        }
        self.r.pos += name_len + 1;
        let expected_size = match ops.fixed_length() {
            Some((_, bsize_64)) if code == CODE_CUSTOM_FIXED => bsize_64,
            _ => {
                self.r.readblock(4)?;
                self.r.read64u()?
            }
        };
        if expected_size > 8 * (header::MAX_WOSIZE - 1) {
            return self.fail("custom block size too large");
        }
        let v = self.heap.alloc_custom(ops, expected_size as usize);
        let size = ops.deserialize(self.heap, v, &mut self.r)?;
        if size != expected_size {
            return failwith(format!("{}: error while deserializing custom block {name_str}", self.fun_name));
        }
        self.record_obj(v)?;
        Ok(v)
    }
}

fn read_float(r: &mut Reader, big_endian: bool) -> Res<f64> {
    let b: [u8; 8] = r.readblock(8)?.try_into().unwrap();
    Ok(if big_endian { f64::from_be_bytes(b) } else { f64::from_le_bytes(b) })
}

/// The C's well_formed_closure (its last check, that the environment
/// holds no code pointers, is moot: no value is a code pointer here).
fn well_formed_closure(heap: &Heap, v: Value) -> bool {
    let sz = heap.wosize(v) as u64;
    if sz < 2 {
        return false;
    }
    let mut cinfo = heap.field(v, 1);
    if !cinfo.is_int() {
        return false;
    }
    let envofs = closinfo::start_env(cinfo.0);
    if !(envofs >= 2 && envofs <= sz) {
        return false;
    }
    let mut i = 0u64;
    loop {
        let arity = closinfo::arity(cinfo.0);
        i += if arity == 0 || arity == 1 { 3 } else { 4 };
        if i >= envofs {
            break;
        }
        if i + 1 >= sz {
            return false;
        }
        let h = heap.raw_field(v, i as usize - 1);
        if !(header::tag(h) == tag::INFIX && header::wosize(h) == i) {
            return false;
        }
        cinfo = heap.field(v, i as usize + 1);
        if !cinfo.is_int() || closinfo::start_env(cinfo.0) + i != envofs {
            return false;
        }
    }
    i - 1 == envofs
}

/// Reads the marshalled data `data`, whose header was `h` (the end of
/// caml_input_val and of caml_input_val_from_bytes).
pub fn intern(
    heap: &mut Heap,
    data: &[u8],
    h: &MarshalHeader,
    fun_name: &str,
    interned: Option<&mut Interned>,
) -> Res<Value> {
    if h.compressed {
        return failwith2(fun_name, "compressed object, cannot decompress");
    }
    let obj_table = if h.num_objects > 0 {
        // (capacity bounded by the input: each object takes a byte)
        Some(Vec::with_capacity(h.num_objects.min(data.len() as u64) as usize))
    } else {
        None
    };
    let mut s = State {
        heap,
        r: Reader::new(data),
        fun_name,
        obj_table,
        num_objects: h.num_objects,
        root: Value::UNIT,
        interned,
    };
    s.intern_rec()?;
    Ok(s.root)
}

/// Marshal.from_bytes (caml_input_val_from_bytes): the value marshalled in
/// `s` from `ofs` (taking the shared values of `interned`, if given).
pub fn input_val_from_bytes(heap: &mut Heap, s: &[u8], ofs: usize, interned: Option<&mut Interned>) -> Res<Value> {
    let fun_name = "input_val_from_string";
    if ofs > s.len() {
        return failwith(format!("{fun_name}: bad length"));
    }
    let mut r = Reader::new(&s[ofs..]);
    let h = parse_header(&mut r, fun_name)?;
    let total_len = (h.header_len as u64).checked_add(h.data_len);
    let Some(total_len) = total_len.filter(|&t| ofs as u64 + t <= s.len() as u64) else {
        return failwith(format!("{fun_name}: bad length"));
    };
    let data = &s[ofs + h.header_len..ofs + total_len as usize];
    intern(heap, data, &h, fun_name, interned)
}

/// The size of the marshalled data at `ofs` in `s`: header and data.
pub fn total_size(s: &[u8], ofs: usize) -> Res<usize> {
    let mut r = Reader::new(s.get(ofs..).ok_or(Fail::Failure("Marshal.total_size: bad length".into()))?);
    let h = parse_header(&mut r, "Marshal.total_size")?;
    Ok(h.header_len + h.data_len as usize)
}
