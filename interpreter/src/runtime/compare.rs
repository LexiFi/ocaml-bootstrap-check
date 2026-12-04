//! Structural comparison: a port of runtime/compare.c (compare, =, <...).
//!
//! The comparison walks both values with an explicit stack of the blocks
//! whose remaining fields are still to compare, as the C does.

use crate::runtime::alloc::Heap;
use crate::runtime::fail::{Fail, Res, invalid_argument};
use crate::runtime::mlvalues::{Value, tag};

const LESS: i64 = -1;
const EQUAL: i64 = 0;
const GREATER: i64 = 1;
/// -1, 0 or 1, as a < b, a = b or a > b (0 if unordered).
pub fn cmp<T: PartialOrd>(a: T, b: T) -> i64 {
    (a > b) as i64 - (a < b) as i64
}

/// The result when v1 and v2 cannot be compared (NaN, with `total` false).
const UNORDERED: i64 = i64::MIN;

/// The largest stack: the C grows it from 8 items to 32, then doubles it,
/// and gives up (Out_of_memory) when the new size would reach 1024 * 1024.
const STACK_MAX: usize = 1024 * 1024 / 2;

/// Fields offset..size-1 of v1 and v2 remain to compare.
struct Item {
    v1: Value,
    v2: Value,
    offset: usize,
    size: usize,
}

/// The comparison: positive if v1 is greater, 0 if equal, negative and
/// above UNORDERED if less, and UNORDERED if they cannot be compared. With
/// `total`, NaN is equal to itself and less than any other float (for
/// `compare`); without, NaN is unordered (for =, <...), and physically
/// equal values are still compared (a NaN is not equal to itself).
pub fn compare_val(heap: &Heap, mut v1: Value, mut v2: Value, total: bool) -> Res<i64> {
    let mut stack: Vec<Item> = Vec::new();
    'compare: loop {
        'next_item: {
            if v1 == v2 && total {
                break 'next_item;
            }
            if v1.is_int() {
                if v1 == v2 {
                    break 'next_item;
                }
                if v2.is_int() {
                    return Ok(v1.int() - v2.int());
                }
                // (Custom_tag: no custom operations here have compare_ext)
                if heap.tag(v2) == tag::FORWARD {
                    v2 = heap.field(v2, 0);
                    continue 'compare;
                }
                return Ok(LESS); // v1 long < v2 block
            }
            if v2.is_int() {
                if heap.tag(v1) == tag::FORWARD {
                    v1 = heap.field(v1, 0);
                    continue 'compare;
                }
                return Ok(GREATER); // v1 block > v2 long
            }
            let mut t1 = heap.tag(v1);
            let mut t2 = heap.tag(v2);
            if t1 != t2 {
                // Forward_tag pointers may point to values of any type, and
                // Infix_tag and Closure_tag functions are compared; other
                // heterogeneous cases (existential types) compare the tags.
                if t1 == tag::FORWARD {
                    v1 = heap.field(v1, 0);
                    continue 'compare;
                }
                if t2 == tag::FORWARD {
                    v2 = heap.field(v2, 0);
                    continue 'compare;
                }
                if t1 == tag::INFIX {
                    t1 = tag::CLOSURE;
                }
                if t2 == tag::INFIX {
                    t2 = tag::CLOSURE;
                }
                if t1 != t2 {
                    return Ok(t1 as i64 - t2 as i64);
                }
            }
            match t1 {
                tag::FORWARD => {
                    v1 = heap.field(v1, 0);
                    v2 = heap.field(v2, 0);
                    continue 'compare;
                }
                tag::STRING => {
                    if v1 == v2 {
                        break 'next_item;
                    }
                    let (s1, s2) = (heap.bytes(v1), heap.bytes(v2));
                    let n = s1.len().min(s2.len());
                    match s1[..n].cmp(&s2[..n]) {
                        std::cmp::Ordering::Less => return Ok(LESS),
                        std::cmp::Ordering::Greater => return Ok(GREATER),
                        std::cmp::Ordering::Equal => {}
                    }
                    if s1.len() != s2.len() {
                        return Ok(s1.len() as i64 - s2.len() as i64);
                    }
                }
                tag::DOUBLE => {
                    if let Some(r) = compare_doubles(heap.double(v1), heap.double(v2), total) {
                        return Ok(r);
                    }
                }
                tag::DOUBLE_ARRAY => {
                    let (sz1, sz2) = (heap.wosize(v1), heap.wosize(v2));
                    if sz1 != sz2 {
                        return Ok(sz1 as i64 - sz2 as i64);
                    }
                    for i in 0..sz1 {
                        let r = compare_doubles(heap.double_field(v1, i), heap.double_field(v2, i), total);
                        if let Some(r) = r {
                            return Ok(r);
                        }
                    }
                }
                tag::ABSTRACT => return invalid_argument("compare: abstract value"),
                tag::CLOSURE | tag::INFIX => return invalid_argument("compare: functional value"),
                tag::CONT => return invalid_argument("compare: continuation value"),
                tag::OBJECT => {
                    let (oid1, oid2) = (heap.field(v1, 1).int(), heap.field(v2, 1).int());
                    if oid1 != oid2 {
                        return Ok(oid1 - oid2);
                    }
                }
                tag::CUSTOM => {
                    let (ops1, ops2) = (heap.custom_ops(v1), heap.custom_ops(v2));
                    // Hardening against comparisons between different types
                    if ops1 != ops2 {
                        return Ok(if ops1.identifier() < ops2.identifier() { LESS } else { GREATER });
                    }
                    let r = ops1.compare(heap, v1, v2);
                    if r != 0 {
                        return Ok(r);
                    }
                }
                _ => {
                    let (sz1, sz2) = (heap.wosize(v1), heap.wosize(v2));
                    // Compare sizes first for speed
                    if sz1 != sz2 {
                        return Ok(sz1 as i64 - sz2 as i64);
                    }
                    if sz1 == 0 {
                        break 'next_item;
                    }
                    // Remember that we still have to compare fields 1 ... sz - 1
                    if sz1 > 1 {
                        if stack.len() >= STACK_MAX {
                            return Err(Fail::OutOfMemory);
                        }
                        stack.push(Item { v1, v2, offset: 1, size: sz1 });
                    }
                    // Continue comparison with the first field
                    v1 = heap.field(v1, 0);
                    v2 = heap.field(v2, 0);
                    continue 'compare;
                }
            }
        }
        // next_item: pop one more item to compare, if any
        let Some(last) = stack.last_mut() else {
            return Ok(EQUAL);
        };
        v1 = heap.field(last.v1, last.offset);
        v2 = heap.field(last.v2, last.offset);
        last.offset += 1;
        if last.offset == last.size {
            stack.pop();
        }
    }
}

