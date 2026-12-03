//! astdump FILE...: parses each FILE (.ml or .mli) and prints its items,
//! one per line, as byterun's astdump does (and compare_parser.py for
//! camlpyrun): a node is Name(field=value,...), with the fields of its
//! class in camlpyrun/syntax.py but `cache` and `shared`, in their order;
//! lists [...], tuples (...), sets {...} (sorted), strings "..." (bytes
//! outside ! to ~, and the backslash, as \xx), byte strings b"...", floats
//! F followed by their 64 bits in hexadecimal, None, True, False.

use std::io::Write;

use rustrun::ast::*;
use rustrun::parser::{parse_implementation, parse_interface};

struct Dump {
    out: Vec<u8>,
    /// No field written yet in the node being printed
    first: bool,
}

/// Up to the first NUL, as C's %s prints.
fn c_string(s: &[u8]) -> &[u8] {
    &s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]
}

impl Dump {
    fn raw(&mut self, s: &str) {
        self.out.extend_from_slice(s.as_bytes());
    }

    fn escaped(&mut self, s: &[u8]) {
        for &c in s {
            if (b'!'..=b'~').contains(&c) && c != b'\\' {
                self.out.push(c);
            } else {
                self.raw(&format!("\\{c:02x}"));
            }
        }
    }

    fn string(&mut self, s: &[u8]) {
        self.raw("\"");
        self.escaped(c_string(s));
        self.raw("\"");
    }

    fn opt_string(&mut self, s: &Option<Name>) {
        match s {
            None => self.raw("None"),
            Some(s) => self.string(s),
        }
    }

    fn bool(&mut self, b: bool) {
        self.raw(if b { "True" } else { "False" });
    }

    /// A tuple ("()") or list ("[]") of strings.
    fn strings(&mut self, s: &[Name], brackets: &str) {
        self.raw(&brackets[..1]);
        for (i, x) in s.iter().enumerate() {
            if i > 0 {
                self.raw(",");
            }
            self.string(x);
        }
        self.raw(&brackets[1..]);
    }

    fn path(&mut self, p: &Option<Path>) {
        match p {
            None => self.raw("None"),
            Some(p) => self.strings(p, "()"),
        }
    }

    /// (file, line, column), and the end column for identifiers.
    fn loc(&mut self, loc: &Option<Loc>, with_end: bool) {
        let Some(loc) = loc else {
            return self.raw("None");
        };
        self.raw("(");
        self.string(&loc.file);
        self.raw(&format!(",{},{}", loc.line, loc.col));
        if with_end {
            self.raw(&format!(",{}", loc.end_col));
        }
        self.raw(")");
    }

    fn list<T>(&mut self, items: &[T], f: fn(&mut Dump, &T)) {
        self.raw("[");
        for (i, x) in items.iter().enumerate() {
            if i > 0 {
                self.raw(",");
            }
            f(self, x);
        }
        self.raw("]");
    }

    fn opt_list<T>(&mut self, items: &Option<Vec<T>>, f: fn(&mut Dump, &T)) {
        match items {
            None => self.raw("None"),
            Some(items) => self.list(items, f),
        }
    }

    fn constant(&mut self, c: &Constant) {
        match c {
            Constant::Int(i) => self.raw(&i.to_string()),
            Constant::Float(f) => self.raw(&format!("F{:016x}", f.to_bits())),
            Constant::String(s) => {
                self.raw("b\"");
                self.escaped(s);
                self.raw("\"");
            }
            Constant::Int32(i) => self.raw(&format!("Int32({i})")),
            Constant::Int64(i) => self.raw(&format!("Int64({i})")),
            Constant::Nativeint(i) => self.raw(&format!("Nativeint({i})")),
        }
    }

    // -- Nodes: Name(field=value,...) --

    fn open(&mut self, name: &str) {
        self.raw(name);
        self.raw("(");
        self.first = true;
    }

