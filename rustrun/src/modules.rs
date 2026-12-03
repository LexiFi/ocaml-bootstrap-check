//! Structures and modules: a port of byterun/modules.c (a translation of
//! camlpyrun/modules.py, see its docstring). Evaluating the items of a
//! structure into an environment and the components of a module, module
//! expressions (paths, functors and their applications, constraints),
//! module types and signatures, and the coercion of a module to a
//! signature (which keeps only the components the signature lists).

use std::cell::RefCell;
use std::rc::Rc;

use crate::ast::{Bytes, ConstructorDecl, ModExpr, ModType, Name, SigItem, StrItem};
use crate::disambiguate::{ARITY_UNKNOWN, constructor};
use crate::env::*;
use crate::fail::Res;
use crate::interp::{Interp, fatal};

/// What camlpyrun has as five classes:
///
/// - Struct (Module): a module, its components in `vars`, with the same
///   keys as environments.
/// - Signature: what matters at run time of a module type `sig ... end`:
///   the components a module of that type has (coercing a module to it
///   hides the others). `vars` maps component keys to: for a submodule,
///   its signature (Signature, FunctorSig, or Null if unrestricted); for a
///   module type, its signature; for other components, Null. Like a
///   module, it has `vars`, so that paths like `M.S` can be looked up in a
///   signature being evaluated.
/// - FunctorSig: the module type of a functor: the signatures of its
///   parameter and its result (each possibly None: unrestricted).
/// - Functor: see `Functor`.
/// - Lazy (env.LazyModule): a module computed when first used.
pub enum Module {
    Struct(Vars),
    Signature(Vars),
    FunctorSig { param_sig: Option<Rc<Module>>, result_sig: Option<Rc<Module>> },
    Functor(Functor),
    Lazy(RefCell<LazyModule>),
}

/// A functor: parameter name (None for a generative functor), signature of
/// the parameter, body, environment. `body_path` names exceptions defined
/// in the body (e.g. "Foo.F(X)"). Coercing a functor to a functor type
/// adds signatures by which its argument (`arg_sigs`) and result
/// (`result_sigs`) are coerced.
#[derive(Clone)]
pub struct Functor {
    pub param: Option<Name>,
    pub param_sig: Option<Rc<Module>>,
    pub body: &'static ModExpr,
    pub env: Rc<Env>,
    pub body_path: Option<Bytes>,
    pub arg_sigs: Vec<Option<Rc<Module>>>,
    pub result_sigs: Vec<Option<Rc<Module>>>,
}

pub enum LazyModule {
    Pending(Box<dyn FnOnce() -> Rc<Module>>),
    Computing,
    Resolved(Rc<Module>),
}

impl Module {
    pub fn lazy(compute: Box<dyn FnOnce() -> Rc<Module>>) -> Rc<Module> {
        Rc::new(Module::Lazy(RefCell::new(LazyModule::Pending(compute))))
    }

    pub fn structure(t: Table) -> Rc<Module> {
        Rc::new(Module::Struct(new_vars(t)))
    }

    /// The components (of a structure or a signature).
    pub fn vars(&self) -> Option<&Vars> {
        match self {
            Module::Struct(v) | Module::Signature(v) => Some(v),
            _ => None,
        }
    }

    pub fn is_lazy(&self) -> bool {
        matches!(self, Module::Lazy(_))
    }

    /// For a lazy module (see driver.rs): it is now `m`.
    pub fn resolve_to(&self, m: Rc<Module>) {
        if let Module::Lazy(l) = self {
            *l.borrow_mut() = LazyModule::Resolved(m);
        }
    }
}

/// The module itself, or, for a lazy one, the module it computes.
pub fn resolve_module(m: &Rc<Module>) -> Rc<Module> {
    let Module::Lazy(l) = &**m else { return m.clone() };
    let state = std::mem::replace(&mut *l.borrow_mut(), LazyModule::Computing);
    let resolved = match state {
        LazyModule::Resolved(r) => r,
        LazyModule::Pending(compute) => compute(),
        LazyModule::Computing => fatal("a module needs itself to be computed"),
    };
    *l.borrow_mut() = LazyModule::Resolved(resolved.clone());
    resolved
}

