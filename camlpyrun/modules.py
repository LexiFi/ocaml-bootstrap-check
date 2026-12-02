"""Structures and modules: evaluating the items of a structure into an
environment and the components of a module, module expressions (paths,
functors and their applications, constraints), module types and
signatures, and the coercion of a module to a signature (which keeps only
the components the signature lists).

Values are compiled and evaluated by compiler.py; the environments and
type declarations are those of env.py.
"""

from . import prims
from . import syntax as S
from .disambiguate import constructor
from .env import (CONSTRUCTOR, EXCEPTION, FIELD, MODTYPE, MODULE, TYPE, Env,
                  LazyModule, declare_extension_constructors, declare_types,
                  module_alias)
from .values import Functor, FunctorSig, LocPrim, Module, Signature, OCamlError


# -- Structures -------------------------------------------------------------


def eval_items(items, env, path):
    """Evaluate the items of a structure in turn; return the final
    environment and the components of the structure (a dict, see Module).
    Everything an item defines is a component, except what `open` brings
    into scope."""
    exports = {}
    for item in items:
        exported = True
        match item:
            case S.SLet(rec, bindings):
                env = C.eval_let(rec, bindings, env)
            case S.SEval(expr):
                C.eval_expr(expr, env)
                continue
            case S.SType(decls):
                env = declare_types(decls, env, path)
            case S.SException(decl, None):
                env = declare_extension_constructors([decl], env, path)
            case S.SException(decl, alias):
                c = constructor(env, alias)
                env = Env({CONSTRUCTOR + decl.name: c,
                           EXCEPTION + decl.name: c}, env)
            case S.STypeExtension(decls):
                env = declare_extension_constructors(decls, env, path)
            case S.SExternal(name, params, prim):
                env = Env({name: make_external(prim, params)}, env)
            case S.SModule(name, S.MPath(names)):
                env = Env({MODULE + name: module_alias(names, env)}, env)
            case S.SModule(name, mexpr):
                module = eval_module_expr(mexpr, env, subpath(path, name))
                env = Env({MODULE + name: module}, env)
            case S.SModuleType(name, mtype):
                sig = None if mtype is None else eval_module_type(mtype, env)
                env = Env({MODTYPE + name: sig}, env)
            case S.SRecModules(bindings):
                env = eval_rec_modules(bindings, env, path)
            case S.SOpen(mexpr):
                env = Env(eval_module_expr(mexpr, env, None).vars, env)
                exported = False
            case S.SInclude(mexpr):
                env = Env(eval_module_expr(mexpr, env, None).vars, env)
            case _:
                raise OCamlError("cannot evaluate %r" % (item,))
        if exported:
            exports.update(env.vars)
        if env.cache is None and env.parent is not None:
            env.cache = {}
    return env, exports


def make_external(prim, params):
    """The value of `external name : type = "prim"`, where the type has the
    given parameters ((label, optional) pairs)."""
    if not params:
        if prim.startswith("%loc_"):
            return LocPrim(prim[len("%loc_"):])
        # e.g. `external argv : string array = "%sys_argv"`: ocamlc
        # compiles each use as a call with argument (), which here always
        # gives the same value.
        return prims.lookup_primitive(prim, 1).fn(0)
    p = prims.lookup_primitive(prim, len(params))
    if all(label == "" for label, _ in params):
        return p
    # With labels: a closure calling the primitive.
    names = ["x%d" % i for i in range(len(params))]
    fun_params = [S.Param(label, optional, S.PVar(name))
                  for (label, optional), name in zip(params, names)]
    body = S.Apply(S.Const(p), [S.Var(name) for name in names])
    return C.function(fun_params, body, Env({}, None))


def subpath(path, name):
    return None if path is None else path + "." + name


