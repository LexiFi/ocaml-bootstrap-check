//! Dependencies between compilation units.
//!
//! ocamlc links a unit of a library only if the program uses it. A unit
//! uses another one when its code refers to one of its components (module
//! aliases, like `module List = Stdlib__List` in stdlib.ml, don't count).
//! We approximate this by collecting the module names that appear at the
//! head of paths in the code: `List.map`, `Foo.C`, `r.M.f`, `open M`,
//! `F(X)`... (types are dropped by the parser, so type paths don't count,
//! as in OCaml). Local module names are collected too, which can only add
//! dependencies.
//!
//! A module alias `module L = List` does not count by itself (as with
//! -no-alias-deps, which the standard library is compiled with), but uses
//! of L count as uses of List.

use std::collections::HashMap;

use crate::ast::*;

/// The nodes of the tree, as the walk goes through them (an explicit
/// stack: sequences can be long).
enum Node<'a> {
    Expr(&'a Expr),
    Pat(&'a Pat),
    ModExpr(&'a ModExpr),
    ModType(&'a ModType),
    Str(&'a StrItem),
    Sig(&'a SigItem),
}

#[derive(Default)]
struct Names {
    names: Vec<Name>,
}

impl Names {
    fn add(&mut self, name: &[u8]) {
        if !self.names.iter().any(|n| &**n == name) {
            self.names.push(name.into());
        }
    }

    /// The module of a dotted name ("M.C": M), if any.
    fn add_dotted(&mut self, name: &[u8]) {
        if let Some(i) = name.iter().position(|&c| c == b'.') {
            self.add(&name[..i]);
        }
    }
}

/// The module names at the head of paths in the items, aliases resolved.
pub fn free_module_names(strs: &[StrItem], sigs: &[SigItem]) -> Vec<Name> {
    let mut names = Names::default();
    let mut aliases: HashMap<Name, Name> = HashMap::new();
    let mut stack: Vec<Node> = Vec::new();
    stack.extend(strs.iter().rev().map(Node::Str));
    stack.extend(sigs.iter().rev().map(Node::Sig));
    while let Some(n) = stack.pop() {
        match n {
            Node::Expr(e) => expr(e, &mut names, &mut stack),
            Node::Pat(p) => pat(p, &mut names, &mut stack),
            Node::ModExpr(m) => match m {
                ModExpr::MStruct(items) => stack.extend(items.iter().map(Node::Str)),
                ModExpr::MPath(path) => names.add(&path[0]),
                ModExpr::MFunctor { param, body } => {
                    if let Some((_, t)) = param {
                        stack.push(Node::ModType(t));
                    }
                    stack.push(Node::ModExpr(body));
                }
                ModExpr::MApply { func, arg } => {
                    stack.push(Node::ModExpr(func));
                    if let Some(a) = arg {
                        stack.push(Node::ModExpr(a));
                    }
                }
                ModExpr::MConstraint { mexpr, mtype } => {
                    stack.push(Node::ModExpr(mexpr));
                    stack.push(Node::ModType(mtype));
                }
                ModExpr::MUnpack(e) => stack.push(Node::Expr(e)),
            },
            Node::ModType(t) => match t {
                ModType::MTSig(items) => stack.extend(items.iter().map(Node::Sig)),
                ModType::MTFunctor { param, result } => {
                    if let Some((_, t)) = param {
                        stack.push(Node::ModType(t));
                    }
                    stack.push(Node::ModType(result));
                }
                ModType::MTWith { mtype, .. } => stack.push(Node::ModType(mtype)),
                ModType::MTTypeOf(m) => stack.push(Node::ModExpr(m)),
                ModType::MTPath(_) | ModType::MTAlias(_) => {}
            },
            Node::Sig(s) => match s {
                SigItem::SigModule { mtype, .. } => stack.push(Node::ModType(mtype)),
                SigItem::SigModuleType { mtype: Some(t), .. } => stack.push(Node::ModType(t)),
                SigItem::SigInclude(t) => stack.push(Node::ModType(t)),
                _ => {}
            },
            Node::Str(s) => match s {
                StrItem::SModule { name, mexpr: ModExpr::MPath(path) } => {
                    aliases.insert(name.clone(), path[0].clone());
                }
                StrItem::SModule { mexpr, .. } => stack.push(Node::ModExpr(mexpr)),
                StrItem::SException { alias: Some(a), .. } => names.add_dotted(a),
                StrItem::SModuleType { mtype: Some(t), .. } => stack.push(Node::ModType(t)),
                StrItem::SRecModules(bindings) => {
                    for (_, t, m) in bindings {
                        stack.push(Node::ModType(t));
                        stack.push(Node::ModExpr(m));
                    }
                }
                StrItem::SOpen(m) | StrItem::SInclude(m) => stack.push(Node::ModExpr(m)),
                StrItem::SLet { bindings, .. } => {
                    for b in bindings {
                        stack.push(Node::Pat(&b.pat));
                        stack.push(Node::Expr(&b.expr));
                    }
                }
                StrItem::SEval(e) => stack.push(Node::Expr(e)),
                _ => {}
            },
        }
    }
    // the aliases, resolved
    let mut resolved = Names::default();
    for name in &names.names {
        let mut name = name;
        let mut seen: Vec<&Name> = Vec::new();
        while !seen.contains(&name) {
            let Some(target) = aliases.get(name) else { break };
            seen.push(name);
            name = target;
        }
        resolved.add(name);
    }
    resolved.names
}

fn cases<'a>(cs: &'a [Case], stack: &mut Vec<Node<'a>>) {
    for c in cs {
        stack.push(Node::Pat(&c.pat));
        if let Some(g) = &c.guard {
            stack.push(Node::Expr(g));
        }
        stack.push(Node::Expr(&c.body));
    }
}

fn expr<'a>(e: &'a Expr, names: &mut Names, stack: &mut Vec<Node<'a>>) {
    let mut push = |x: &'a Expr| stack.push(Node::Expr(x));
    match e {
        Expr::Const(_) | Expr::ExtensionConstructor(_) => {}
        Expr::Var { path, .. } => {
            if let Some(p) = path {
                names.add(&p[0]);
            }
        }
        Expr::Construct { name, arg, .. } => {
            names.add_dotted(name);
            if let Some(a) = arg {
                push(a);
            }
        }
        Expr::Tuple(items) | Expr::Array(items) | Expr::Object(items) => items.iter().for_each(push),
        Expr::Variant { arg, .. } => {
            if let Some(a) = arg {
                push(a);
            }
        }
        Expr::Record { fields, base } => {
            for (n, x) in fields {
                names.add_dotted(n);
                push(x);
            }
            if let Some(b) = base {
                push(b);
            }
        }
        Expr::Field { expr, name, .. } => {
            names.add_dotted(name);
            push(expr);
        }
        Expr::SetField { expr, name, value } => {
            names.add_dotted(name);
            push(expr);
            push(value);
        }
        Expr::While { cond, body } => {
            push(cond);
            push(body);
        }
        Expr::For { start, stop, body, .. } => {
            push(start);
            push(stop);
            push(body);
        }
        Expr::Assert { cond, .. } => push(cond),
        Expr::Lazy(x) => {
            // (forced by CamlinternalLazy)
            names.add(b"CamlinternalLazy");
            push(x)
        }
        Expr::Apply { func, args, .. } => {
            push(func);
            args.iter().for_each(push);
        }
        Expr::Fun { params, body } => {
            for p in params {
                stack.push(Node::Pat(&p.pat));
                if let Some(d) = &p.default {
                    stack.push(Node::Expr(d));
                }
            }
            stack.push(Node::Expr(body));
        }
        Expr::Let { bindings, body, .. } => {
            for b in bindings {
                stack.push(Node::Pat(&b.pat));
                stack.push(Node::Expr(&b.expr));
            }
            stack.push(Node::Expr(body));
        }
        Expr::Match { scrutinee, cases: cs, exn_cases, .. } => {
            stack.push(Node::Expr(scrutinee));
            cases(cs, stack);
            if let Some(x) = exn_cases {
                cases(x, stack);
            }
        }
        Expr::Try { body, cases: cs } => {
            stack.push(Node::Expr(body));
            cases(cs, stack);
        }
        Expr::LetModule { mexpr, body, .. } | Expr::LetOpen { mexpr, body } => {
            stack.push(Node::ModExpr(mexpr));
            stack.push(Node::Expr(body));
        }
        Expr::Pack(m) => stack.push(Node::ModExpr(m)),
        Expr::AtomicLoc { expr, .. } => push(expr),
        Expr::LetException { body, .. } => push(body),
        Expr::If { cond, then_, else_ } => {
            push(cond);
            push(then_);
            if let Some(x) = else_ {
                push(x);
            }
        }
        Expr::Sequence(a, b) => {
            push(a);
            push(b);
        }
    }
}

fn pat<'a>(p: &'a Pat, names: &mut Names, stack: &mut Vec<Node<'a>>) {
    match &p.desc {
        PatDesc::PTuple(items) | PatDesc::PArray(items) => stack.extend(items.iter().map(Node::Pat)),
        PatDesc::PConstruct { name, arg, .. } => {
            names.add_dotted(name);
            if let Some(a) = arg {
                stack.push(Node::Pat(a));
            }
        }
        PatDesc::PVariant { arg: Some(a), .. } => stack.push(Node::Pat(a)),
        PatDesc::PRecord(fields) => {
            for (n, x) in fields {
                names.add_dotted(n);
                stack.push(Node::Pat(x));
            }
        }
        PatDesc::PLazy(x) => {
            names.add(b"CamlinternalLazy");
            stack.push(Node::Pat(x))
        }
        PatDesc::PException(x) | PatDesc::PAlias { pat: x, .. } => stack.push(Node::Pat(x)),
        PatDesc::PLocalOpen { mexpr, pat } => {
            stack.push(Node::ModExpr(mexpr));
            stack.push(Node::Pat(pat));
        }
        PatDesc::POr(l, r) => {
            stack.push(Node::Pat(l));
            stack.push(Node::Pat(r));
        }
        _ => {}
    }
}