fn vars_of(m: &Rc<Module>) -> Vars {
    match m.vars() {
        Some(v) => v.clone(),
        None => fatal("a structure was expected"),
    }
}

fn subpath(path: Option<&[u8]>, name: &[u8]) -> Option<Bytes> {
    path.map(|p| [p, b".", name].concat().into())
}

// -- Structures ----------------------------------------------------------------------

impl Interp {
    /// The value of `external name : type = "prim"`, where the type has
    /// the given parameters ((label, optional) pairs).
    fn make_external(&mut self, prim: &[u8], params: &'static [(Name, bool)]) -> Res<crate::value::Value> {
        if params.is_empty() {
            if let Some(kind) = prim.strip_prefix(b"%loc_") {
                return Ok(self.loc_prim(kind));
            }
            let p = self.lookup_primitive(prim, 1);
            return Ok(self.prim_at_use(p));
        }
        let p = self.lookup_primitive(prim, params.len());
        if params.iter().all(|(label, _)| label.is_empty()) {
            return Ok(p);
        }
        // With labels: a closure calling the primitive,
        // fun ~l0:x0 ... -> p x0 ...
        Ok(self.external_function(p, params))
    }

    /// `module rec M1 : S1 = me1 and ...`: each Mi is first bound to an
    /// empty module, filled in once me_i is evaluated (code that runs later
    /// finds the components; using them too early is an error, like
    /// OCaml's Undefined_recursive_module).
    fn eval_rec_modules(
        &mut self,
        bindings: &'static [(Name, ModType, ModExpr)],
        env: &Rc<Env>,
        path: Option<&[u8]>,
    ) -> Res<Rc<Env>> {
        let mut placeholders = Table::new();
        let mut modules = Vec::new();
        for (name, _, _) in bindings {
            let m = Module::structure(Table::new());
            placeholders.set(key(Ns::Module, name), Entry::Module(m.clone()));
            modules.push(m);
        }
        let env = new_env(new_vars(placeholders), Some(env.clone()));
        for (i, (name, mtype, mexpr)) in bindings.iter().enumerate() {
            let m = self.eval_module_expr(mexpr, &env, subpath(path, name).as_deref())?;
            let sig = eval_module_type(mtype, &env);
            let m = coerce(&m, sig.as_ref());
            let vars = vars_of(&m);
            vars_of(&modules[i]).borrow_mut().update(&vars.borrow());
        }
        Ok(env)
    }

