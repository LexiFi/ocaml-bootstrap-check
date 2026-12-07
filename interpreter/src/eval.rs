//! Running the compiled code (see compile.rs): frames, calls (labels,
//! partial applications, tail calls), and each kind of Code and Matcher.

use std::rc::Rc;

use crate::ast::*;
use crate::compile::*;
use crate::disambiguate::*;
use crate::env::*;
use crate::interp::*;
use crate::modules::Module;
use crate::runtime::fail::{Fail, Res};
use crate::runtime::mlvalues::{Value, tag};
use crate::translprim::Special;

// -- Running ----------------------------------------------------------------------------------

/// Labels: the result of `assign` for a parameter without an argument, or
/// an optional parameter that gets None.
const NOT_ASSIGNED: i64 = -1;
const ELIMINATED: i64 = -2;

/// The name of an argument's label: "l" for "~l" or "?l", "" for "".
fn label_name(label: &[u8]) -> &[u8] {
    if label.is_empty() { label } else { &label[1..] }
}

/// Labelled and optional arguments are matched with parameters at run
/// time, following what the type checker does at compile time
/// (collect_apply_args in typing/typecore.ml), with the parameters of the
/// closure being applied standing for the type of the function:
///
/// - each parameter, in order, takes the first argument with its label
///   (the first unlabelled argument for an unlabelled parameter); `~l:e`
///   given for an optional parameter `?l` is passed as `Some e`;
/// - an optional parameter without an argument is "eliminated" (gets None)
///   if an unlabelled argument remains to be matched at that point;
/// - other parameters without an argument stay missing: the result is a
///   partial application;
/// - arguments not matched by any parameter are for the result of the
///   function;
/// - as an exception, if all arguments are unlabelled and there are at
///   least as many of them as (non-optional) parameters, at least one of
///   which is labelled, labels are ignored: arguments are matched in
///   order, and optional parameters are eliminated.
///
/// Match the arguments (given by their labels) with the parameters of a
/// closure (those still missing, if `filled`): the index of the argument
/// of each parameter (or NOT_ASSIGNED or ELIMINATED).
fn assign(fc: &FunCode, filled: Option<&[Value]>, missing: Value, labels: &[Name]) -> Vec<i64> {
    let n = labels.len();
    let np = fc.params.len();
    let mut remaining: Vec<usize> = (0..n).collect();
    let all_unlabelled = labels.iter().all(|l| l.is_empty());
    let has_arg = |i: usize| filled.is_some_and(|f| f[i] != missing);
    let (mut labelled_required, mut required) = (false, 0);
    let mut assignment = vec![NOT_ASSIGNED; np];
    for (i, p) in fc.params.iter().enumerate() {
        if has_arg(i) {
            continue;
        }
        if !p.optional {
            required += 1;
            if !p.label.is_empty() {
                labelled_required = true;
            }
        }
    }
    let ignore_labels = all_unlabelled && labelled_required && n >= required;
    for i in 0..np {
        if has_arg(i) {
            continue;
        }
        if remaining.is_empty() {
            break;
        }
        let p = fc.params[i];
        if ignore_labels {
            if p.optional {
                assignment[i] = ELIMINATED;
            } else {
                assignment[i] = remaining.remove(0) as i64;
            }
            continue;
        }
        if let Some(k) = remaining.iter().position(|&j| label_name(&labels[j]) == &*p.label) {
            assignment[i] = remaining.remove(k) as i64;
        } else if p.optional && remaining.iter().any(|&j| labels[j].is_empty()) {
            assignment[i] = ELIMINATED;
        }
    }
    assignment
}

/// The result of giving arguments to a closure (saturate): it has all its
/// arguments, and `code` is to run (for `closure`) with the values of its
/// parameters `args`, then applied to the `rest` of the arguments, if
/// any; or it does not, and the result is the closure partially applied.
enum Sat {
    Partial(Value),
    Full { code: Rc<FunCode>, closure: Value, args: Vec<Value>, rest: Vec<Value>, rest_labels: Option<Vec<Name>> },
}

impl Interp {
    // -- Frames --

    #[inline]
    fn get(&self, f: usize, g: Getter) -> Value {
        if g.captured { self.rt.heap.field(self.stack[f], CLOSURE_FIELDS + g.index) } else { self.stack[f + g.index] }
    }

    fn get_env(&self, f: usize, g: Getter) -> Rc<Env> {
        self.value_env(self.get(f, g)).clone()
    }

    fn set_slot(&mut self, f: usize, slot: usize, v: Value) {
        self.stack[f + slot] = v;
    }

    /// Is `name` a component of the module opened by one of the `hiding`
    /// environments?
    fn hidden(&self, f: usize, hiding: &[Getter], k: &[u8]) -> Option<Entry> {
        hiding.iter().find_map(|&g| self.value_env(self.get(f, g)).vars.borrow().get(k).cloned())
    }

    fn make_module_env(&mut self, me: &ModuleEnv, f: usize) -> Rc<Env> {
        let env = self.get_env(f, me.env);
        if me.entries.is_empty() {
            return env;
        }
        let mut vars = Table::new();
        for e in me.entries.iter().rev() {
            if self.hidden(f, &e.hiding, &e.key).is_none() {
                vars.set(e.key.clone(), Entry::Value(self.get(f, e.get)));
            }
        }
        new_env(new_vars(vars), Some(env))
    }

    fn run_post(&mut self, post: &Post, f: usize, env: &Rc<Env>) {
        let mut vars = Table::new();
        for (k, &slot) in post.keys.iter().zip(&post.slots) {
            let m = self.value_module(self.stack[f + slot]);
            vars.set(k.clone(), Entry::Module(m));
        }
        let e = new_env(new_vars(vars), Some(env.clone()));
        let v = self.env_value(&e);
        self.set_slot(f, post.env_slot, v);
    }

    // -- Functions --

    /// (a closure, partially applied or not)
    fn is_code(&self, g: Value) -> bool {
        self.is_function(g) && !matches!(self.functions[self.closure_function(g)], Function::Prim(_))
    }

    fn is_partial(&self, g: Value) -> bool {
        self.is_function(g) && self.closure_function(g) == PARTIAL
    }

    fn prim_of(&self, g: Value) -> Option<Rc<PrimDesc>> {
        if !self.is_function(g) {
            return None;
        }
        match &self.functions[self.closure_function(g)] {
            Function::Prim(p) => Some(p.clone()),
            _ => None,
        }
    }

    /// The closure, its code, and what it has of its arguments.
    fn closure_of(&self, g: Value) -> Value {
        if self.is_partial(g) { self.field(g, CLOSURE_FIELDS) } else { g }
    }

    fn closure_code(&self, g: Value) -> Rc<FunCode> {
        match &self.functions[self.closure_function(self.closure_of(g))] {
            Function::Code(fc) => fc.clone(),
            _ => unreachable!(),
        }
    }

    fn closure_filled(&self, g: Value) -> Option<Vec<Value>> {
        if !self.is_partial(g) {
            return None;
        }
        let b = self.field(g, CLOSURE_FIELDS + 1);
        Some((0..self.block_size(b)).map(|i| self.field(b, i)).collect())
    }

    fn closure_pending(&self, g: Value) -> Option<usize> {
        if !self.is_partial(g) {
            return None;
        }
        let p = self.field(g, CLOSURE_FIELDS + 2).int();
        if p < 0 { None } else { Some(p as usize) }
    }

    fn partial(&mut self, closure: Value, filled: &[Value], pending: Option<usize>) -> Value {
        let filled = self.rt.block(0, filled);
        let p = self.make_function(PARTIAL, 3);
        self.rt.heap.set_field(p, CLOSURE_FIELDS, closure);
        self.rt.heap.set_field(p, CLOSURE_FIELDS + 1, filled);
        self.rt.heap.set_field(p, CLOSURE_FIELDS + 2, Value::of_int(pending.map_or(-1, |p| p as i64)));
        p
    }

    /// A closure of `fc`, capturing values from the frame f where it is
    /// made (see FrameScope).
    fn closure(&mut self, id: usize, fc: &FunCode, f: usize) -> Value {
        let c = self.make_function(id, fc.captured.len());
        self.capture_values(c, fc, f);
        c
    }

    fn capture_values(&mut self, c: Value, fc: &FunCode, f: usize) {
        for (i, &g) in fc.captured.iter().enumerate() {
            let v = self.get(f, g);
            self.rt.heap.set_field(c, CLOSURE_FIELDS + i, v);
        }
    }

