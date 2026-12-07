//! The lexing and parsing engines against the real OCaml's, step by step
//! (tests/data/oracle_engines.txt, written by tests/oracle_engines.ml):
//! the same tables, the same inputs, the same driver as there.

use interpreter::runtime::mlvalues::Value;
use interpreter::runtime::{Runtime, primitive};

mod common;
use common::{data_text, hex, int, runtime, unhex};

fn call(rt: &mut Runtime, name: &str, args: &[Value]) -> Value {
    common::call(rt, name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn int_array(rt: &mut Runtime, a: &[i64]) -> Value {
    let fields: Vec<Value> = a.iter().map(|&n| int(n)).collect();
    rt.tuple(&fields)
}

fn ints(s: &str) -> Vec<i64> {
    s.split(',').map(|n| n.parse().unwrap()).collect()
}

/// The fields of Lexing.lexbuf.
const LEX_START_POS: usize = 4;
const LEX_CURR_POS: usize = 5;
const LEX_EOF_REACHED: usize = 8;
const LEX_MEM: usize = 9;

/// Lexing.from_string: (refill_buff, lex_buffer, lex_buffer_len,
/// lex_abs_pos, lex_start_pos, lex_curr_pos, lex_last_pos, lex_last_action,
/// lex_eof_reached, lex_mem, lex_start_p, lex_curr_p), the refill function
/// a dummy (the driver refills).
fn lexbuf(rt: &mut Runtime, input: &[u8]) -> Value {
    let buffer = rt.string(input);
    let empty = rt.heap.atom(0);
    let fields = [
        Value::UNIT,
        buffer,
        int(input.len() as i64),
        int(0),
        int(0),
        int(0),
        int(0),
        int(0),
        Value::FALSE,
        empty,
        int(0),
        int(0),
    ];
    rt.tuple(&fields)
}

fn lex(rt: &mut Runtime, tables: Value, state0: i64, memsize: usize, eof_action: i64, input: &[u8]) -> String {
    let lb = lexbuf(rt, input);
    let mut steps = vec![];
    for n in 0.. {
        if memsize > 0 {
            let mem = int_array(rt, &vec![-1; memsize]);
            rt.heap.set_field(lb, LEX_MEM, mem);
        }
        let name = if memsize > 0 { "caml_new_lex_engine" } else { "caml_lex_engine" };
        let mut state = state0;
        let result = loop {
            let f = primitive(name).unwrap();
            match f(rt, &[tables, int(state), lb]) {
                Ok(r) if r.int() < 0 => {
                    // Lexing.from_string's refill
                    rt.heap.set_field(lb, LEX_EOF_REACHED, Value::TRUE);
                    state = r.int();
                }
                r => break r,
            }
        };
        match result {
            Ok(action) => {
                let mem = rt.heap.field(lb, LEX_MEM);
                let mem: Vec<String> =
                    (0..rt.heap.wosize(mem)).map(|i| rt.heap.field(mem, i).int().to_string()).collect();
                steps.push(format!(
                    "{},{},{},{}",
                    action.int(),
                    rt.heap.field(lb, LEX_START_POS).int(),
                    rt.heap.field(lb, LEX_CURR_POS).int(),
                    mem.join("/")
                ));
                if action.int() == eof_action || n >= 1000 {
                    break;
                }
            }
            Err(interpreter::runtime::fail::Fail::Failure(m)) => {
                steps.push(format!("!{}", hex(m.as_bytes())));
                break;
            }
            Err(e) => panic!("{e:?}"),
        }
    }
    steps.join(";")
}

/// The fields of Parsing.parser_env.
mod env {
    pub const S_STACK: usize = 0;
    pub const V_STACK: usize = 1;
    pub const SYMB_START_STACK: usize = 2;
    pub const SYMB_END_STACK: usize = 3;
    pub const STACKSIZE: usize = 4;
    pub const CURR_CHAR: usize = 6;
    pub const SYMB_START: usize = 8;
    pub const SYMB_END: usize = 9;
    pub const ASP: usize = 10;
    pub const RULE_LEN: usize = 11;
    pub const RULE_NUMBER: usize = 12;
    pub const SP: usize = 13;
    pub const STATE: usize = 14;
    pub const ERRFLAG: usize = 15;
}

/// A token: cN, iT:N or sT:HEX.
fn token(rt: &mut Runtime, t: &str) -> Value {
    if let Some(n) = t.strip_prefix('c') {
        return int(n.parse().unwrap());
    }
    let (tag, arg) = t[1..].split_once(':').unwrap();
    let arg = if t.starts_with('i') { int(arg.parse().unwrap()) } else { rt.string(&unhex(arg)) };
    rt.block(tag.parse().unwrap(), &[arg])
}

/// The constructors of Parsing.parser_input and parser_output (by name in
/// the interpreter: see Runtime::constructor_name), in the order of their
/// declarations, which the oracle prints the indices of.
const INPUTS: &[&str] =
    &["Start", "Token_read", "Stacks_grown_1", "Stacks_grown_2", "Semantic_action_computed", "Error_detected"];
const OUTPUTS: &[&str] = &[
    "Read_token",
    "Raise_parse_error",
    "Grow_stacks_1",
    "Grow_stacks_2",
    "Compute_semantic_action",
    "Call_error_function",
];

/// The driver of tests/oracle_engines.ml.
fn parse(rt: &mut Runtime, tables: Value, start: i64, tokens: &[&str]) -> String {
    let stack = |rt: &mut Runtime| int_array(rt, &[0; 4]);
    let (s, v, ss, se) = (stack(rt), stack(rt), stack(rt), stack(rt));
    let fields = [
        s,
        v,
        ss,
        se,
        int(4),
        int(1),
        int(start),
        int(0),
        int(0),
        int(0),
        int(0),
        int(0),
        int(0),
        int(0),
        int(0),
        int(0),
    ];
    let e = rt.tuple(&fields);
    let field = |rt: &Runtime, i| rt.heap.field(e, i).int();
    let grow = |rt: &mut Runtime| {
        let n = field(rt, env::STACKSIZE) as usize;
        for i in [env::S_STACK, env::V_STACK, env::SYMB_START_STACK, env::SYMB_END_STACK] {
            let old = rt.heap.field(e, i);
            let mut a: Vec<Value> = (0..n).map(|j| rt.heap.field(old, j)).collect();
            a.resize(2 * n, int(0));
            let new = rt.tuple(&a);
            rt.heap.set_field(e, i, new);
        }
        rt.heap.set_field(e, env::STACKSIZE, int(2 * n as i64));
    };
    let mut tokens = tokens.iter();
    let mut pos = 0;
    let mut steps = vec![];
    let (mut cmd, mut arg) = (0, Value::UNIT);
    for n in 0.. {
        let input = rt.constant(INPUTS[cmd as usize]);
        let output = call(rt, "caml_parse_engine", &[tables, e, input, arg]);
        let r = rt.constant_index(output, OUTPUTS) as i64;
        steps.push(format!(
            "{cmd},{r},{},{},{},{},{},{},{},{}",
            field(rt, env::SP),
            field(rt, env::STATE),
            field(rt, env::ERRFLAG),
            field(rt, env::CURR_CHAR),
            field(rt, env::ASP),
            field(rt, env::RULE_LEN),
            field(rt, env::RULE_NUMBER),
            field(rt, env::STACKSIZE)
        ));
        if n >= 10000 {
            break;
        }
        (cmd, arg) = match r {
            0 => {
                arg = match tokens.next() {
                    Some(t) => token(rt, t),
                    None => int(7), // EOF
                };
                rt.heap.set_field(e, env::SYMB_START, int(pos));
                rt.heap.set_field(e, env::SYMB_END, int(pos + 1));
                pos += 1;
                (1, arg)
            }
            1 => break,
            2 | 3 => {
                grow(rt);
                (r, Value::UNIT)
            }
            4 => {
                let rule = field(rt, env::RULE_NUMBER);
                if rule == 0 {
                    break;
                }
                (4, int(rule))
            }
            _ => (5, Value::UNIT),
        };
    }
    steps.join(";")
}

#[test]
fn oracle_engines() {
    let text = data_text("oracle_engines.txt");
    let mut rt = runtime();
    let (mut lex_tables, mut parse_tables, mut start) = (Value::UNIT, Value::UNIT, 0);
    let mut entries = std::collections::HashMap::new();
    let (mut checked, mut failed) = (0, 0);
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let (got, expected) = match f[0] {
            "lextables" => {
                let strings: Vec<Value> = f[1..].iter().map(|s| rt.string(&unhex(s))).collect();
                lex_tables = rt.tuple(&strings);
                continue;
            }
            "lexentry" => {
                let n = |i: usize| f[i].parse::<i64>().unwrap();
                entries.insert(f[1].to_string(), (n(2), n(3) as usize, n(4)));
                continue;
            }
            "lex" => {
                let (state, memsize, eof_action) = entries[f[1]];
                (lex(&mut rt, lex_tables, state, memsize, eof_action, &unhex(f[2])), f[3])
            }
            "parsetables" => {
                let mut fields = vec![Value::UNIT];
                fields.push(int_array(&mut rt, &ints(f[1])));
                fields.push(int_array(&mut rt, &ints(f[2])));
                for s in &f[3..10] {
                    fields.push(rt.string(&unhex(s)));
                }
                fields.push(int(f[10].parse().unwrap()));
                fields.push(rt.string(&unhex(f[11])));
                fields.push(rt.string(&unhex(f[12])));
                fields.push(Value::UNIT); // error_function
                fields.push(rt.string(&unhex(f[13])));
                fields.push(rt.string(&unhex(f[14])));
                parse_tables = rt.tuple(&fields);
                start = f[15].parse().unwrap();
                continue;
            }
            "parse" => {
                let tokens: Vec<&str> = f[1].split(',').collect();
                (parse(&mut rt, parse_tables, start, &tokens), f[2])
            }
            k => panic!("unknown test {k}"),
        };
        checked += 1;
        if got != expected {
            failed += 1;
            if failed <= 10 {
                eprintln!("{line}\n  got {got}");
            }
        }
    }
    eprintln!("{checked} checked");
    assert!(checked > 60);
    assert_eq!(failed, 0, "{failed} of {checked} differ");
}