def eval_module_expr(mexpr, env, path):
    """The value (Module or Functor) of a module expression. `path` is the
    path of the module, if it is bound to a name (used to name exceptions,
    as in ocamlc: e.g. "Foo.M", or "Foo.F(X)" in the body of functor F)."""
    match mexpr:
        case S.MStruct(items):
            return Module(eval_items(items, env, path)[1])
        case S.MPath(names):
            return env.module_path(names)
        case S.MFunctor(param, mtype, body):
            param_sig = None if mtype is None else eval_module_type(mtype, env)
            body_path = None
            if path is not None and param is not None:
                body_path = "%s(%s)" % (path, param)
            return Functor(param, param_sig, body, env, body_path)
        case S.MApply(func, arg):
            # the argument is evaluated first, as in ocamlc
            arg = None if arg is None else eval_module_expr(arg, env, None)
            return apply_functor(eval_module_expr(func, env, None), arg)
        case S.MConstraint(m, mtype):
            return coerce(eval_module_expr(m, env, path),
                          eval_module_type(mtype, env))
        case S.MUnpack(e):
            return C.eval_expr(e, env)
    raise OCamlError("cannot evaluate module %r" % (mexpr,))


def apply_functor(f, arg):
    if type(f) is not Functor:
        raise OCamlError("applying a module that is not a functor")
    env = f.env
    if f.param is not None:
        for sig in f.arg_sigs + (f.param_sig,):
            arg = coerce(arg, sig)
        if f.param != "_":
            env = Env({MODULE + f.param: arg}, env)
    result = eval_module_expr(f.body, env, f.body_path)
    for sig in f.result_sigs:
        result = coerce(result, sig)
    return result


def eval_rec_modules(bindings, env, path):
    """`module rec M1 : S1 = me1 and ...`: each Mi is first bound to an
    empty module, filled in once me_i is evaluated (code that runs later
    finds the components; using them too early is an error, like OCaml's
    Undefined_recursive_module)."""
    placeholders = {MODULE + name: Module({}) for name, _, _ in bindings}
    env = Env(placeholders, env)
    for name, mtype, mexpr in bindings:
        module = coerce(eval_module_expr(mexpr, env, subpath(path, name)),
                        eval_module_type(mtype, env))
        placeholders[MODULE + name].vars.update(module.vars)
    return env


# -- Module types ----------------------------------------------------------------


def eval_module_type(mtype, env):
    """The Signature, FunctorSig or None (no restriction) of a module
    type."""
    match mtype:
        case S.MTSig(items):
            return eval_signature(items, env)
        case S.MTPath(names):
            return env.lookup_in(MODTYPE, ".".join(names))
        case S.MTFunctor(param, param_type, result):
            param_sig = None
            if param_type is not None:
                param_sig = eval_module_type(param_type, env)
            if param not in (None, "_") and type(param_sig) is Signature:
                env = Env({MODULE + param: param_sig}, env)
            return FunctorSig(param_sig, eval_module_type(result, env))
        case S.MTWith(m, modules):
            sig = eval_module_type(m, env)
            for names, destructive in modules:
                sig = constrain_module(sig, names, destructive)
            return sig
        case S.MTTypeOf(S.MPath(names)):
            return signature_of(env.module_path(names))
        case S.MTTypeOf(S.MStruct(items)) if items and all(
                type(i) is S.SInclude and type(i.mexpr) is S.MPath
                for i in items):
            # `module type of struct include M end`, e.g. to extend a module
            # of the stdlib (OCaml 5.6): the union of the signatures
            vars = {}
            for i in items:
                sig = signature_of(env.module_path(i.mexpr.names))
                if sig is None:
                    return None
                vars.update(sig.vars)
            return Signature(vars)
        case S.MTTypeOf(_):
            # e.g. `module type of struct include F(X) end`: computing it
            # would mean evaluating the module (applying F). We don't
            # restrict instead; in the compiler sources, such a module type
            # is that of a module defined by the same expression.
            return None
        case S.MTAlias(_):
            return None
    raise OCamlError("cannot evaluate module type %r" % (mtype,))


def constrain_module(sig, names, destructive):
    """`sig with module N1.N2 = P` (the submodule is then unrestricted) or
    `sig with module N1.N2 := P` (the submodule is removed)."""
    if type(sig) is not Signature:
        return sig
    vars = dict(sig.vars)
    key = MODULE + names[0]
    if len(names) > 1:
        vars[key] = constrain_module(vars.get(key), names[1:], destructive)
    elif destructive:
        vars.pop(key, None)
    else:
        vars[key] = None
    return Signature(vars)


def signature_of(value):
    """The signature of a module value (`module type of M`)."""
    if type(value) is not Module:
        return None
    return Signature({k: (v if k.startswith(MODTYPE) else None)
                      for k, v in value.vars.items()})