    fn field(&mut self, name: &str) {
        if !self.first {
            self.raw(",");
        }
        self.first = false;
        self.raw(name);
        self.raw("=");
    }

    fn close(&mut self) {
        self.raw(")");
        // (the fields of the enclosing node go on)
        self.first = false;
    }

    fn opt<T>(&mut self, x: &Option<T>, f: fn(&mut Dump, &T)) {
        match x {
            None => self.raw("None"),
            Some(x) => f(self, x),
        }
    }

    fn expr(&mut self, e: &Expr) {
        match e {
            Expr::Const(c) => {
                self.open("Const");
                self.field("value");
                self.constant(c);
            }
            Expr::Var { name, path, loc } => {
                self.open("Var");
                self.field("name");
                self.string(name);
                self.field("path");
                self.path(path);
                self.field("loc");
                self.loc(loc, true);
            }
            Expr::Construct { name, arg, where_, annot, applied_in } => {
                self.open("Construct");
                self.field("name");
                self.string(name);
                self.field("arg");
                self.opt(arg, |d, e| d.expr(e));
                self.field("where");
                self.loc(where_, false);
                self.field("annot");
                self.path(annot);
                self.field("applied_in");
                self.opt_string(applied_in);
            }
            Expr::Tuple(items) => {
                self.open("Tuple");
                self.field("items");
                self.list(items, Dump::expr);
            }
            Expr::Variant { tag, arg } => {
                self.open("Variant");
                self.field("tag");
                self.string(tag);
                self.field("arg");
                self.opt(arg, |d, e| d.expr(e));
            }
            Expr::Record { fields, base } => {
                self.open("Record");
                self.field("fields");
                self.list(fields, |d, (name, e)| {
                    d.raw("(");
                    d.string(name);
                    d.raw(",");
                    d.expr(e);
                    d.raw(")");
                });
                self.field("base");
                self.opt(base, |d, e| d.expr(e));
            }
            Expr::Field { expr, name, where_ } => {
                self.open("Field");
                self.field("expr");
                self.expr(expr);
                self.field("name");
                self.string(name);
                self.field("where");
                self.loc(where_, false);
            }
            Expr::SetField { expr, name, value } => {
                self.open("SetField");
                self.field("expr");
                self.expr(expr);
                self.field("name");
                self.string(name);
                self.field("value");
                self.expr(value);
            }
            Expr::Array(items) => {
                self.open("Array");
                self.field("items");
                self.list(items, Dump::expr);
            }
            Expr::While { cond, body } => {
                self.open("While");
                self.field("cond");
                self.expr(cond);
                self.field("body");
                self.expr(body);
            }
            Expr::For { var, start, stop, upward, body } => {
                self.open("For");
                self.field("var");
                self.opt_string(var);
                self.field("start");
                self.expr(start);
                self.field("stop");
                self.expr(stop);
                self.field("upward");
                self.bool(*upward);
                self.field("body");
                self.expr(body);
            }
            Expr::Assert { cond, keyword_loc } => {
                self.open("Assert");
                self.field("cond");
                self.expr(cond);
                self.field("keyword_loc");
                self.loc(keyword_loc, false);
            }
            Expr::Lazy(e) => {
                self.open("Lazy");
                self.field("expr");
                self.expr(e);
            }
            Expr::Apply { func, args, labels } => {
                self.open("Apply");
                self.field("func");
                self.expr(func);
                self.field("args");
                self.list(args, Dump::expr);
                self.field("labels");
                match labels {
                    None => self.raw("None"),
                    Some(l) => self.strings(l, "[]"),
                }
            }
            Expr::Fun { params, body } => {
                self.open("Fun");
                self.field("params");
                self.list(params, Dump::param);
                self.field("body");
                self.expr(body);
            }
            Expr::Let { rec_, bindings, body, loc } => {
                self.open("Let");
                self.field("rec");
                self.bool(*rec_);
                self.field("bindings");
                self.list(bindings, Dump::binding);
                self.field("body");
                self.expr(body);
                self.field("loc");
                self.loc(loc, false);
            }
            Expr::Match { scrutinee, cases, loc, exn_cases } => {
                self.open("Match");
                self.field("scrutinee");
                self.expr(scrutinee);
                self.field("cases");
                self.list(cases, Dump::case);
                self.field("loc");
                self.loc(loc, false);
                self.field("exn_cases");
                self.opt_list(exn_cases, Dump::case);
            }
            Expr::Try { body, cases } => {
                self.open("Try");
                self.field("body");
                self.expr(body);
                self.field("cases");
                self.list(cases, Dump::case);
            }
            Expr::LetModule { name, mexpr, body } => {
                self.open("LetModule");
                self.field("name");
                self.string(name);
                self.field("mexpr");
                self.mexpr(mexpr);
                self.field("body");
                self.expr(body);
            }
            Expr::LetOpen { mexpr, body } => {
                self.open("LetOpen");
                self.field("mexpr");
                self.mexpr(mexpr);
                self.field("body");
                self.expr(body);
            }
            Expr::Pack(mexpr) => {
                self.open("Pack");
                self.field("mexpr");
                self.mexpr(mexpr);
            }
            Expr::Object(vals) => {
                self.open("Object");
                self.field("vals");
                self.list(vals, Dump::expr);
            }
            Expr::ExtensionConstructor(name) => {
                self.open("ExtensionConstructor");
                self.field("name");
                self.string(name);
            }
            Expr::AtomicLoc { expr, field } => {
                self.open("AtomicLoc");
                self.field("expr");
                self.expr(expr);
                self.field("field");
                self.string(field);
            }
            Expr::LetException { decl, body } => {
                self.open("LetException");
                self.field("decl");
                self.constructor_decl(decl);
                self.field("body");
                self.expr(body);
            }
            Expr::If { cond, then_, else_ } => {
                self.open("If");
                self.field("cond");
                self.expr(cond);
                self.field("then_");
                self.expr(then_);
                self.field("else_");
                self.opt(else_, |d, e| d.expr(e));
            }
            Expr::Sequence(first, second) => {
                self.open("Sequence");
                self.field("first");
                self.expr(first);
                self.field("second");
                self.expr(second);
            }
        }
        self.close();
    }