    /// Make the frame (fc.size slots, from `base`) in which to evaluate the
    /// body of the function `fc` for its closure `closure`, with its
    /// parameters bound to `args`. Default values of optional parameters are
    /// computed here, in order, in the scope of the previous parameters.
    fn bind_params(&mut self, fc: &FunCode, closure: Value, args: &[Value], base: usize) -> Res<()> {
        self.stack.resize(base + fc.size, Value::UNIT);
        self.stack[base] = closure;
        let n = fc.params.len();
        if fc.binders.is_empty() {
            self.stack[base + 1..base + 1 + n].copy_from_slice(&args[..n]);
            return Ok(());
        }
        for (i, b) in fc.binders.iter().enumerate() {
            let mut v = args[i];
            if let Some(d) = &b.default {
                v = if v == NONE { self.run(d, base)? } else { self.field(v, 0) };
            }
            let env = self.get_env(base, b.env);
            if !self.matches(&b.matcher, v, base, &env, None)? {
                return Err(self.location_exn(Predefined::MatchFailure, b.pat.loc.as_ref()));
            }
            if let Some(p) = &b.post {
                self.run_post(p, base, &env);
            }
        }
        Ok(())
    }

    /// Where the stack ends, with a margin: beyond, OCaml's Stack_overflow
    /// is raised. `size`: that of the stack, from here.
    pub fn set_stack_limit(&mut self, size: usize) {
        let here = 0u8;
        let addr = &here as *const u8 as usize;
        self.stack_limit = addr - size + STACK_MARGIN;
    }

    /// Call the function `fc` (of the closure `closure`) with the values of
    /// its parameters, then the tail calls it ends with: each in a frame
    /// here.
    pub fn run_fn(&mut self, fc: Rc<FunCode>, closure: Value, args: &[Value]) -> Res<Value> {
        let here = 0u8;
        if (&here as *const u8 as usize) < self.stack_limit {
            return Err(Fail::StackOverflow);
        }
        let base = self.stack.len();
        let r = self.run_frames(fc, closure, args, base);
        self.stack.truncate(base);
        r
    }

    fn run_frames(&mut self, mut fc: Rc<FunCode>, mut closure: Value, args: &[Value], base: usize) -> Res<Value> {
        self.bind_params(&fc, closure, args, base)?;
        loop {
            let v = self.run(&fc.body, base)?;
            if v != self.tail_call {
                return Ok(v);
            }
            fc = self.tail.code.take().unwrap();
            closure = self.tail.closure;
            let args = std::mem::take(&mut self.tail.args);
            self.stack.truncate(base);
            let r = self.bind_params(&fc, closure, &args, base);
            self.tail.args = args;
            r?;
        }
    }

    /// A tail call: the function, its closure, and its arguments, copied
    /// (the frame of the caller goes away).
    fn tail_call(&mut self, fc: Rc<FunCode>, closure: Value, args: &[Value]) -> Res<Value> {
        self.tail.code = Some(fc);
        self.tail.closure = closure;
        self.tail.args.clear();
        self.tail.args.extend_from_slice(args);
        Ok(self.tail_call)
    }

    /// `Some v`, for an argument `~l:e` (of value v) given for an optional
    /// parameter `?l`: the type checker wraps it in `Some`, which is a
    /// constant if e is (see is_static), the same value each time.
    fn some(&mut self, e: Option<&'static Expr>, v: Value) -> Value {
        let Some(e) = e else { return self.make_block(0, &[v]) };
        let s = self.static_of(e);
        if !self.is_static(&s, v) {
            return self.make_block(0, &[v]);
        }
        if let Some(&c) = self.caches.some_constants.get(&addr(e)) {
            return c;
        }
        let c = self.make_block(0, &[v]);
        self.caches.some_constants.insert(addr(e), c);
        c
    }

    /// Give arguments to the closure `g`. `assignment` is the result of
    /// `assign` for these arguments if already known; `exprs`, the
    /// expressions of the arguments, if known (see some).
    fn saturate(
        &mut self,
        g: Value,
        values: &[Value],
        labels: Option<&[Name]>,
        assignment: Option<Vec<i64>>,
        exprs: Option<&'static [Expr]>,
    ) -> Res<Sat> {
        let fc = self.closure_code(g);
        let np = fc.params.len();
        let n = values.len();
        let old = self.closure_filled(g);
        let pending = self.closure_pending(g);
        let closure = self.closure_of(g);
        if old.is_none() && labels.is_none() && fc.plain_arity.is_some() {
            // Fast path: no labels
            if n < np {
                let mut filled = values.to_vec();
                filled.resize(np, self.missing);
                return Ok(Sat::Partial(self.partial(closure, &filled, None)));
            }
            return Ok(Sat::Full {
                code: fc,
                closure,
                args: values[..np].to_vec(),
                rest: values[np..].to_vec(),
                rest_labels: None,
            });
        }
        let unlabelled: Vec<Name>;
        let labels = match labels {
            Some(l) => l,
            None => {
                unlabelled = vec![Name::from(&b""[..]); n];
                &unlabelled
            }
        };
        let assignment = match assignment {
            Some(a) => a,
            None => assign(&fc, old.as_deref(), self.missing, labels),
        };
        let mut filled = old.unwrap_or_else(|| vec![self.missing; np]);
        let mut used = vec![false; n];
        for i in 0..np {
            let j = assignment[i];
            if j == NOT_ASSIGNED {
                continue;
            }
            if j == ELIMINATED {
                filled[i] = NONE;
                continue;
            }
            let j = j as usize;
            used[j] = true;
            filled[i] = if fc.params[i].optional && labels[j].first() == Some(&b'~') {
                self.some(exprs.map(|e| &e[j]), values[j])
            } else {
                values[j]
            };
        }
        // the rest: the pending arguments, then those left over
        let mut rest_labels = Vec::new();
        let mut rest = Vec::new();
        if let Some(p) = pending {
            rest_labels.extend(self.pendings[p].labels.iter().cloned());
            rest.extend_from_slice(&self.pendings[p].values);
        }
        for j in 0..n {
            if !used[j] {
                rest_labels.push(labels[j].clone());
                rest.push(values[j]);
            }
        }
        if filled.contains(&self.missing) {
            self.pendings.push(Pending { labels: rest_labels, values: rest });
            let id = self.pendings.len() - 1;
            return Ok(Sat::Partial(self.partial(closure, &filled, Some(id))));
        }
        let all_unlabelled = rest_labels.iter().all(|l| l.is_empty());
        Ok(Sat::Full {
            code: fc,
            closure,
            args: filled,
            rest,
            rest_labels: if all_unlabelled { None } else { Some(rest_labels) },
        })
    }

    /// Apply the function value `g` to the values of the arguments of an
    /// application (see saturate for `assignment` and `exprs`). All calls
    /// but the last are made here; the last one is a tail call if `tail`.
    fn call(
        &mut self,
        g: Value,
        values: &[Value],
        labels: Option<&[Name]>,
        assignment: Option<Vec<i64>>,
        exprs: Option<&'static [Expr]>,
        tail: bool,
    ) -> Res<Value> {
        let mut g = g;
        let mut values = values.to_vec();
        let mut labels: Option<Vec<Name>> = labels.map(|l| l.to_vec());
        let mut assignment = assignment;
        let mut exprs = exprs;
        loop {
            let result;
            if self.is_code(g) {
                let fc = self.closure_code(g);
                if labels.is_none() && !self.is_partial(g) && fc.plain_arity == Some(values.len()) {
                    // Fast path: exactly its arguments, no labels
                    return if tail { self.tail_call(fc, g, &values) } else { self.run_fn(fc, g, &values) };
                }
                let sat = self.saturate(g, &values, labels.as_deref(), assignment.take(), exprs.take())?;
                let Sat::Full { code, closure, args, rest, rest_labels } = sat else {
                    let Sat::Partial(p) = sat else { unreachable!() };
                    return Ok(p);
                };
                if rest.is_empty() {
                    return if tail { self.tail_call(code, closure, &args) } else { self.run_fn(code, closure, &args) };
                }
                result = self.run_fn(code, closure, &args)?;
                values = rest;
                labels = rest_labels;
            } else if let Some(p) = self.prim_of(g) {
                if labels.is_some() {
                    fatal(format!("labelled arguments for primitive {}", show(&p.name)));
                }
                let k = self.field(g, CLOSURE_FIELDS + 1).int() as usize;
                if k > 0 {
                    // the arguments it has, then these
                    let b = self.field(g, CLOSURE_FIELDS);
                    let mut all: Vec<Value> = (0..k).map(|i| self.field(b, i)).collect();
                    all.extend_from_slice(&values);
                    values = all;
                }
                if values.len() < p.arity {
                    let id = self.closure_function(g);
                    let f = self.make_function(id, 2);
                    let args = self.rt.block(0, &values);
                    self.rt.heap.set_field(f, CLOSURE_FIELDS, args);
                    self.rt.heap.set_field(f, CLOSURE_FIELDS + 1, Value::of_int(values.len() as i64));
                    return Ok(f);
                }
                result = self.call_prim(&p, &values[..p.arity])?;
                values.drain(..p.arity);
            } else {
                fatal("applying a non-function value");
            }
            if values.is_empty() {
                return Ok(result);
            }
            g = result;
        }
    }

