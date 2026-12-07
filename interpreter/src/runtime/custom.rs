//! Custom blocks (runtime/caml/custom.h): blocks of tag Custom_tag whose
//! field 0 points to their operations in C. Here it holds the number of a
//! CustomOps, and the operations are its methods. Those of Int32, Int64
//! and Nativeint are runtime/ints.c's, those of channels io.c's.

use crate::runtime::alloc::Heap;
use crate::runtime::compare::cmp;
use crate::runtime::fail::{Res, failwith};
use crate::runtime::intern::Reader;
use crate::runtime::mlvalues::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CustomOps {
    Int32 = 1,
    Int64 = 2,
    Nativeint = 3,
    /// An in or out channel: its data is the channel's number in the
    /// runtime (in the C, a pointer to it)
    Channel = 4,
    /// A bigarray (bigarray.rs)
    Bigarray = 5,
}

impl CustomOps {
    pub fn of_word(w: u64) -> CustomOps {
        match w {
            1 => CustomOps::Int32,
            2 => CustomOps::Int64,
            3 => CustomOps::Nativeint,
            4 => CustomOps::Channel,
            5 => CustomOps::Bigarray,
            _ => panic!("not a custom block: {w}"),
        }
    }

    pub fn identifier(self) -> &'static str {
        match self {
            CustomOps::Int32 => "_i",
            CustomOps::Int64 => "_j",
            CustomOps::Nativeint => "_n",
            CustomOps::Channel => "_chan",
            CustomOps::Bigarray => "_bigarr02",
        }
    }

    /// The operations with this identifier (caml_find_custom_operations).
    pub fn find(identifier: &[u8]) -> Option<CustomOps> {
        // (channels cannot be read back: they are not registered)
        [CustomOps::Int32, CustomOps::Int64, CustomOps::Nativeint]
            .into_iter()
            .find(|ops| ops.identifier().as_bytes() == identifier)
    }

    /// The sizes of the data on 32 and 64 bits, if fixed (those of the
    /// numbers are: they are marshalled with CODE_CUSTOM_FIXED).
    pub fn fixed_length(self) -> Option<(u64, u64)> {
        match self {
            CustomOps::Int32 => Some((4, 4)),
            CustomOps::Int64 => Some((8, 8)),
            CustomOps::Nativeint => Some((4, 8)),
            CustomOps::Channel | CustomOps::Bigarray => None,
        }
    }

    /// Whether the blocks can be marshalled (a `serialize` operation;
    /// bigarrays have one in OCaml, not yet in the interpreter).
    pub fn serializable(self) -> bool {
        !matches!(self, CustomOps::Channel | CustomOps::Bigarray)
    }

    /// Compare two blocks with these operations (the `compare` operation).
    pub fn compare(self, heap: &Heap, v1: Value, v2: Value) -> i64 {
        match self {
            CustomOps::Int32 => cmp(heap.int32_val(v1), heap.int32_val(v2)),
            CustomOps::Int64 => cmp(heap.int64_val(v1), heap.int64_val(v2)),
            CustomOps::Nativeint => cmp(heap.nativeint_val(v1), heap.nativeint_val(v2)),
            // (the C compares the pointers to the channels)
            CustomOps::Channel => cmp(heap.raw_field(v1, 1), heap.raw_field(v2, 1)),
            // (the compiler compares no bigarrays: Random's states, its
            // buffers of code)
            CustomOps::Bigarray => crate::interp::fatal("compare: a bigarray"),
        }
    }

    /// The `hash` operation.
    pub fn hash(self, heap: &Heap, v: Value) -> i64 {
        match self {
            CustomOps::Int32 => heap.int32_val(v) as i64,
            CustomOps::Int64 => {
                let x = heap.int64_val(v);
                let lo = x as u32;
                let hi = (x >> 32) as u32;
                (hi ^ lo) as i64
            }
            CustomOps::Nativeint => {
                let n = heap.nativeint_val(v);
                (n >> 32) ^ (n >> 63) ^ n
            }
            CustomOps::Channel => heap.raw_field(v, 1) as i64,
            CustomOps::Bigarray => crate::interp::fatal("hash: a bigarray"),
        }
    }

    /// The `serialize` operation: writes the data, returns its sizes on 32
    /// and 64 bits.
    pub fn serialize(self, heap: &Heap, v: Value, out: &mut Vec<u8>) -> (u64, u64) {
        match self {
            CustomOps::Int32 => {
                out.extend_from_slice(&heap.int32_val(v).to_be_bytes());
                (4, 4)
            }
            CustomOps::Int64 => {
                out.extend_from_slice(&heap.int64_val(v).to_be_bytes());
                (8, 8)
            }
            CustomOps::Nativeint => {
                let l = heap.nativeint_val(v);
                if i32::MIN as i64 <= l && l <= i32::MAX as i64 {
                    out.push(1);
                    out.extend_from_slice(&(l as i32).to_be_bytes());
                } else {
                    out.push(2);
                    out.extend_from_slice(&l.to_be_bytes());
                }
                (4, 8)
            }
            CustomOps::Channel | CustomOps::Bigarray => unreachable!("not serializable"),
        }
    }

    /// The `deserialize` operation: reads the data into the block v (of
    /// the size that fixed_length gives), returns its size.
    pub fn deserialize(self, heap: &mut Heap, v: Value, r: &mut Reader) -> Res<u64> {
        match self {
            CustomOps::Int32 => {
                let i = r.read32s()?;
                heap.custom_data_mut(v)[..4].copy_from_slice(&i.to_le_bytes());
                Ok(4)
            }
            CustomOps::Int64 => {
                let i = r.read64u()?;
                heap.set_raw_field(v, 1, i);
                Ok(8)
            }
            CustomOps::Nativeint => {
                let l = match r.read8u()? {
                    1 => r.read32s()? as i64,
                    2 => r.read64u()? as i64,
                    _ => return failwith("input_value: ill-formed native integer"),
                };
                heap.set_raw_field(v, 1, l as u64);
                Ok(8)
            }
            CustomOps::Channel | CustomOps::Bigarray => unreachable!("not serializable"),
        }
    }
}