    fn param(&mut self, p: &Param) {
        self.open("Param");
        self.field("label");
        self.string(&p.label);
        self.field("optional");
        self.bool(p.optional);
        self.field("pat");
        self.pat(&p.pat);
        self.field("default");
        self.opt(&p.default, Dump::expr);
        self.close();
    }

    fn binding(&mut self, b: &Binding) {
        self.open("Binding");
        self.field("pat");
        self.pat(&b.pat);
        self.field("expr");
        self.expr(&b.expr);
        self.close();
    }

    fn case(&mut self, c: &Case) {
        self.open("Case");
        self.field("pat");
        self.pat(&c.pat);
        self.field("guard");
        self.opt(&c.guard, Dump::expr);
        self.field("body");
        self.expr(&c.body);
        self.close();
    }

    fn pat(&mut self, p: &Pat) {
        let loc = |d: &mut Dump| {
            d.field("loc");
            d.loc(&p.loc, false);
        };
        match &p.desc {
            PatDesc::PAny => {
                self.open("PAny");
                loc(self);
            }
            PatDesc::PVar { name, annot } => {
                self.open("PVar");
                self.field("name");
                self.string(name);
                loc(self);
                self.field("annot");
                self.path(annot);
            }
            PatDesc::PConst(c) => {
                self.open("PConst");
                self.field("value");
                self.constant(c);
                loc(self);
            }
            PatDesc::PRange { low, high } => {
                self.open("PRange");
                self.field("low");
                self.raw(&low.to_string());
                self.field("high");
                self.raw(&high.to_string());
                loc(self);
            }
            PatDesc::PTuple(items) => {
                self.open("PTuple");
                self.field("items");
                self.list(items, Dump::pat);
                loc(self);
            }
            PatDesc::PConstruct { name, arg, siblings, annot, where_ } => {
                self.open("PConstruct");
                self.field("name");
                self.string(name);
                self.field("arg");
                self.opt(arg, |d, p| d.pat(p));
                loc(self);
                self.field("siblings");
                match siblings {
                    Siblings::None => self.raw("None"),
                    Siblings::Exception => self.string(b"exception"),
                    Siblings::Names(names) => {
                        // (sorted: byte order, as Python's on latin-1, or
                        // strcmp)
                        let mut sorted: Vec<&[u8]> = names.iter().map(|n| c_string(n)).collect();
                        sorted.sort();
                        self.raw("{");
                        for (i, n) in sorted.iter().enumerate() {
                            if i > 0 {
                                self.raw(",");
                            }
                            self.string(n);
                        }
                        self.raw("}");
                    }
                }
                self.field("annot");
                self.path(annot);
                self.field("where");
                self.loc(where_, false);
            }
            PatDesc::PVariant { tag, arg } => {
                self.open("PVariant");
                self.field("tag");
                self.string(tag);
                self.field("arg");
                self.opt(arg, |d, p| d.pat(p));
                loc(self);
            }
            PatDesc::PRecord(fields) => {
                self.open("PRecord");
                self.field("fields");
                self.list(fields, |d, (name, p)| {
                    d.raw("(");
                    d.string(name);
                    d.raw(",");
                    d.pat(p);
                    d.raw(")");
                });
                loc(self);
            }
            PatDesc::PArray(items) => {
                self.open("PArray");
                self.field("items");
                self.list(items, Dump::pat);
                loc(self);
            }
            PatDesc::PLazy(inner) => {
                self.open("PLazy");
                self.field("pat");
                self.pat(inner);
                loc(self);
            }
            PatDesc::PException(inner) => {
                self.open("PException");
                self.field("pat");
                self.pat(inner);
                loc(self);
            }
            PatDesc::PUnpack(name) => {
                self.open("PUnpack");
                self.field("name");
                self.opt_string(name);
                loc(self);
            }
            PatDesc::PLocalOpen { mexpr, pat } => {
                self.open("PLocalOpen");
                self.field("mexpr");
                self.mexpr(mexpr);
                self.field("pat");
                self.pat(pat);
                loc(self);
            }
            PatDesc::PType(names) => {
                self.open("PType");
                self.field("names");
                self.strings(names, "()");
                loc(self);
            }
            PatDesc::PAlias { pat, name } => {
                self.open("PAlias");
                self.field("pat");
                self.pat(pat);
                self.field("name");
                self.string(name);
                loc(self);
            }
            PatDesc::POr(left, right) => {
                self.open("POr");
                self.field("left");
                self.pat(left);
                self.field("right");
                self.pat(right);
                loc(self);
            }
        }
        self.close();
    }