    /// Apply the function value `g` to `values` (with their labels, if
    /// any).
    pub fn apply(&mut self, g: Value, values: &[Value], labels: Option<&[Name]>) -> Res<Value> {
        self.call(g, values, labels, None, None, false)
    }

    /// An application, once the function and its arguments are evaluated
    /// (without labels).
    fn apply_values(&mut self, g: Value, values: &[Value], tail: bool) -> Res<Value> {
        if self.is_function(g) {
            match &self.functions[self.closure_function(g)] {
                Function::Prim(p)
                    if p.arity == values.len() && self.field(g, CLOSURE_FIELDS + 1) == Value::of_int(0) =>
                {
                    let p = p.clone();
                    return self.call_prim(&p, values);
                }
                Function::Code(fc) if fc.plain_arity == Some(values.len()) => {
                    let fc = fc.clone();
                    return if tail { self.tail_call(fc, g, values) } else { self.run_fn(fc, g, values) };
                }
                _ => {}
            }
        }
        self.call(g, values, None, None, None, tail)
    }

    // -- Code --

    pub fn run(&mut self, c: &Code, f: usize) -> Res<Value> {
        match c {
            Code::Const(v) => Ok(*v),
            Code::VarLocal(g) => Ok(self.get(f, *g)),
            Code::VarEnv(v) => self.run_var_env(v, f),
            Code::VarHidden(v) => self.run_var_hidden(v, f),
            Code::Apply(a) => self.run_apply(a, f),
            Code::Special(a) => self.run_special(a, f),
            Code::Labelled(a) => self.run_labelled(a, f),
            Code::Fun(id, fc) => Ok(self.closure(*id, fc, f)),
            Code::Construct(c) => self.run_construct(c, f, None),
            Code::Deferred(d) => self.run_deferred(d, f, None),
            Code::Tuple(t) => self.run_tuple(t, f),
            Code::Record(r) if r.build.base.is_some() => self.run_record_with_base(r, f),
            Code::Record(r) => self.run_record(r, f),
            Code::Variant(v) => self.run_variant(v, f),
            Code::Field(x) => self.run_field(x, f),
            Code::SetField(x) => self.run_set_field(x, f),
            Code::Array(items) => self.run_array(items, f),
            Code::Object(items) => self.run_object(items, f),
            Code::ExtensionConstructor(name, env) => {
                let env = self.get_env(f, *env);
                let c = self.names.constructor(&env, name, None, ARITY_UNKNOWN, None);
                if !c.extension {
                    fatal(format!("{} is not an extension constructor", show(name)))
                }
                Ok(self.by_name_values(&c).1)
            }
            Code::AtomicLoc(x) => {
                let (name, env, code) = &**x;
                let r = self.run(code, f)?;
                let env = self.get_env(f, *env);
                let i = self.names.field(&env, name, -1).index;
                Ok(self.make_block(0, &[r, Value::of_int(i as i64)]))
            }
            Code::If(x) => {
                let (cond, then_, else_) = &**x;
                if self.run(cond, f)? != Value::FALSE {
                    self.run(then_, f)
                } else {
                    match else_ {
                        Some(e) => self.run(e, f),
                        None => Ok(Value::UNIT),
                    }
                }
            }
            Code::Sequence(x) => {
                self.run(&x.0, f)?;
                self.run(&x.1, f)
            }
            Code::While(x) => {
                while self.run(&x.0, f)? != Value::FALSE {
                    self.run(&x.1, f)?;
                }
                Ok(Value::UNIT)
            }
            Code::For(x) => self.run_for(x, f),
            Code::Assert(cond, loc) => {
                // (`assert false` always raises, even with -noassert)
                if self.run(cond, f)? == Value::FALSE {
                    return Err(self.location_exn(Predefined::AssertFailure, loc.as_ref()));
                }
                Ok(Value::UNIT)
            }
            Code::LazyVar(x) => {
                let v = self.run(x, f)?;
                if self.is_float(v) || (v.is_block() && matches!(self.tag(v), tag::LAZY | tag::FORWARD | tag::FORCING))
                {
                    return Ok(self.make_block(tag::FORWARD, &[v]));
                }
                Ok(v)
            }
            Code::Lazy(id, fc) => {
                let thunk = self.closure(*id, fc, f);
                Ok(self.make_block(tag::LAZY, &[thunk]))
            }
            Code::LetRec(x) => self.run_let_rec(x, f),
            Code::LetVar(slot, x) => {
                let v = self.run(x, f)?;
                self.set_slot(f, *slot, v);
                Ok(Value::UNIT)
            }
            Code::LetPatterns(x) => self.run_let_patterns(x, f),
            Code::Match(m) => {
                let v = self.run(m.scrutinee.as_ref().unwrap(), f)?;
                self.select_or_fail(m, v, f)
            }
            Code::MatchTuple(m) => self.run_match_tuple(m, f),
            Code::MatchExn(m) => self.run_match_exn(m, f),
            Code::Try(x) => self.run_try(&x.0, &x.1, f),
            Code::LetEnv(c) => self.run_let_env(c, f),
            Code::Pack(m) => {
                let module = self.run_module_expr(m, f)?;
                Ok(self.module_value(&module))
            }
        }
    }

    fn run_typed(&mut self, c: &Code, f: usize, t: Option<&Rc<TypeInfo>>) -> Res<Value> {
        match c {
            Code::Construct(c) => self.run_construct(c, f, t),
            Code::Deferred(d) => self.run_deferred(d, f, t),
            _ => self.run(c, f),
        }
    }

    // -- Variables and constants --

    /// The value of __LOC__ and the like at location `loc` (as computed by
    /// Translprim.lambda_of_loc): a constant, the same value each time.
    fn compute_location_value(&mut self, kind: &[u8], loc: Option<&Loc>) -> Value {
        let (file, line, col, end_col) = match loc {
            Some(l) => (l.file.to_vec(), l.line, l.col, l.end_col),
            None => (Vec::new(), 0, 0, 0),
        };
        match kind {
            b"FILE" => self.string(&file),
            b"LINE" => Value::of_int(line),
            b"LOC" => {
                let s = format!("File \"{}\", line {line}, characters {col}-{end_col}", show(&file));
                self.string(s.as_bytes())
            }
            b"POS" => {
                let f = self.string(&file);
                self.make_block(0, &[f, Value::of_int(line), Value::of_int(col), Value::of_int(end_col)])
            }
            b"MODULE" => {
                let base = file.rsplit(|&c| c == b'/').next().unwrap_or(&[]);
                let mut name = base.split(|&c| c == b'.').next().unwrap_or(&[]).to_vec();
                if let Some(c) = name.first_mut() {
                    *c = c.to_ascii_uppercase();
                }
                self.string(&name)
            }
            _ => fatal(format!("unsupported primitive %loc_{}", show(kind))),
        }
    }

    fn location_value(&mut self, kind: &[u8], loc: Option<&Loc>) -> Value {
        let k = match loc {
            Some(l) => format!("{} {}:{}:{}:{}", show(kind), show(&l.file), l.line, l.col, l.end_col),
            None => format!("{} ", show(kind)),
        };
        if let Some(&v) = self.caches.location_values.get(k.as_bytes()) {
            return v;
        }
        let v = self.compute_location_value(kind, loc);
        self.caches.location_values.insert(k.into_bytes(), v);
        v
    }

    /// The value v of a variable used at `loc`; for __LOC__ and the like,
    /// its value there: it depends on where it is used.
    fn located(&mut self, v: Value, loc: Option<&Loc>) -> Value {
        match self.loc_prim_kind(v) {
            Some(kind) => self.location_value(&kind, loc),
            None => v,
        }
    }