    /// Evaluate the items of a structure in turn; return the final
    /// environment, and the components of the structure.
    pub fn eval_items(
        &mut self,
        items: &'static [StrItem],
        env: &Rc<Env>,
        path: Option<&[u8]>,
    ) -> Res<(Rc<Env>, Table)> {
        let mut exports = Table::new();
        let mut env = env.clone();
        for item in items {
            let mut exported = true;
            match item {
                StrItem::SLet { rec_, bindings } => env = self.eval_let(*rec_, bindings, &env)?,
                StrItem::SEval(e) => {
                    self.eval_expr(e, &env)?;
                    continue;
                }
                StrItem::SType(decls) => env = declare_types(decls, &env, path),
                StrItem::SException { decl, alias: None } => {
                    env = self.declare_extension_constructors(std::slice::from_ref(decl), &env, path)
                }
                StrItem::SException { decl, alias: Some(alias) } => {
                    let c = constructor(&env, alias, None, ARITY_UNKNOWN, None);
                    let mut vars = Table::new();
                    vars.set(key(Ns::Constructor, &decl.name), Entry::Constructor(c.clone()));
                    vars.set(key(Ns::Exception, &decl.name), Entry::Constructor(c));
                    env = new_env(new_vars(vars), Some(env));
                }
                StrItem::STypeExtension(decls) => env = self.declare_extension_constructors(decls, &env, path),
                StrItem::SExternal { name, params, prim } => {
                    let v = self.make_external(prim, params)?;
                    env = env1(key(Ns::Value, name), Entry::Value(v), &env);
                }
                StrItem::SModule { name, mexpr } => {
                    let k = key(Ns::Module, name);
                    let m = match mexpr {
                        ModExpr::MPath(names) => module_alias(names.clone(), &env),
                        _ => self.eval_module_expr(mexpr, &env, subpath(path, name).as_deref())?,
                    };
                    env = env1(k, Entry::Module(m), &env);
                }
                StrItem::SModuleType { name, mtype } => {
                    let sig = match mtype {
                        Some(t) => eval_module_type(t, &env),
                        None => None,
                    };
                    env = env1(key(Ns::ModType, name), sig.map_or(Entry::Null, Entry::Module), &env);
                }
                StrItem::SRecModules(bindings) => env = self.eval_rec_modules(bindings, &env, path)?,
                StrItem::SOpen(mexpr) => {
                    let m = self.eval_module_expr(mexpr, &env, None)?;
                    env = new_env(vars_of(&m), Some(env));
                    exported = false;
                }
                StrItem::SInclude(mexpr) => {
                    let m = self.eval_module_expr(mexpr, &env, None)?;
                    env = new_env(vars_of(&m), Some(env));
                }
            }
            if exported {
                exports.update(&env.vars.borrow());
            }
            if env.parent.is_some() && env.cache.borrow().is_none() {
                *env.cache.borrow_mut() = Some(Default::default());
            }
        }
        Ok((env, exports))
    }

    // -- Module expressions ------------------------------------------------------------

    fn apply_functor(&mut self, f: &Rc<Module>, arg: Option<Rc<Module>>) -> Res<Rc<Module>> {
        let Module::Functor(f) = &**f else { fatal("applying a module that is not a functor") };
        let mut env = f.env.clone();
        if let Some(param) = &f.param {
            let mut arg = match arg {
                Some(a) => a,
                None => fatal("a functor applied to ()"),
            };
            for sig in &f.arg_sigs {
                arg = coerce(&arg, sig.as_ref());
            }
            arg = coerce(&arg, f.param_sig.as_ref());
            if &**param != b"_" {
                env = env1(key(Ns::Module, param), Entry::Module(arg), &env);
            }
        }
        let mut result = self.eval_module_expr(f.body, &env, f.body_path.as_deref())?;
        for sig in &f.result_sigs {
            result = coerce(&result, sig.as_ref());
        }
        Ok(result)
    }

    /// The value of a module expression. `path` is the path of the module,
    /// if it is bound to a name (used to name exceptions, as in ocamlc:
    /// e.g. "Foo.M", or "Foo.F(X)" in the body of functor F).
    pub fn eval_module_expr(
        &mut self,
        mexpr: &'static ModExpr,
        env: &Rc<Env>,
        path: Option<&[u8]>,
    ) -> Res<Rc<Module>> {
        match mexpr {
            ModExpr::MStruct(items) => {
                let (_, exports) = self.eval_items(items, env, path)?;
                Ok(Module::structure(exports))
            }
            ModExpr::MPath(names) => Ok(module_path(env, names)),
            ModExpr::MFunctor { param, mtype, body } => {
                let param_sig = match mtype {
                    Some(t) => eval_module_type(t, env),
                    None => None,
                };
                let body_path = match (path, param) {
                    (Some(p), Some(x)) => Some([p, b"(", x, b")"].concat().into()),
                    _ => None,
                };
                Ok(Rc::new(Module::Functor(Functor {
                    param: param.clone(),
                    param_sig,
                    body,
                    env: env.clone(),
                    body_path,
                    arg_sigs: Vec::new(),
                    result_sigs: Vec::new(),
                })))
            }
            ModExpr::MApply { func, arg } => {
                // the argument is evaluated first, as in ocamlc
                let arg = match arg {
                    Some(a) => Some(self.eval_module_expr(a, env, None)?),
                    None => None,
                };
                let f = self.eval_module_expr(func, env, None)?;
                self.apply_functor(&f, arg)
            }
            ModExpr::MConstraint { mexpr, mtype } => {
                let m = self.eval_module_expr(mexpr, env, path)?;
                let sig = eval_module_type(mtype, env);
                Ok(coerce(&m, sig.as_ref()))
            }
            ModExpr::MUnpack(e) => {
                let v = self.eval_expr(e, env)?;
                Ok(self.value_module(v))
            }
        }
    }
}