    fn constructor_decl(&mut self, c: &ConstructorDecl) {
        self.open("ConstructorDecl");
        self.field("name");
        self.string(&c.name);
        self.field("arity");
        self.raw(&c.arity.to_string());
        self.field("record");
        self.opt_list(&c.record, Dump::field_decl);
        self.field("arg_types");
        self.opt_list(&c.arg_types, Dump::path);
        self.close();
    }

    fn field_decl(&mut self, f: &FieldDecl) {
        self.open("FieldDecl");
        self.field("name");
        self.string(&f.name);
        self.field("mutable");
        self.bool(f.mutable);
        self.field("is_float");
        self.bool(f.is_float);
        self.field("type_path");
        self.path(&f.type_path);
        self.close();
    }

    fn type_decl(&mut self, t: &TypeDecl) {
        self.open("TypeDecl");
        self.field("name");
        self.string(&t.name);
        self.field("constructors");
        self.opt_list(&t.constructors, Dump::constructor_decl);
        self.field("fields");
        self.opt_list(&t.fields, Dump::field_decl);
        self.field("variant");
        match &t.variant {
            None => self.raw("None"),
            Some((tags, includes)) => {
                self.raw("(");
                self.strings(tags, "[]");
                self.raw(",");
                self.list(includes, |d, p| d.strings(p, "()"));
                self.raw(")");
            }
        }
        self.field("unboxed");
        self.bool(t.unboxed);
        self.field("file");
        self.string(&t.file);
        self.close();
    }