    /// The value v of a variable at a use: for an external without
    /// parameters, the value of its primitive now.
    fn used(&mut self, v: Value) -> Res<Value> {
        let Some(prim) = self.prim_at_use_function(v) else { return Ok(v) };
        let p = self.prim_of(prim).unwrap();
        self.call_prim(&p, &[Value::UNIT])
    }

    fn entry_value(e: Entry, name: &[u8]) -> Value {
        match e {
            Entry::Value(v) => v,
            _ => fatal(format!("{} is not a value", show(name))),
        }
    }

    /// A variable looked up in the environment (once for each environment:
    /// the last is remembered).
    fn run_var_env(&mut self, c: &VarCode, f: usize) -> Res<Value> {
        let env_v = self.get(f, c.env);
        if let Some((e, v)) = c.last.get()
            && e == env_v
        {
            return self.used(v);
        }
        let env = self.value_env(env_v).clone();
        let entry = match &c.path {
            Some(path) => lookup_component(&module_path(&env, path), Ns::Value, &c.name),
            None => match env_find(&env, &c.key) {
                Some(entry) => entry,
                None => fatal_at(c.loc.as_ref(), format!("Unbound value {}", show(&c.name))),
            },
        };
        let v = Self::entry_value(entry, &c.name);
        let v = self.located(v, c.loc.as_ref());
        c.last.set(Some((env_v, v)));
        self.used(v)
    }

    fn run_var_hidden(&mut self, c: &VarCode, f: usize) -> Res<Value> {
        if let Some(e) = self.hidden(f, &c.hiding, &c.key) {
            let v = Self::entry_value(e, &c.name);
            let v = self.located(v, c.loc.as_ref());
            return self.used(v);
        }
        Ok(self.get(f, c.local))
    }

    // -- Applications --

    /// f e1 ... en, without labels: the arguments right to left, then the
    /// function.
    #[inline(never)]
    fn run_apply(&mut self, c: &ApplyCode, f: usize) -> Res<Value> {
        let n = c.args.len();
        if n <= 4 {
            let mut values = [Value::UNIT; 4];
            for i in (0..n).rev() {
                values[i] = self.run(&c.args[i], f)?;
            }
            let g = self.run(&c.func, f)?;
            return self.apply_values(g, &values[..n], c.tail);
        }
        let mut values = vec![Value::UNIT; n];
        for i in (0..n).rev() {
            values[i] = self.run(&c.args[i], f)?;
        }
        let g = self.run(&c.func, f)?;
        self.apply_values(g, &values, c.tail)
    }

    /// e1 && e2 and e1 || e2 (if && and || are the primitives): the second
    /// operand is in tail position, and only evaluated if needed. x |> f
    /// and f @@ x: ocamlc compiles them as f x, x first.
    #[inline(never)]
    fn run_special(&mut self, c: &ApplyCode, f: usize) -> Res<Value> {
        let g = self.run(&c.func, f)?;
        if let Some(p) = self.prim_of(g)
            && self.field(g, CLOSURE_FIELDS + 1) == Value::of_int(0)
        {
            if p.special == Special::SeqAnd || p.special == Special::SeqOr {
                let is_and = p.special == Special::SeqAnd;
                if (self.run(&c.args[0], f)? != Value::FALSE) != is_and {
                    return Ok(Value::of_bool(!is_and));
                }
                return self.run(c.a1_tail.as_ref().unwrap_or(&c.args[1]), f);
            }
            if c.revapply != Special::Ordinary && p.special == c.revapply {
                let (x, h) = if p.special == Special::RevApply {
                    let x = self.run(&c.args[0], f)?;
                    (x, self.run(&c.args[1], f)?)
                } else {
                    let x = self.run(&c.args[1], f)?;
                    (x, self.run(&c.args[0], f)?)
                };
                return self.apply_values(h, &[x], c.tail);
            }
        }
        // Not one of those primitives: an ordinary application (the
        // arguments right to left; the function, a variable, was looked up
        // first, which has no effect)
        let v1 = self.run(&c.args[1], f)?;
        let v0 = self.run(&c.args[0], f)?;
        self.apply_values(g, &[v0, v1], c.tail)
    }

    /// An application with labels. As in ocamlc, arguments are evaluated
    /// right to left in the order of the parameters they are matched with
    /// (whatever their order in the source), after the arguments that are
    /// for the result of the function. To know that order, the function is
    /// evaluated first, if this has no side effect (it is a variable);
    /// otherwise, the arguments are evaluated right to left in the order of
    /// the source, then the function.
    #[inline(never)]
    fn run_labelled(&mut self, c: &ApplyCode, f: usize) -> Res<Value> {
        let n = c.args.len();
        let labels = c.labels.unwrap();
        let mut values = vec![Value::UNIT; n];
        let g;
        if c.is_var {
            g = self.run(&c.func, f)?;
            if self.is_code(g) {
                let fc = self.closure_code(g);
                let filled = self.closure_filled(g);
                let assignment = assign(&fc, filled.as_deref(), self.missing, labels);
                let mut used = vec![false; n];
                for &j in &assignment {
                    if j >= 0 {
                        used[j as usize] = true;
                    }
                }
                // the arguments left over, right to left, then those of the
                // parameters, from the last one
                for j in (0..n).rev() {
                    if !used[j] {
                        values[j] = self.run(&c.args[j], f)?;
                    }
                }
                for i in (0..fc.params.len()).rev() {
                    let j = assignment[i];
                    if j >= 0 {
                        values[j as usize] = self.run(&c.args[j as usize], f)?;
                    }
                }
                return self.call(g, &values, Some(labels), Some(assignment), Some(c.exprs), c.tail);
            }
            for j in (0..n).rev() {
                values[j] = self.run(&c.args[j], f)?;
            }
        } else {
            for j in (0..n).rev() {
                values[j] = self.run(&c.args[j], f)?;
            }
            g = self.run(&c.func, f)?;
        }
        self.call(g, &values, Some(labels), None, Some(c.exprs), c.tail)
    }

    // -- Constructors, tuples, records --

    /// Is the expression, whose value is v, a constant? As ocamlc compiles
    /// them (Translcore), constructors (but extension constructors),
    /// tuples, polymorphic variants and immutable records whose arguments
    /// are constants are constants: the same block each time they are
    /// evaluated (this matters for Marshal, which shares physically equal
    /// values).
    fn is_static(&self, s: &Static, v: Value) -> bool {
        match s {
            Static::Const => true,
            Static::Construct { no_arg, shared } => {
                (*no_arg && (v.is_int() || (self.is_block(v) && self.tag(v) == tag::BY_NAME && self.block_size(v) == 1)))
                    || shared.is(v)
            }
            Static::Shared(shared) => shared.is(v),
            Static::Never => false,
        }
    }

    /// Is the record built by `b` (without base), whose value is `v`, of
    /// type `record`, a constant (see is_static)?
    fn static_record(&mut self, b: &RecordBuilder, record: &RecordType, v: Value) -> bool {
        // (record.offset: an inline record, of a constructor by name; those
        // of extension constructors are never constants, see run_construct)
        if b.base.is_some() || record.unboxed || record.mutable.iter().any(|&m| m) {
            return false;
        }
        for fi in &b.fields {
            let x = self.get_field(v, record.index(&fi.name));
            if !self.is_static(&fi.is_static, x) {
                return false;
            }
        }
        true
    }

    fn field_value(&mut self, fi: &FieldInit, f: usize, record: &RecordType) -> Res<Value> {
        if fi.typed {
            let t = record.field_type(&fi.name);
            return self.run_typed(&fi.code, f, t.as_ref());
        }
        self.run(&fi.code, f)
    }