// -- Module types ----------------------------------------------------------------------

/// The signature (or functor signature) of a module type, or None (no
/// restriction).
pub fn eval_module_type(mtype: &'static ModType, env: &Rc<Env>) -> Option<Rc<Module>> {
    match mtype {
        ModType::MTSig(items) => Some(eval_signature(items, env)),
        ModType::MTPath(names) => env_lookup_in(env, Ns::ModType, &join_path_bytes(names)).module(),
        ModType::MTFunctor { param, param_type, result } => {
            let param_sig = match param_type {
                Some(t) => eval_module_type(t, env),
                None => None,
            };
            let mut env = env.clone();
            if let (Some(p), Some(sig)) = (param, &param_sig) {
                if &**p != b"_" && matches!(**sig, Module::Signature(_)) {
                    env = env1(key(Ns::Module, p), Entry::Module(sig.clone()), &env);
                }
            }
            let result_sig = eval_module_type(result, &env);
            Some(Rc::new(Module::FunctorSig { param_sig, result_sig }))
        }
        ModType::MTWith { mtype, modules } => {
            let mut sig = eval_module_type(mtype, env);
            for (path, destructive) in modules {
                sig = constrain_module(sig, path, *destructive);
            }
            sig
        }
        ModType::MTTypeOf(m) => match &**m {
            ModExpr::MPath(names) => signature_of(&module_path(env, names)),
            ModExpr::MStruct(items) if includes_of_paths(items) => {
                // the union of the signatures
                let mut vars = Table::new();
                for item in items {
                    let StrItem::SInclude(ModExpr::MPath(names)) = item else { unreachable!() };
                    let sig = signature_of(&module_path(env, names))?;
                    vars.update(&vars_of(&sig).borrow());
                }
                Some(Rc::new(Module::Signature(new_vars(vars))))
            }
            // e.g. `module type of struct include F(X) end`: computing
            // it would mean evaluating the module (applying F). We don't
            // restrict instead; in the compiler sources, such a module
            // type is that of a module defined by the same expression.
            _ => None,
        },
        ModType::MTAlias(_) => None,
    }
}