    fn mexpr(&mut self, m: &ModExpr) {
        match m {
            ModExpr::MStruct(items) => {
                self.open("MStruct");
                self.field("items");
                self.list(items, Dump::str_item);
            }
            ModExpr::MPath(names) => {
                self.open("MPath");
                self.field("names");
                self.strings(names, "()");
            }
            ModExpr::MFunctor { param, mtype, body } => {
                self.open("MFunctor");
                self.field("param");
                self.opt_string(param);
                self.field("mtype");
                self.opt(mtype, |d, t| d.mtype(t));
                self.field("body");
                self.mexpr(body);
            }
            ModExpr::MApply { func, arg } => {
                self.open("MApply");
                self.field("func");
                self.mexpr(func);
                self.field("arg");
                self.opt(arg, |d, m| d.mexpr(m));
            }
            ModExpr::MConstraint { mexpr, mtype } => {
                self.open("MConstraint");
                self.field("mexpr");
                self.mexpr(mexpr);
                self.field("mtype");
                self.mtype(mtype);
            }
            ModExpr::MUnpack(e) => {
                self.open("MUnpack");
                self.field("expr");
                self.expr(e);
            }
        }
        self.close();
    }

    fn mtype(&mut self, m: &ModType) {
        match m {
            ModType::MTSig(items) => {
                self.open("MTSig");
                self.field("items");
                self.list(items, Dump::sig_item);
            }
            ModType::MTPath(names) => {
                self.open("MTPath");
                self.field("names");
                self.strings(names, "()");
            }
            ModType::MTFunctor { param, param_type, result } => {
                self.open("MTFunctor");
                self.field("param");
                self.opt_string(param);
                self.field("param_type");
                self.opt(param_type, |d, t| d.mtype(t));
                self.field("result");
                self.mtype(result);
            }
            ModType::MTWith { mtype, modules } => {
                self.open("MTWith");
                self.field("mtype");
                self.mtype(mtype);
                self.field("modules");
                self.list(modules, |d, (path, destructive)| {
                    d.raw("(");
                    d.strings(path, "()");
                    d.raw(",");
                    d.bool(*destructive);
                    d.raw(")");
                });
            }
            ModType::MTTypeOf(mexpr) => {
                self.open("MTTypeOf");
                self.field("mexpr");
                self.mexpr(mexpr);
            }
            ModType::MTAlias(names) => {
                self.open("MTAlias");
                self.field("names");
                self.strings(names, "()");
            }
        }
        self.close();
    }

    fn sig_item(&mut self, item: &SigItem) {
        match item {
            SigItem::SigValue(name) => {
                self.open("SigValue");
                self.field("name");
                self.string(name);
            }
            SigItem::SigType(decls) => {
                self.open("SigType");
                self.field("decls");
                self.list(decls, Dump::type_decl);
            }
            SigItem::SigException(decl) => {
                self.open("SigException");
                self.field("decl");
                self.constructor_decl(decl);
            }
            SigItem::SigTypeExtension(decls) => {
                self.open("SigTypeExtension");
                self.field("decls");
                self.list(decls, Dump::constructor_decl);
            }
            SigItem::SigModule { name, mtype } => {
                self.open("SigModule");
                self.field("name");
                self.string(name);
                self.field("mtype");
                self.mtype(mtype);
            }
            SigItem::SigModuleType { name, mtype } => {
                self.open("SigModuleType");
                self.field("name");
                self.string(name);
                self.field("mtype");
                self.opt(mtype, Dump::mtype);
            }
            SigItem::SigInclude(mtype) => {
                self.open("SigInclude");
                self.field("mtype");
                self.mtype(mtype);
            }
            SigItem::SigOpen(names) => {
                self.open("SigOpen");
                self.field("names");
                self.strings(names, "()");
            }
        }
        self.close();
    }