    /// As in ocamlc, the base is evaluated first (unless given: `base`),
    /// then the fields in reverse order of the type definition (whatever
    /// their order in the source).
    fn build_record(
        &mut self,
        b: &RecordBuilder,
        f: usize,
        record: &Rc<RecordType>,
        t: u8,
        base: Option<Value>,
    ) -> Res<Value> {
        let base = match (&b.base, base) {
            (Some(code), None) => Some(self.run(code, f)?),
            (_, base) => base,
        };
        if record.unboxed {
            // a single field: the record is its value
            return self.field_value(&b.fields[0], f, record);
        }
        let existing = b.orders.borrow().iter().find(|o| Rc::ptr_eq(&o.record, record)).cloned();
        let order = match existing {
            Some(o) => o,
            None => {
                // (index, field) by decreasing index
                let mut pairs: Vec<(usize, usize)> =
                    b.fields.iter().enumerate().map(|(k, fi)| (record.index(&fi.name), k)).collect();
                pairs.sort_by_key(|&(i, _)| std::cmp::Reverse(i));
                let (indices, which) = pairs.into_iter().unzip();
                let o = Rc::new(RecordOrder { record: record.clone(), indices, which });
                b.orders.borrow_mut().insert(0, o.clone());
                o
            }
        };
        let size = match (&b.base, base) {
            (Some(_), Some(base)) => self.block_size(base),
            _ => {
                if b.fields.len() != record.n {
                    fatal("some record fields are undefined");
                }
                record.size()
            }
        };
        let mut values = vec![Value::UNIT; size];
        if let (Some(_), Some(base)) = (&b.base, base) {
            for (i, v) in values.iter_mut().enumerate() {
                *v = self.get_field(base, i);
            }
        }
        for k in 0..b.fields.len() {
            values[order.indices[k]] = self.field_value(&b.fields[order.which[k]], f, record)?;
        }
        values[record.offset + record.n] = self.descriptor(record);
        Ok(self.make_block(t, &values))
    }

    /// The tuple of a TupleCode.
    fn run_tuple(&mut self, c: &TupleCode, f: usize) -> Res<Value> {
        if let SharedState::Value(v) = c.shared.get() {
            return Ok(v);
        }
        let n = c.codes.len();
        let mut values = vec![Value::UNIT; n];
        for i in (0..n).rev() {
            values[i] = self.run(&c.codes[i], f)?;
        }
        let block = self.make_block(0, &values);
        if c.shared.unknown() {
            let is_constant = (0..n).all(|i| self.is_static(&c.statics[i], values[i]));
            c.shared.set(is_constant, block);
        }
        Ok(block)
    }

    /// For a constructor with an argument: builds its value, once the
    /// constructor is resolved. (c is not unboxed without a record: see
    /// run_construct)
    fn build_construct(&mut self, cc: &ConstructCode, x: &Constructor, f: usize) -> Res<Value> {
        if x.arity == 0 {
            fatal_at(
                cc.where_.as_ref(),
                format!("constructor {} applied to an argument (wrong constructor of that name?)", show(&x.name)),
            );
        }
        let arg = cc.arg.as_ref().unwrap();
        if x.by_name {
            // [name; arg]: one argument, whatever the arity (see env.rs,
            // Constructor)
            let a = match arg {
                ConstructArg::Record(r) => match &x.record {
                    Some(record) => self.build_record(&r.build, f, record, 0, None)?,
                    None => self.run_record_code(r, f)?,
                },
                ConstructArg::Tuple(t, typed) => {
                    // (the arguments take their types if declared)
                    let n = t.codes.len();
                    let mut values = vec![Value::UNIT; n];
                    for i in (0..n).rev() {
                        values[i] = if typed[i] && x.arity as usize == n {
                            let at = argument_type(x, i);
                            self.run_typed(&t.codes[i], f, at.as_ref())?
                        } else {
                            self.run(&t.codes[i], f)?
                        };
                    }
                    self.make_block(0, &values)
                }
                ConstructArg::Other(..) => self.run_whole(arg, f, Some(x))?,
            };
            let name = self.by_name_values(x).0;
            return Ok(self.make_block(tag::BY_NAME, &[name, a]));
        }
        if let Some(record) = &x.record {
            let ConstructArg::Record(r) = arg else { fatal(format!("constructor {} expects a record", show(&x.name))) };
            let t = if x.by_name { tag::BY_NAME } else { x.tag as u8 };
            let block = self.build_record(&r.build, f, record, t, None)?;
            if let Some(slot) = x.slot {
                self.rt.heap.set_field(block, 0, slot);
            }
            if x.by_name {
                let (name, _) = self.by_name_values(x);
                self.rt.heap.set_field(block, 0, name);
            }
            return Ok(block);
        }
        let offset = x.offset();
        let mut args = vec![Value::UNIT; offset + x.arity as usize];
        if x.arity == 1 {
            args[offset] = self.run_whole(arg, f, Some(x))?;
        } else {
            let ConstructArg::Tuple(t, typed) = arg else {
                fatal(format!("constructor {} expects {} arguments", show(&x.name), x.arity))
            };
            if t.codes.len() != x.arity as usize {
                fatal(format!("constructor {} expects {} arguments", show(&x.name), x.arity));
            }
            for i in (0..x.arity as usize).rev() {
                args[offset + i] = if typed[i] {
                    let at = argument_type(x, i);
                    self.run_typed(&t.codes[i], f, at.as_ref())?
                } else {
                    self.run(&t.codes[i], f)?
                };
            }
        }
        if let Some(slot) = x.slot {
            args[0] = slot;
            return Ok(self.make_block(0, &args));
        }
        if x.by_name {
            args[0] = self.by_name_values(x).0;
            return Ok(self.make_block(tag::BY_NAME, &args));
        }
        Ok(self.make_block(x.tag as u8, &args))
    }

    /// The value of the argument of a constructor of arity 1 (taking the
    /// type of the argument if `x` is given).
    fn run_whole(&mut self, arg: &ConstructArg, f: usize, x: Option<&Constructor>) -> Res<Value> {
        match arg {
            ConstructArg::Record(r) => self.run_record_code(r, f),
            ConstructArg::Tuple(t, _) => self.run_tuple(t, f),
            ConstructArg::Other(code, typed, _) => match x {
                Some(x) if *typed => {
                    let at = argument_type(x, 0);
                    self.run_typed(code, f, at.as_ref())
                }
                _ => self.run(code, f),
            },
        }
    }

    /// A constructor without argument.
    fn construct_constant(&mut self, x: &Constructor, cc: &ConstructCode) -> Value {
        if x.arity != 0 {
            fatal_at(
                cc.where_.as_ref(),
                format!("constructor {} used without its argument (wrong constructor of that name?)", show(&x.name)),
            );
        }
        let v = if x.by_name { self.by_name_values(x).1 } else { x.slot.unwrap_or(Value::of_int(x.tag)) };
        if cc.shared.unknown() {
            cc.shared.set(x.slot.is_none(), v);
        }
        v
    }

    fn run_construct(&mut self, cc: &ConstructCode, f: usize, t: Option<&Rc<TypeInfo>>) -> Res<Value> {
        let env = self.get_env(f, cc.env);
        let mut hint = t.map(type_hint);
        if let Some(annot) = &cc.annot {
            hint = annotation_hint(annot, &env);
        }
        let x = self.names.node_constructor(&cc.resolved, hint.as_ref(), &env, cc.where_.as_ref());
        let Some(arg) = &cc.arg else { return Ok(self.construct_constant(&x, cc)) };
        if x.unboxed && x.record.is_none() {
            // the value is the argument
            return match &cc.tail_arg {
                Some(code) => self.run(code, f),
                None => self.run_whole(arg, f, None),
            };
        }
        if let SharedState::Value(v) = cc.shared.get() {
            return Ok(v);
        }
        let v = self.build_construct(cc, &x, f)?;
        if cc.shared.unknown() {
            // (exceptions are not constants: ocamlc allocates them)
            let mut is_constant = x.slot.is_none() && !x.unboxed && !x.extension;
            if is_constant && x.by_name {
                let a = self.field(v, 1);
                is_constant = match arg {
                    ConstructArg::Record(r) => match &x.record {
                        Some(record) => self.static_record(&r.build, record, a),
                        None => r.shared.is(a),
                    },
                    ConstructArg::Tuple(t, _) => (0..t.codes.len()).all(|i| {
                        let y = self.field(a, i);
                        self.is_static(&t.statics[i], y)
                    }),
                    ConstructArg::Other(_, _, s) => self.is_static(s, a),
                };
            } else if is_constant {
                is_constant = match (arg, &x.record) {
                    (ConstructArg::Record(r), Some(record)) => self.static_record(&r.build, record, v),
                    _ if x.arity == 1 => {
                        let a = self.field(v, x.offset());
                        match arg {
                            ConstructArg::Other(_, _, s) => self.is_static(s, a),
                            ConstructArg::Tuple(t, _) => t.shared.is(a),
                            ConstructArg::Record(r) => r.shared.is(a),
                        }
                    }
                    (ConstructArg::Tuple(t, _), _) => (0..x.arity as usize).all(|i| {
                        let a = self.field(v, x.offset() + i);
                        self.is_static(&t.statics[i], a)
                    }),
                    _ => false,
                };
            }
            cc.shared.set(is_constant, v);
        }
        Ok(v)
    }