def eval_signature(items, env):
    """The Signature of `sig items end`."""
    vars = {}

    def add_constructors(decls):
        for decl in decls:
            vars[CONSTRUCTOR + decl.name] = None
            for f in decl.record or []:
                vars[FIELD + f.name] = None

    for item in items:
        match item:
            case S.SigValue(name):
                vars[name] = None
            case S.SigType(decls):
                for decl in decls:
                    vars[TYPE + decl.name] = None
                    add_constructors(decl.constructors or [])
                    for f in decl.fields or []:
                        vars[FIELD + f.name] = None
            case S.SigException(decl):
                add_constructors([decl])
                vars[EXCEPTION + decl.name] = None
            case S.SigTypeExtension(decls):
                add_constructors(decls)
                for decl in decls:
                    vars[EXCEPTION + decl.name] = None
            case S.SigModule(name, mtype):
                sig = eval_module_type(mtype, env)
                vars[MODULE + name] = sig
                if type(sig) is Signature:
                    env = Env({MODULE + name: sig}, env)
            case S.SigModuleType(name, mtype):
                sig = None if mtype is None else eval_module_type(mtype, env)
                vars[MODTYPE + name] = sig
                env = Env({MODTYPE + name: sig}, env)
            case S.SigInclude(mtype):
                sig = eval_module_type(mtype, env)
                if type(sig) is not Signature:
                    raise OCamlError("include of a non-signature module "
                                     "type: %r" % (mtype,))
                vars.update(sig.vars)
                env = Env(sig.vars, env)
            case S.SigOpen(names):
                env = Env(env.module_path(names).vars, env)
            case _:
                raise OCamlError("cannot evaluate signature item %r"
                                 % (item,))
    return Signature(vars)


def interface_module(items, env):
    """The module of a compilation unit that has an interface (.mli) but
    no implementation, such as Parsetree: it only defines types, whose
    constructors and fields the units using it need (and module types)."""
    vars = {}
    for item in items:
        match item:
            case S.SigType(decls):
                env = declare_types(decls, env)
                vars.update(env.vars)
            case S.SigModule(name, S.MTSig(sub_items)):
                vars[MODULE + name] = interface_module(sub_items, env)
                env = Env({MODULE + name: vars[MODULE + name]}, env)
            case S.SigModuleType(name, mtype):
                sig = None if mtype is None else eval_module_type(mtype, env)
                vars[MODTYPE + name] = sig
                env = Env({MODTYPE + name: sig}, env)
            case S.SigOpen(names):
                env = Env(env.module_path(names).vars, env)
            case S.SigValue(_) | S.SigModule(_, _) | S.SigException(_) \
                    | S.SigTypeExtension(_) | S.SigInclude(_):
                pass            # (only the types are needed)
            case _:
                raise OCamlError("unsupported item in an interface-only "
                                 "unit: %r" % (item,))
    return Module(vars)


def coerce(value, sig):
    """Coerce a module or functor to a module type: keep only the
    components the signature lists (recursively)."""
    if sig is None:
        return value
    if type(sig) is FunctorSig:
        if type(value) is not Functor:
            raise OCamlError("a functor was expected")
        return Functor(value.param, value.param_sig, value.body, value.env,
                       value.body_path, (sig.param,) + value.arg_sigs,
                       value.result_sigs + (sig.result,))
    if type(value) is not Module:
        raise OCamlError("a structure was expected")
    vars = {}
    for key, sub in sig.vars.items():
        if key.startswith(MODTYPE) or key.startswith(TYPE):
            vars[key] = value.vars.get(key, sub)
        elif key not in value.vars:
            raise OCamlError("the module has no component %s" % key)
        elif key.startswith(MODULE):
            component = value.vars[key]
            if sub is not None and type(component) is LazyModule:
                component = component.resolve()
            vars[key] = coerce(component, sub)
        elif key.startswith(CONSTRUCTOR) and \
                EXCEPTION + key[len(CONSTRUCTOR):] in sig.vars and \
                EXCEPTION + key[len(CONSTRUCTOR):] in value.vars:
            # an exception, possibly hidden in the structure by a type
            # declared after it
            vars[key] = value.vars[EXCEPTION + key[len(CONSTRUCTOR):]]
        else:
            vars[key] = value.vars[key]
    return Module(vars)


from . import compiler as C  # noqa: E402  (compiler.py uses this module)
