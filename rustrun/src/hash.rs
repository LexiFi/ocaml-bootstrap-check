//! Hashing: a port of runtime/hash.c (Hashtbl.hash, based on MurmurHash
//! 3). The result must be the same as OCaml's: it decides the order in
//! which Hashtbl.iter sees the bindings, which ends up in what the
//! compiler writes.

use crate::heap::Heap;
use crate::value::{Value, closinfo, header, tag};

fn mix(mut h: u32, mut d: u32) -> u32 {
    d = d.wrapping_mul(0xcc9e2d51);
    d = d.rotate_left(15);
    d = d.wrapping_mul(0x1b873593);
    h ^= d;
    h = h.rotate_left(13);
    h.wrapping_mul(5).wrapping_add(0xe6546b64)
}

fn final_mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85ebca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2ae35);
    h ^= h >> 16;
    h
}

pub fn mix_uint32(h: u32, d: u32) -> u32 {
    mix(h, d)
}

/// Mix a native integer: its low 32 bits if it is in [-2^31, 2^31-1], so
/// that the hash is the same on 32-bit platforms.
pub fn mix_intnat(h: u32, d: i64) -> u32 {
    let n = ((d >> 32) ^ (d >> 63) ^ d) as u32;
    mix(h, n)
}

pub fn mix_int64(h: u32, d: i64) -> u32 {
    let h = mix(h, d as u32);
    mix(h, (d >> 32) as u32)
}

/// Mix a float: +0.0 and -0.0 alike, and all NaNs alike.
pub fn mix_double(hash: u32, d: f64) -> u32 {
    let bits = d.to_bits();
    let (mut h, mut l) = ((bits >> 32) as u32, bits as u32);
    if (h & 0x7FF00000) == 0x7FF00000 && (l | (h & 0xFFFFF)) != 0 {
        // NaN
        h = 0x7FF00000;
        l = 0x00000001;
    } else if h == 0x80000000 && l == 0 {
        // -0.0
        h = 0;
    }
    let hash = mix(hash, l);
    mix(hash, h)
}

/// Mix a single-precision float: +0.0 and -0.0 alike, and all NaNs alike.
pub fn mix_float(hash: u32, d: f32) -> u32 {
    let mut n = d.to_bits();
    if (n & 0x7F800000) == 0x7F800000 && (n & 0x007FFFFF) != 0 {
        n = 0x7F800001;
    } else if n == 0x80000000 {
        n = 0;
    }
    mix(hash, n)
}

/// Mix a string: by 32-bit little-endian words, then the last bytes, then
/// the length.
pub fn mix_string(mut h: u32, s: &[u8]) -> u32 {
    let len = s.len();
    let mut chunks = s.chunks_exact(4);
    for w in &mut chunks {
        h = mix(h, u32::from_le_bytes(w.try_into().unwrap()));
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        let mut w = 0u32;
        for (i, &b) in rest.iter().enumerate() {
            w |= (b as u32) << (8 * i);
        }
        h = mix(h, w);
    }
    h ^ len as u32
}

/// The size of the queue for the breadth-first traversal.
const HASH_QUEUE_SIZE: usize = 256;
/// The most Forward_tag links followed in one step.
const MAX_FORWARD_DEREFERENCE: usize = 1000;