    fn run_deferred(&mut self, d: &DeferredCode, f: usize, t: Option<&Rc<TypeInfo>>) -> Res<Value> {
        let existing = d.compiled.borrow().clone();
        let code = match existing {
            Some(c) => c,
            None => {
                let c = Rc::new(self.compile(d.e, &d.sc, d.tail));
                *d.compiled.borrow_mut() = Some(c.clone());
                c
            }
        };
        self.run_typed(&code, f, t)
    }

    fn run_record_code(&mut self, r: &RecordCode, f: usize) -> Res<Value> {
        if r.build.base.is_some() { self.run_record_with_base(r, f) } else { self.run_record(r, f) }
    }

    fn run_record(&mut self, r: &RecordCode, f: usize) -> Res<Value> {
        if let SharedState::Value(v) = r.shared.get() {
            return Ok(v);
        }
        let env = self.get_env(f, r.env);
        let record = self.names.record_type(&env, &r.names, true, -1);
        let v = self.build_record(&r.build, f, &record, 0, None)?;
        if r.shared.unknown() {
            let s = self.static_record(&r.build, &record, v);
            r.shared.set(s, v);
        }
        Ok(v)
    }

    /// { base with ... }: the base is evaluated first; its record type is
    /// that of the result
    fn run_record_with_base(&mut self, r: &RecordCode, f: usize) -> Res<Value> {
        let b = self.run(r.build.base.as_ref().unwrap(), f)?;
        let env = self.get_env(f, r.env);
        let is_block = self.is_block(b);
        let mut record = if is_block { self.record_type_of(b) } else { None };
        if let Some(rt) = &record
            && !r.names.iter().all(|n| rt.has_field(short_name(n)))
        {
            record = None;
        }
        let record = match record {
            Some(rt) => rt,
            None => {
                self.names.record_type(&env, &r.names, false, if is_block { self.block_size(b) as i64 } else { -1 })
            }
        };
        self.build_record(&r.build, f, &record, 0, Some(b))
    }

    fn run_variant(&mut self, c: &VariantCode, f: usize) -> Res<Value> {
        if let SharedState::Value(v) = c.shared.get() {
            return Ok(v);
        }
        let a = self.run(&c.arg, f)?;
        let block = self.make_block(0, &[c.hash, a]);
        if c.shared.unknown() {
            let s = self.is_static(&c.arg_static, a);
            c.shared.set(s, block);
        }
        Ok(block)
    }

    fn annotated_position(&self, c: &FieldCode, env_v: Value) -> Option<usize> {
        if let Some((e, p)) = c.annotated.get()
            && e == env_v
        {
            return p;
        }
        let env = self.value_env(env_v);
        let mut position = None;
        if let Some(Entry::Type(t)) = env_find_path(env, Ns::Type, c.annot.as_ref().unwrap()) {
            let info = resolve_type(&t);
            if let Some(r) = info.record.get() {
                position = r.positions.get(&c.short).copied();
            }
        }
        c.annotated.set(Some((env_v, position)));
        position
    }

    fn run_field(&mut self, c: &FieldCode, f: usize) -> Res<Value> {
        let r = self.run(&c.record, f)?;
        let size = if self.is_block(r) { self.block_size(r) as i64 } else { -1 };
        if size >= 0 {
            if let Some(rt) = self.record_type_of(r)
                && let Some(&p) = rt.positions.get(&c.short)
            {
                return Ok(self.get_field(r, p));
            }
            if c.annot.is_some() {
                let env_v = self.get(f, c.env);
                if let Some(p) = self.annotated_position(c, env_v)
                    && (p as i64) < size
                {
                    return Ok(self.get_field(r, p));
                }
            }
        }
        let env = self.get_env(f, c.env);
        let fld = self.names.field(&env, &c.name, size);
        if fld.record.unboxed {
            return Ok(r);
        }
        if fld.index as i64 >= size {
            fatal_at(
                c.where_.as_ref(),
                format!("field {}: no record type with this field has {size} fields", show(&c.name)),
            );
        }
        Ok(self.get_field(r, fld.index))
    }

    fn run_set_field(&mut self, c: &SetFieldCode, f: usize) -> Res<Value> {
        let v = self.run(&c.value, f)?;
        let r = self.run(&c.record, f)?;
        let position = self.record_type_of(r).and_then(|rt| rt.positions.get(short_name(&c.name)).copied());
        let i = match position {
            Some(p) => p,
            None => {
                let env = self.get_env(f, c.env);
                self.names.field(&env, &c.name, self.block_size(r) as i64).index
            }
        };
        self.set_field(r, i, v);
        Ok(Value::UNIT)
    }

    fn run_array(&mut self, items: &[Code], f: usize) -> Res<Value> {
        let n = items.len();
        let mut values = vec![Value::UNIT; n];
        for i in (0..n).rev() {
            values[i] = self.run(&items[i], f)?;
        }
        Ok(self.make_array(&values))
    }

    /// As built by CamlinternalOO: [methods; id; variables...] (there are
    /// no methods)
    fn run_object(&mut self, items: &[Code], f: usize) -> Res<Value> {
        let mut values = vec![Value::UNIT; items.len() + 2];
        for (i, c) in items.iter().enumerate() {
            values[i + 2] = self.run(c, f)?;
        }
        values[0] = Value::of_int(0);
        values[1] = Value::of_int(self.rt.heap.fresh_oo_id());
        Ok(self.make_block(tag::OBJECT, &values))
    }

    // -- Control --

    fn run_for(&mut self, c: &ForCode, f: usize) -> Res<Value> {
        // the bounds are evaluated left to right (as in ocamlc)
        let start = self.run(&c.start, f)?.int();
        let stop = self.run(&c.stop, f)?.int();
        let mut i = start;
        while if c.upward { i <= stop } else { i >= stop } {
            if let Some(slot) = c.slot {
                self.set_slot(f, slot, Value::of_int(i));
            }
            self.run(&c.body, f)?;
            if c.upward {
                i += 1;
            } else {
                i -= 1;
            }
        }
        Ok(Value::UNIT)
    }

    // -- Let, match, try --

    fn run_let_rec(&mut self, c: &LetRecCode, f: usize) -> Res<Value> {
        for (slot, _) in &c.others {
            let d = self.rt.heap.alloc(DUMMY_SIZE, 0);
            self.set_slot(f, *slot, d);
        }
        for (slot, id, fc) in &c.functions {
            let v = self.closure(*id, fc, f);
            self.set_slot(f, *slot, v);
        }
        for (slot, _, fc) in &c.functions {
            let v = self.stack[f + slot];
            self.capture_values(v, fc, f);
        }
        let mut replaced = false;
        for (slot, code) in &c.others {
            let dummy = self.stack[f + slot];
            let v = self.run(code, f)?;
            if v.is_block() {
                if self.block_size(v) > DUMMY_SIZE {
                    fatal("let rec: a value too large");
                }
                self.rt.heap.overwrite(dummy, v);
            } else {
                self.set_slot(f, *slot, v);
                replaced = true;
            }
        }
        if replaced {
            for (slot, _, fc) in &c.functions {
                let v = self.stack[f + slot];
                self.capture_values(v, fc, f);
            }
        }
        Ok(Value::UNIT)
    }

    /// (the values don't see the variables: they are compiled in the scope
    /// before them)
    fn run_let_patterns(&mut self, c: &LetPatternsCode, f: usize) -> Res<Value> {
        let env = self.get_env(f, c.env);
        for b in &c.bindings {
            let v = self.run(&b.value, f)?;
            if !self.matches(&b.matcher, v, f, &env, None)? {
                return Err(self.location_exn(Predefined::MatchFailure, b.failure_loc.as_ref()));
            }
            if let Some(p) = &b.post {
                self.run_post(p, f, &env);
            }
        }
        Ok(Value::UNIT)
    }

    fn select_case(&mut self, cs: &Cases, v: Value, f: usize) -> Res<Option<Value>> {
        let env = self.get_env(f, cs.env);
        for cc in &cs.cases {
            if self.matches(&cc.matcher, v, f, &env, None)? {
                if let Some(p) = &cc.post {
                    self.run_post(p, f, &env);
                }
                let guard = match &cc.guard {
                    Some(g) => self.run(g, f)? != Value::FALSE,
                    None => true,
                };
                if guard {
                    return Ok(Some(self.run(&cc.body, f)?));
                }
            }
        }
        Ok(None)
    }

    fn select_or_fail(&mut self, m: &MatchCode, v: Value, f: usize) -> Res<Value> {
        match self.select_case(&m.cases, v, f)? {
            Some(r) => Ok(r),
            None => Err(self.location_exn(Predefined::MatchFailure, m.loc.as_ref())),
        }
    }