/// The comparison of two floats, None if equal.
fn compare_doubles(d1: f64, d2: f64, total: bool) -> Option<i64> {
    if d1 < d2 {
        return Some(LESS);
    }
    if d1 > d2 {
        return Some(GREATER);
    }
    if d1 != d2 {
        if !total {
            return Some(UNORDERED);
        }
        // One or both is NaN: NaN = NaN, and NaN < f for any other float f
        if !d1.is_nan() {
            return Some(GREATER);
        }
        if !d2.is_nan() {
            return Some(LESS);
        }
    }
    None
}

/// compare (caml_compare): -1, 0 or 1.
pub fn compare(heap: &Heap, v1: Value, v2: Value) -> Res<i64> {
    let r = compare_val(heap, v1, v2, true)?;
    Ok(r.signum())
}

pub fn equal(heap: &Heap, v1: Value, v2: Value) -> Res<bool> {
    Ok(compare_val(heap, v1, v2, false)? == 0)
}

pub fn notequal(heap: &Heap, v1: Value, v2: Value) -> Res<bool> {
    Ok(compare_val(heap, v1, v2, false)? != 0)
}

pub fn lessthan(heap: &Heap, v1: Value, v2: Value) -> Res<bool> {
    let r = compare_val(heap, v1, v2, false)?;
    Ok(r < 0 && r != UNORDERED)
}

pub fn lessequal(heap: &Heap, v1: Value, v2: Value) -> Res<bool> {
    let r = compare_val(heap, v1, v2, false)?;
    Ok(r <= 0 && r != UNORDERED)
}

pub fn greaterthan(heap: &Heap, v1: Value, v2: Value) -> Res<bool> {
    Ok(compare_val(heap, v1, v2, false)? > 0)
}

pub fn greaterequal(heap: &Heap, v1: Value, v2: Value) -> Res<bool> {
    Ok(compare_val(heap, v1, v2, false)? >= 0)
}