/// The signature of `sig items end`.
pub fn eval_signature(items: &'static [SigItem], env: &Rc<Env>) -> Rc<Module> {
    let mut vars = Table::new();
    let mut env = env.clone();
    for item in items {
        match item {
            SigItem::SigValue(name) => vars.set(key(Ns::Value, name), Entry::Null),
            SigItem::SigType(decls) => {
                for decl in decls {
                    vars.set(key(Ns::Type, &decl.name), Entry::Null);
                    add_constructors(&mut vars, decl.constructors.as_deref());
                    for f in decl.fields.iter().flatten() {
                        vars.set(key(Ns::Field, &f.name), Entry::Null);
                    }
                }
            }
            SigItem::SigException(decl) => {
                add_constructors(&mut vars, Some(std::slice::from_ref(decl)));
                vars.set(key(Ns::Exception, &decl.name), Entry::Null);
            }
            SigItem::SigTypeExtension(decls) => {
                add_constructors(&mut vars, Some(decls));
                for d in decls {
                    vars.set(key(Ns::Exception, &d.name), Entry::Null);
                }
            }
            SigItem::SigModule { name, mtype } => {
                let k = key(Ns::Module, name);
                let sig = eval_module_type(mtype, &env);
                vars.set(k.clone(), sig.clone().map_or(Entry::Null, Entry::Module));
                if let Some(s) = sig {
                    if matches!(*s, Module::Signature(_)) {
                        env = env1(k, Entry::Module(s), &env);
                    }
                }
            }
            SigItem::SigModuleType { name, mtype } => {
                let k = key(Ns::ModType, name);
                let sig = match mtype {
                    Some(t) => eval_module_type(t, &env),
                    None => None,
                };
                let e = sig.map_or(Entry::Null, Entry::Module);
                vars.set(k.clone(), e.clone());
                env = env1(k, e, &env);
            }
            SigItem::SigInclude(mtype) => {
                let sig = eval_module_type(mtype, &env);
                let sig_vars = match sig.as_deref() {
                    Some(Module::Signature(v)) => v.clone(),
                    _ => fatal("include of a non-signature module type"),
                };
                vars.update(&sig_vars.borrow());
                env = new_env(sig_vars, Some(env));
            }
            SigItem::SigOpen(names) => {
                let m = module_path(&env, names);
                env = new_env(vars_of(&m), Some(env));
            }
        }
    }
    Rc::new(Module::Signature(new_vars(vars)))
}

/// The module of a compilation unit that has an interface (.mli) but no
/// implementation, such as Parsetree: it only defines types, whose
/// constructors and fields the units using it need (and module types).
pub fn interface_module(items: &'static [SigItem], env: &Rc<Env>) -> Rc<Module> {
    let mut vars = Table::new();
    let mut env = env.clone();
    for item in items {
        match item {
            SigItem::SigType(decls) => {
                env = declare_types(decls, &env, None);
                vars.update(&env.vars.borrow());
            }
            SigItem::SigModule { name, mtype } => {
                let ModType::MTSig(items) = mtype else { continue }; // (only the types)
                let k = key(Ns::Module, name);
                let m = interface_module(items, &env);
                vars.set(k.clone(), Entry::Module(m.clone()));
                env = env1(k, Entry::Module(m), &env);
            }
            SigItem::SigModuleType { name, mtype } => {
                let k = key(Ns::ModType, name);
                let sig = match mtype {
                    Some(t) => eval_module_type(t, &env),
                    None => None,
                };
                let e = sig.map_or(Entry::Null, Entry::Module);
                vars.set(k.clone(), e.clone());
                env = env1(k, e, &env);
            }
            SigItem::SigOpen(names) => {
                let m = module_path(&env, names);
                env = new_env(vars_of(&m), Some(env));
            }
            // (only the types)
            SigItem::SigValue(_) | SigItem::SigException(_) | SigItem::SigTypeExtension(_) | SigItem::SigInclude(_) => {}
        }
    }
    Module::structure(vars)
}

/// A copy of a table, without the entry `k`.
fn table_without(t: &Table, k: &[u8]) -> Table {
    let mut copy = Table::new();
    for (x, v) in t.entries() {
        if &**x != k {
            copy.set(x.clone(), v.clone());
        }
    }
    copy
}

/// `sig with module N1.N2 = P` (the submodule is then unrestricted) or `sig
/// with module N1.N2 := P` (the submodule is removed).
fn constrain_module(sig: Option<Rc<Module>>, names: &[Name], destructive: bool) -> Option<Rc<Module>> {
    let Some(Module::Signature(sig_vars)) = sig.as_deref() else { return sig };
    let k = key(Ns::Module, &names[0]);
    let vars = if names.len() == 1 && destructive {
        table_without(&sig_vars.borrow(), &k)
    } else {
        let mut vars = sig_vars.borrow().clone();
        let sub = vars.get(&k).and_then(|e| e.module());
        let e = if names.len() > 1 { constrain_module(sub, &names[1..], destructive) } else { None };
        vars.set(k, e.map_or(Entry::Null, Entry::Module));
        vars
    };
    Some(Rc::new(Module::Signature(new_vars(vars))))
}