    /// match (e1, ..., en) with ...: ocamlc evaluates the components left
    /// to right (Matching.for_multiple_match; with exception cases, right
    /// to left, as tuples)
    fn run_match_tuple(&mut self, m: &MatchCode, f: usize) -> Res<Value> {
        let mut values = Vec::with_capacity(m.items.len());
        for c in &m.items {
            values.push(self.run(c, f)?);
        }
        let v = self.make_block(0, &values);
        self.select_or_fail(m, v, f)
    }

    /// match ... with exception p -> ...: only exceptions raised by the
    /// scrutinee are caught.
    fn run_match_exn(&mut self, m: &MatchCode, f: usize) -> Res<Value> {
        let v = match self.run(m.scrutinee.as_ref().unwrap(), f) {
            Ok(v) => v,
            Err(e) => {
                let exn = self.exception_value(e)?;
                return match self.select_case(m.exn_cases.as_ref().unwrap(), exn, f)? {
                    Some(r) => Ok(r),
                    None => Err(Fail::Raise(exn)),
                };
            }
        };
        self.select_or_fail(m, v, f)
    }

    fn run_try(&mut self, body: &Code, cases: &Cases, f: usize) -> Res<Value> {
        match self.run(body, f) {
            Ok(v) => Ok(v),
            Err(e) => {
                let exn = self.exception_value(e)?;
                match self.select_case(cases, exn, f)? {
                    Some(r) => Ok(r),
                    None => Err(Fail::Raise(exn)),
                }
            }
        }
    }

    // -- Modules in expressions --

    /// Exceptions in a `let module` are not qualified by a path.
    fn run_module_expr(&mut self, m: &ModuleExprCode, f: usize) -> Res<Rc<Module>> {
        let menv = self.make_module_env(&m.menv, f);
        self.eval_module_expr(m.mexpr, &menv, None)
    }

    fn run_let_env(&mut self, c: &LetEnvCode, f: usize) -> Res<Value> {
        let e = match &c.binding {
            LetEnv::Module(key, m) => {
                let module = self.run_module_expr(m, f)?;
                env1(key.clone(), Entry::Module(module), &self.get_env(f, c.env))
            }
            LetEnv::Open(m) => {
                let module = self.run_module_expr(m, f)?;
                let Some(vars) = module.vars().cloned() else { fatal("open of a functor") };
                new_env(vars, Some(self.get_env(f, c.env)))
            }
            LetEnv::Exception(decl) => {
                let env = self.get_env(f, c.env);
                self.declare_extension_constructors(std::slice::from_ref(*decl), &env)
            }
        };
        let v = self.env_value(&e);
        self.set_slot(f, c.slot, v);
        self.run(&c.body, f)
    }

    // -- Entry points --

    /// (the frame of an expression at the level of a structure: slot 1 is
    /// the environment)
    fn toplevel_frame(&mut self, size: usize, env: &Rc<Env>) -> usize {
        let base = self.stack.len();
        self.stack.resize(base + size, Value::UNIT);
        let v = self.env_value(env);
        self.stack[base + 1] = v;
        base
    }

    /// The value of the expression `expr` (at the level of a structure) in
    /// the environment `env`.
    pub fn eval_expr(&mut self, expr: &'static Expr, env: &Rc<Env>) -> Res<Value> {
        let c = match self.caches.compiled_exprs.get(&addr(expr)) {
            Some(c) => c.clone(),
            None => {
                let sc = toplevel_scope();
                let code = self.compile(expr, &sc, false);
                let c = Rc::new(Compiled { code, size: sc.frame.size.get(), names: Vec::new(), env_slots: Vec::new() });
                self.caches.compiled_exprs.insert(addr(expr), c.clone());
                c
            }
        };
        let base = self.toplevel_frame(c.size, env);
        let r = self.run(&c.code, base);
        self.stack.truncate(base);
        r
    }

    /// Evaluate the bindings of a `let` item of a structure; return the
    /// extended environment.
    pub fn eval_let(&mut self, rec_: bool, bindings: &'static [Binding], env: &Rc<Env>) -> Res<Rc<Env>> {
        let c = match self.caches.compiled_lets.get(&addr(bindings)) {
            Some(c) => c.clone(),
            None => {
                let sc = toplevel_scope();
                let (code, inner) = self.compile_bindings(rec_, bindings, &sc, None);
                let mut names = Vec::new();
                let mut env_slots = Vec::new();
                let mut s = &inner;
                while !Rc::ptr_eq(s, &sc) {
                    if s.kind == ScopeKind::Var {
                        names.push((s.name.clone().unwrap(), s.slot));
                    } else {
                        env_slots.push(s.slot); // modules: see bind_pattern
                    }
                    s = s.next.as_ref().unwrap();
                }
                let c = Rc::new(Compiled { code, size: sc.frame.size.get(), names, env_slots });
                self.caches.compiled_lets.insert(addr(bindings), c.clone());
                c
            }
        };
        let base = self.toplevel_frame(c.size, env);
        let r = self.run(&c.code, base);
        let mut vars = Table::new();
        if r.is_ok() {
            for &slot in &c.env_slots {
                let e = self.value_env(self.stack[base + slot]).clone();
                vars.update(&e.vars.borrow());
            }
            for (name, slot) in &c.names {
                vars.set(key(Ns::Value, name), Entry::Value(self.stack[base + slot]));
            }
        }
        self.stack.truncate(base);
        r?;
        Ok(new_env(new_vars(vars), Some(env.clone())))
    }

    // -- Format strings --

    /// When the expected type of a string literal is a format type, the
    /// type checker turns it into a format value `Format (fmt, "...")`
    /// (CamlinternalFormatBasics), where `fmt` is computed by
    /// CamlinternalFormat.fmt_ebb_of_string. Without types, we do this when
    /// a string is matched against the constructor Format, which is how
    /// the functions using formats (Printf.fprintf, (^^),
    /// string_of_format...) take them apart. (Once per string.)
    fn string_to_format(&mut self, s: Value, format: &Constructor) -> Res<Value> {
        if let Some(&v) = self.caches.formats.get(&s.0) {
            return Ok(v);
        }
        let Some(fmt_ebb_of_string) = self.fmt_ebb_of_string else { fatal("format string without CamlinternalFormat") };
        // fmt_ebb_of_string ~legacy_behavior:false s (-strict-formats is the
        // default), which returns Fmt_EBB fmt
        let no = self.make_block(0, &[Value::FALSE]);
        let labels: [Name; 2] = [b"?legacy_behavior".as_slice().into(), b"".as_slice().into()];
        let ebb = self.apply(fmt_ebb_of_string, &[no, s], Some(&labels))?;
        // (Fmt_EBB and Format are constructors by name)
        let fmt = self.field(ebb, if self.tag(ebb) == tag::BY_NAME { 1 } else { 0 });
        let result = if format.by_name {
            let name = self.by_name_values(format).0;
            let args = self.make_block(0, &[fmt, s]);
            self.make_block(tag::BY_NAME, &[name, args])
        } else {
            self.make_block(format.tag as u8, &[fmt, s])
        };
        self.caches.formats.insert(s.0, result);
        Ok(result)
    }

    // -- Patterns --