    fn str_item(&mut self, item: &StrItem) {
        match item {
            StrItem::SType(decls) => {
                self.open("SType");
                self.field("decls");
                self.list(decls, Dump::type_decl);
            }
            StrItem::SException { decl, alias } => {
                self.open("SException");
                self.field("decl");
                self.constructor_decl(decl);
                self.field("alias");
                self.opt_string(alias);
            }
            StrItem::SExternal { name, params, prim } => {
                self.open("SExternal");
                self.field("name");
                self.string(name);
                self.field("params");
                self.list(params, |d, (label, optional)| {
                    d.raw("(");
                    d.string(label);
                    d.raw(",");
                    d.bool(*optional);
                    d.raw(")");
                });
                self.field("prim");
                self.string(prim);
            }
            StrItem::SModule { name, mexpr } => {
                self.open("SModule");
                self.field("name");
                self.string(name);
                self.field("mexpr");
                self.mexpr(mexpr);
            }
            StrItem::SModuleType { name, mtype } => {
                self.open("SModuleType");
                self.field("name");
                self.string(name);
                self.field("mtype");
                self.opt(mtype, Dump::mtype);
            }
            StrItem::SRecModules(bindings) => {
                self.open("SRecModules");
                self.field("bindings");
                self.list(bindings, |d, (name, mtype, mexpr)| {
                    d.raw("(");
                    d.string(name);
                    d.raw(",");
                    d.mtype(mtype);
                    d.raw(",");
                    d.mexpr(mexpr);
                    d.raw(")");
                });
            }
            StrItem::SOpen(mexpr) => {
                self.open("SOpen");
                self.field("mexpr");
                self.mexpr(mexpr);
            }
            StrItem::SInclude(mexpr) => {
                self.open("SInclude");
                self.field("mexpr");
                self.mexpr(mexpr);
            }
            StrItem::STypeExtension(decls) => {
                self.open("STypeExtension");
                self.field("decls");
                self.list(decls, Dump::constructor_decl);
            }
            StrItem::SLet { rec_, bindings } => {
                self.open("SLet");
                self.field("rec");
                self.bool(*rec_);
                self.field("bindings");
                self.list(bindings, Dump::binding);
            }
            StrItem::SEval(e) => {
                self.open("SEval");
                self.field("expr");
                self.expr(e);
            }
        }
        self.close();
    }
}

fn dump_file(path: &str, d: &mut Dump) -> Result<(), String> {
    let text = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let file: Bytes = path.as_bytes().into();
    if path.ends_with(".mli") {
        for item in parse_interface(&text, &file).map_err(|e| e.0)? {
            d.sig_item(&item);
            d.raw("\n");
        }
    } else {
        for item in parse_implementation(&text, &file).map_err(|e| e.0)? {
            d.str_item(&item);
            d.raw("\n");
        }
    }
    Ok(())
}

fn main() {
    // (deeply nested sources: the parser recurses)
    let child = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(|| {
            let mut d = Dump { out: vec![], first: true };
            for path in std::env::args().skip(1) {
                if let Err(e) = dump_file(&path, &mut d) {
                    let _ = std::io::stdout().write_all(&d.out);
                    eprintln!("{e}");
                    std::process::exit(2);
                }
            }
            let _ = std::io::stdout().write_all(&d.out);
        })
        .unwrap();
    child.join().unwrap();
}