/// The signature of a module value (`module type of M`).
fn signature_of(m: &Rc<Module>) -> Option<Rc<Module>> {
    let Module::Struct(mvars) = &**m else { return None };
    let mut vars = Table::new();
    for (k, v) in mvars.borrow().entries() {
        vars.set(k.clone(), if key_ns(k) == Ns::ModType as u8 { v.clone() } else { Entry::Null });
    }
    Some(Rc::new(Module::Signature(new_vars(vars))))
}

/// `module type of struct include M1 include M2 ... end`, e.g. to extend a
/// module of the stdlib (OCaml 5.6)?
fn includes_of_paths(items: &[StrItem]) -> bool {
    !items.is_empty() && items.iter().all(|i| matches!(i, StrItem::SInclude(ModExpr::MPath(_))))
}

/// The constructors (and their inline records' fields) of declarations.
fn add_constructors(vars: &mut Table, decls: Option<&[ConstructorDecl]>) {
    for decl in decls.into_iter().flatten() {
        vars.set(key(Ns::Constructor, &decl.name), Entry::Null);
        for f in decl.record.iter().flatten() {
            vars.set(key(Ns::Field, &f.name), Entry::Null);
        }
    }
}

/// Coerce a module or functor to a module type (None: no restriction):
/// keep only the components the signature lists (recursively).
pub fn coerce(m: &Rc<Module>, sig: Option<&Rc<Module>>) -> Rc<Module> {
    let Some(sig) = sig else { return m.clone() };
    if let Module::FunctorSig { param_sig, result_sig } = &**sig {
        let Module::Functor(f) = &**m else { fatal("a functor was expected") };
        let mut f = f.clone();
        f.arg_sigs = std::iter::once(param_sig.clone()).chain(f.arg_sigs.iter().cloned()).collect();
        f.result_sigs.push(result_sig.clone());
        return Rc::new(Module::Functor(f));
    }
    let Module::Struct(mvars) = &**m else { fatal("a structure was expected") };
    let mvars = mvars.borrow();
    let sig_vars = vars_of(sig);
    let sig_vars = sig_vars.borrow();
    let mut vars = Table::new();
    for (k, sub) in sig_vars.entries() {
        let ns = key_ns(k);
        if ns == Ns::ModType as u8 || ns == Ns::Type as u8 {
            let component = mvars.get(k).cloned().unwrap_or_else(|| sub.clone());
            vars.set(k.clone(), component);
            continue;
        }
        let Some(component) = mvars.get(k) else {
            fatal(format!("the module has no component {}{}", ns_name_of(ns), crate::interp::show(key_name(k))))
        };
        if ns == Ns::Module as u8 {
            let Entry::Module(c) = component else { fatal("a module was expected") };
            let sub = sub.module();
            let c = if sub.is_some() { resolve_module(c) } else { c.clone() };
            vars.set(k.clone(), Entry::Module(coerce(&c, sub.as_ref())));
        } else {
            // an exception, possibly hidden in the structure by a type
            // declared after it
            let mut component = component.clone();
            if ns == Ns::Constructor as u8 {
                let exception_key = key(Ns::Exception, key_name(k));
                if sig_vars.has(&exception_key) {
                    if let Some(e) = mvars.get(&exception_key) {
                        component = e.clone();
                    }
                }
            }
            vars.set(k.clone(), component);
        }
    }
    Module::structure(vars)
}

fn ns_name_of(ns: u8) -> &'static str {
    const ALL: [Ns; 7] = [Ns::Value, Ns::Constructor, Ns::Field, Ns::Module, Ns::ModType, Ns::Type, Ns::Exception];
    ns_name(ALL[ns as usize])
}