    pub fn matches(&mut self, m: &Matcher, v: Value, f: usize, env: &Rc<Env>, t: Option<&Rc<TypeInfo>>) -> Res<bool> {
        Ok(match m {
            Matcher::Any => true,
            Matcher::Var(slot) => {
                self.set_slot(f, *slot, v);
                true
            }
            Matcher::Construct(c) => return self.match_construct(c, v, f, env, t),
            Matcher::Const(k) => self.match_const(k, v),
            Matcher::Tuple(items) => {
                for (i, item) in items.iter().enumerate() {
                    let x = self.get_field(v, i);
                    if !self.matches(item, x, f, env, None)? {
                        return Ok(false);
                    }
                }
                true
            }
            Matcher::Array(items) => {
                if !self.is_block(v)
                    || (self.tag(v) != 0 && self.tag(v) != tag::DOUBLE_ARRAY)
                    || self.block_size(v) != items.len()
                {
                    return Ok(false);
                }
                for (i, item) in items.iter().enumerate() {
                    let x = self.get_field(v, i);
                    if !self.matches(item, x, f, env, None)? {
                        return Ok(false);
                    }
                }
                true
            }
            Matcher::Record(r) => return self.match_record_pattern(r, v, f, env, t),
            Matcher::Alias(inner, slot) => {
                if !self.matches(inner, v, f, env, None)? {
                    return Ok(false);
                }
                self.set_slot(f, *slot, v);
                true
            }
            // Both sides bind the same variables (in the same slots), so
            // bindings left over by a failed attempt on the left are
            // overwritten on the right.
            Matcher::Or(l, r) => self.matches(l, v, f, env, None)? || self.matches(r, v, f, env, None)?,
            Matcher::Range(low, high) => v.is_int() && *low <= v.int() && v.int() <= *high,
            Matcher::Variant(hash, arg) => match arg {
                None => v.is_int() && v == *hash,
                Some(a) => {
                    self.is_block(v) && self.field(v, 0) == *hash && {
                        let x = self.field(v, 1);
                        self.matches(a, x, f, env, None)?
                    }
                }
            },
            Matcher::Lazy(inner) => {
                let x = self.lazy_force(v)?;
                self.matches(inner, x, f, env, None)?
            }
            Matcher::LocalOpen(mexpr, inner) => {
                let module = self.eval_module_expr(mexpr, env, None)?;
                let Some(vars) = module.vars().cloned() else { fatal("open of a functor") };
                let e = new_env(vars, Some(env.clone()));
                self.matches(inner, v, f, &e, None)?
            }
            Matcher::Type(path) => {
                let Some(t) = env_lookup_path(env, Ns::Type, path).type_info() else {
                    fatal(format!("#{}: not a polymorphic variant type", join_path(path)))
                };
                let tag = if v.is_int() { v } else { self.field(v, 0) };
                type_has_tag(&t, tag)
            }
        })
    }

    fn match_const(&self, k: &Constant, v: Value) -> bool {
        use crate::runtime::custom::CustomOps;
        let heap = &self.rt.heap;
        let custom = |ops: CustomOps| v.is_block() && heap.tag(v) == tag::CUSTOM && heap.custom_ops(v) == ops;
        match k {
            Constant::Int(i) => v.is_int() && v.int() == *i,
            Constant::Float(d) => self.is_float(v) && heap.double(v) == *d,
            Constant::String(s) => self.is_string(v) && heap.bytes(v) == &**s,
            Constant::Int32(i) => custom(CustomOps::Int32) && heap.int32_val(v) as i64 == *i as i32 as i64,
            Constant::Int64(i) => custom(CustomOps::Int64) && heap.int64_val(v) == *i,
            Constant::Nativeint(i) => custom(CustomOps::Nativeint) && heap.nativeint_val(v) == *i,
        }
    }

    /// Match the fields of a record pattern against a block of the given
    /// record type. A constructor there has the type of the field.
    fn match_record(
        &mut self,
        fields: &[FieldMatcher],
        v: Value,
        f: usize,
        env: &Rc<Env>,
        record: &RecordType,
    ) -> Res<bool> {
        for fm in fields {
            let x = if record.unboxed { v } else { self.get_field(v, record.index(&fm.name)) };
            let t = if fm.typed { record.field_type(&fm.name) } else { None };
            if !self.matches(&fm.matcher, x, f, env, t.as_ref())? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn match_record_pattern(
        &mut self,
        r: &RecordPattern,
        v: Value,
        f: usize,
        env: &Rc<Env>,
        t: Option<&Rc<TypeInfo>>,
    ) -> Res<bool> {
        let size = if self.is_block(v) { self.block_size(v) as i64 } else { -1 };
        let has_fields = |rt: &RecordType| r.names.iter().all(|n| rt.has_field(short_name(n)));
        if size >= 0
            && let Some(rt) = self.record_type_of(v)
            && has_fields(&rt)
        {
            return self.match_record(&r.fields, v, f, env, &rt);
        }
        // The type of the value, if known (`C {f = ...}`, from the declared
        // type of the argument of C), e.g. Val_prim {prim_name = ...} in
        // 5.6's typecore.ml, where another record with a prim_name field,
        // and as many fields, is in scope (Typedtree.primitive_description)
        if let Some(rt) = t.and_then(|t| t.record.get())
            && size >= 0
            && has_fields(rt)
            && (rt.unboxed || rt.size() as i64 == size)
        {
            let rt = rt.clone();
            return self.match_record(&r.fields, v, f, env, &rt);
        }
        let rt = self.names.record_type(env, &r.names, false, size);
        self.match_record(&r.fields, v, f, env, &rt)
    }

    fn match_construct(
        &mut self,
        m: &ConstructMatcher,
        v: Value,
        f: usize,
        env: &Rc<Env>,
        t: Option<&Rc<TypeInfo>>,
    ) -> Res<bool> {
        let mut hint = m.siblings.clone();
        if let Some(annot) = &m.annot {
            if let Some(h) = annotation_hint(annot, env) {
                hint = Some(h);
            }
        } else if hint.is_none()
            && let Some(t) = t
            && t.n_constructors() > 0
        {
            hint = Some(constructor_names(t));
        }
        let c = self.names.node_constructor(&m.resolved, hint.as_ref(), env, m.where_.as_ref());
        let mut v = v;
        if self.is_string(v) && &*c.name == b"Format" && c.arity == 2 {
            v = self.string_to_format(v, &c)?;
        }
        if c.unboxed {
            if let (Some(record), Some(fields)) = (&c.record, m.record()) {
                return self.match_record(fields, v, f, env, record);
            }
            return match &m.whole {
                Some(w) => self.matches(w, v, f, env, None),
                None => Ok(true),
            };
        }
        if c.by_name {
            // [name; arg] (see build_construct)
            let (name, _) = self.by_name_values(&c);
            if !self.has_name(v, name) {
                return Ok(false);
            }
            let Some(whole) = m.whole.as_ref().filter(|_| m.has_arg) else { return Ok(true) };
            let a = self.get_field(v, 1);
            return match whole {
                Matcher::Record(r) => self.match_record_pattern(r, a, f, env, None),
                Matcher::Tuple(items) if c.arity as usize == items.len() => {
                    for (i, item) in items.iter().enumerate() {
                        let at = if m.items_typed[i] { argument_type(&c, i) } else { None };
                        let y = self.get_field(a, i);
                        if !self.matches(item, y, f, env, at.as_ref())? {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                }
                w => {
                    let at = if m.whole_typed && c.arity == 1 { argument_type(&c, 0) } else { None };
                    self.matches(w, a, f, env, at.as_ref())
                }
            };
        }
        let offset = match c.slot {
            None => {
                if c.arity == 0 {
                    return Ok(v.is_int() && v.int() == c.tag);
                }
                if !self.is_block(v) || self.tag(v) as i64 != c.tag {
                    return Ok(false);
                }
                0
            }
            Some(slot) => {
                if c.arity == 0 {
                    return Ok(v == slot);
                }
                if !self.is_block(v) || self.tag(v) != 0 || self.field(v, 0) != slot {
                    return Ok(false);
                }
                1
            }
        };
        if !m.has_arg {
            return Ok(true);
        }
        if let Some(record) = &c.record {
            if let Some(fields) = m.record() {
                if record.size() != self.block_size(v) {
                    fatal_at(
                        m.loc.as_ref(),
                        format!(
                            "constructor {}: its inline record has {} fields, not {} (wrong constructor?)",
                            show(&c.name),
                            record.size(),
                            self.block_size(v)
                        ),
                    );
                }
                return self.match_record(fields, v, f, env, record);
            }
            // C r: r is the block itself
            return self.matches(m.whole.as_ref().unwrap(), v, f, env, None);
        }
        if c.arity == 1 {
            let x = self.get_field(v, offset);
            let at = if m.whole_typed { argument_type(&c, 0) } else { None };
            return self.matches(m.whole.as_ref().unwrap(), x, f, env, at.as_ref());
        }
        let items = match &m.whole {
            Some(Matcher::Any) => return Ok(true), // C _ for any number of args
            Some(Matcher::Tuple(items)) if items.len() == c.arity as usize => items,
            _ => fatal(format!("constructor {} expects {} arguments", show(&c.name), c.arity)),
        };
        for (i, item) in items.iter().enumerate() {
            let at = if m.items_typed[i] { argument_type(&c, i) } else { None };
            let x = self.get_field(v, offset + i);
            if !self.matches(item, x, f, env, at.as_ref())? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The calls of OCaml functions nest on the stack of the thread: when it is
/// nearly used up (its size, minus this margin), they raise
/// Stack_overflow.
pub const STACK_MARGIN: usize = 16 << 20;