/// caml_hash: the hash of `obj`, looking at most at `count` meaningful
/// values, and at most `limit` values in all.
pub fn hash(heap: &Heap, count: i64, limit: i64, seed: i64, obj: Value) -> i64 {
    let mut queue = [Value::UNIT; HASH_QUEUE_SIZE];
    let sz = if limit < 0 || limit > HASH_QUEUE_SIZE as i64 { HASH_QUEUE_SIZE } else { limit as usize };
    let mut num = count;
    let mut h = seed as i32 as u32;
    queue[0] = obj;
    let (mut rd, mut wr) = (0usize, 1usize);

    while rd < wr && num > 0 {
        let mut v = queue[rd];
        rd += 1;
        // (`continue 'again` examines v again, as the C's goto again)
        'again: loop {
            if v.is_int() {
                h = mix_intnat(h, v.0 as i64);
                num -= 1;
                break 'again;
            }
            match heap.tag(v) {
                tag::STRING => {
                    h = mix_string(h, heap.bytes(v));
                    num -= 1;
                }
                tag::DOUBLE => {
                    h = mix_double(h, heap.double(v));
                    num -= 1;
                }
                tag::DOUBLE_ARRAY => {
                    for i in 0..heap.wosize(v) {
                        h = mix_double(h, heap.double_field(v, i));
                        num -= 1;
                        if num <= 0 {
                            break;
                        }
                    }
                }
                tag::ABSTRACT => {
                    // Block contents unknown: do nothing
                }
                tag::INFIX => {
                    // Mix in the offset, to distinguish functions of the
                    // same recursive definition
                    let offset = 8 * heap.wosize(v) as u64;
                    h = mix_uint32(h, offset as u32);
                    v = Value(v.0 - offset);
                    continue 'again;
                }
                tag::FORWARD => {
                    // We can have a loop here: limit the number of
                    // Forward_tag links followed
                    for _ in 0..MAX_FORWARD_DEREFERENCE {
                        v = heap.field(v, 0);
                        if v.is_int() || heap.tag(v) != tag::FORWARD {
                            continue 'again;
                        }
                    }
                    // Give up on this object and move to the next
                }
                tag::OBJECT => {
                    h = mix_intnat(h, heap.field(v, 1).int());
                    num -= 1;
                }
                tag::CUSTOM => {
                    // Only the low 32 bits of the custom hash
                    let n = heap.custom_ops(v).hash(heap, v) as u32;
                    h = mix_uint32(h, n);
                    num -= 1;
                }
                tag::CLOSURE => {
                    let len = heap.wosize(v);
                    let startenv = closinfo::start_env(heap.raw_field(v, 1)) as usize;
                    // Mix in the tag and size, but do not count it in num
                    h = mix_uint32(h, heap.header(v) as u32);
                    // Mix the code pointers, closure info and infix headers
                    let mut i = 0;
                    while i < startenv {
                        h = mix_intnat(h, heap.raw_field(v, i) as i64);
                        num -= 1;
                        i += 1;
                    }
                    // The environment, into the queue, up to size sz
                    while i < len && wr < sz {
                        queue[wr] = heap.field(v, i);
                        wr += 1;
                        i += 1;
                    }
                }
                tag::CONT => {
                    // All continuations hash alike
                }
                _ => {
                    // Mix in the tag and size, but do not count it in num
                    h = mix_uint32(h, header::make(heap.wosize(v) as u64, heap.tag(v)) as u32);
                    // The fields, into the queue, up to size sz
                    let len = heap.wosize(v);
                    let mut i = 0;
                    while i < len && wr < sz {
                        queue[wr] = heap.field(v, i);
                        wr += 1;
                        i += 1;
                    }
                }
            }
            break 'again;
        }
    }
    // Final mixing, folded to [0, 2^30-1]: a nonnegative OCaml integer on
    // 32 and 64-bit platforms
    (final_mix(h) & 0x3FFFFFFF) as i64
}

/// caml_string_hash
pub fn string_hash(seed: i64, s: &[u8]) -> i64 {
    let h = mix_string(seed as i32 as u32, s);
    (final_mix(h) & 0x3FFFFFFF) as i64
}

/// The hash of a polymorphic variant's name (caml_hash_variant, and
/// Btype.hash_variant): the integer that represents `name.
pub fn hash_variant(name: &[u8]) -> i64 {
    let mut accu: i64 = 0;
    for &c in name {
        accu = 223i64.wrapping_mul(accu).wrapping_add(c as i64);
    }
    // Reduce to 31 bits, signed (only the low 31 bits of accu matter, so
    // the C's 32-bit arithmetic gives the same)
    let accu = accu & 0x7FFFFFFF;
    if accu > 0x3FFFFFFF { accu - (1 << 31) } else { accu }
}
