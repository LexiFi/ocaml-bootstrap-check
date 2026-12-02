"""Expressions and patterns compiled to Python closures.

`compile(expr, sc, tail)` turns an expression into a Python function of a
frame (see below) that returns its value: the syntax tree is examined
once, not each time the expression is evaluated. Patterns are compiled the
same way (`compile_pattern`) into matchers.

Variables. Each call of a function has a frame: a Python list whose first
element is the frame of the function that created the closure (its
parent), and the others the values of the variables bound in the function
(parameters, `let`, `match`, `for`...): each binding of a variable in the
source has its own slot, known when compiling (Scope, FrameScope). A
variable of an enclosing function is found through the parents:
`f[0][0][3]`. Closures capture the frame they are created in; a loop body
that creates closures has a frame per iteration, so that each closure sees
the variables of its own iteration.

What is not a local variable (the components of structures, constructors,
types, modules) is looked up in an environment (env.Env), which is also
in a slot: the frame of an expression at the level of a structure holds
the environment of the structure, and `let open`, `let module` and `let
exception` put an extended environment in a new slot. In `let open M in
e`, a local variable of e bound outside the `open` may be hidden by a
component of M: this is checked when the variable is used. Module
expressions (`let module M = struct ... end`, first-class modules) see the
local variables in an environment made of their values (`materialize`).

Tail calls: OCaml programs loop with tail calls, which must not use up the
Python stack. An application in tail position (`tail`: the body of a
function, and the branches, bodies and second parts of what is in tail
position) does not call the function: it returns a TailCall (the compiled
body of the function and its frame), and whatever runs the body of a
function (`run`) loops until it gets a value.

Evaluation order follows ocamlc, as in the rest of the evaluator: the
arguments of an application, and the components of tuples and
constructors, right to left (then the function, for applications); `let ...
and ...` left to right; the components of a tuple that is matched (without
exception cases) left to right.
"""

import collections
import os
from dataclasses import fields as dataclass_fields

from . import prims
from . import syntax as S
from .disambiguate import (annotation_hint, argument_type, constructor, field,
                           node_constructor, record_type)
from .env import (ALL_FIELDS, MODULE, TYPE, Env,
                  declare_extension_constructors, located_error,
                  lookup_component, record_size)
from .modules import eval_module_expr
from .translprim import lazy_force
from .values import (DOUBLE_ARRAY_TAG, FORCING_TAG, FORWARD_TAG, LAZY_TAG,
                     MISSING, OBJECT_TAG, PREDEFINED_SLOTS, Block, Closure,
                     LocPrim, OCamlError, OCamlException, Prim, fresh_oo_id,
                     hash_variant, location_exception, make_array,
                     ocaml_string)


# The Python exceptions that are OCaml exceptions (see exception_value)
CAUGHT = (OCamlException, RecursionError)


def exception_value(e):
    """The OCaml exception value for a Python exception caught while
    evaluating OCaml code: an OCamlException, or a RecursionError, which
    is OCaml's Stack_overflow."""
    if type(e) is RecursionError:
        return PREDEFINED_SLOTS["Stack_overflow"]
    return e.value


def match_failure(loc):
    return location_exception("Match_failure", loc)


class TailCall:
    """A call in tail position, to be made by `run`: evaluate `code` in
    `frame`."""
    __slots__ = ("code", "frame")

    def __init__(self, code, frame):
        self.code = code
        self.frame = frame


def run(code, frame):
    """Evaluate compiled code that may end with tail calls (the body of a
    function)."""
    result = code(frame)
    while type(result) is TailCall:
        result = result.code(result.frame)
    return result


# -- Scopes (when compiling) --------------------------------------------------


class FrameScope:
    """The frame of a function (or of a structure-level expression, or of
    a loop body), when compiling: its parent and the number of its slots
    (slot 0: the parent frame)."""
    __slots__ = ("parent", "size")

    def __init__(self, parent):
        self.parent = parent
        self.size = 1

    def alloc(self):
        slot = self.size
        self.size += 1
        return slot


VAR, OPEN, ENV = "var", "open", "env"


class Scope:
    """What is in scope at a point of the source, when compiling: a chain
    of variables (VAR: `name` is in `slot` of `frame`) and of environments
    (OPEN or ENV: the environment is in `slot` of `frame`; OPEN for `let
    open`, whose module may hide the variables before it), innermost
    first. `frame` is the FrameScope of the code being compiled; `env`
    where the current environment is, as (FrameScope, slot)."""
    __slots__ = ("frame", "kind", "name", "slot", "env", "next", "annot")

    def __init__(self, frame, kind, name, slot, env, next, annot=None):
        self.frame = frame
        self.kind = kind
        self.name = name
        self.slot = slot
        self.env = env
        self.next = next
        self.annot = annot      # VAR: the path of its type, if annotated

    def bind(self, name, slot, annot=None):
        return Scope(self.frame, VAR, name, slot, self.env, self, annot)

    def with_env(self, slot, opened=False):
        """The environment is now in `slot` of the current frame."""
        return Scope(self.frame, OPEN if opened else ENV, None, slot,
                     (self.frame, slot), self)

    def new_frame(self):
        """The scope of code that runs in a new frame (a function, a loop
        body), whose parent is the current one."""
        return Scope(FrameScope(self.frame), ENV, None, None, self.env,
                     self)


def toplevel_scope():
    """The scope of an expression at the level of a structure: a frame
    whose slot 1 is the environment."""
    frame = FrameScope(None)
    slot = frame.alloc()
    return Scope(frame, ENV, None, slot, (frame, slot), None)


def getter(frame, target, slot):
    """The code that gets `slot` of the frame `target` (a FrameScope) from
    code running in `frame`."""
    depth = 0
    while frame is not target:
        frame = frame.parent
        depth += 1
    if depth == 0:
        return lambda f: f[slot]
    if depth == 1:
        return lambda f: f[0][slot]
    if depth == 2:
        return lambda f: f[0][0][slot]
    if depth == 3:
        return lambda f: f[0][0][0][slot]

    def get(f):
        for _ in range(depth):
            f = f[0]
        return f[slot]
    return get


def env_getter(sc):
    """The code that gets the current environment."""
    return getter(sc.frame, sc.env[0], sc.env[1])


def resolve(sc, name):
    """The variable `name`, if it is a local variable: the Scope that binds
    it, and the OPEN scopes between, that may hide it. None otherwise."""
    opens = []
    while sc is not None:
        if sc.kind is VAR:
            if sc.name == name:
                return sc, opens
        elif sc.kind is OPEN:
            opens.append(sc)
        sc = sc.next
    return None


def materialize(sc):
    """The code that makes, from the frame, the environment in which a
    module expression sees the local variables in scope."""
    env = env_getter(sc)
    entries = []
    seen = set()
    opens = []
    s = sc
    while s is not None:
        if s.kind is VAR and s.name not in seen:
            seen.add(s.name)
            entries.append((s.name, getter(sc.frame, s.frame, s.slot),
                            [getter(sc.frame, o.frame, o.slot)
                             for o in opens]))
        elif s.kind is OPEN:
            opens.append(s)
        s = s.next
    if not entries:
        return env

    def code(f):
        vars = {}
        for name, get, hiding in reversed(entries):
            if not any(name in h(f).vars for h in hiding):
                vars[name] = get(f)
        return Env(vars, env(f))
    return code


def needs_locals(mexpr):
    """Can a module expression use local variables?"""
    t = type(mexpr)
    if t is S.MPath:
        return False
    if t is S.MApply:
        return needs_locals(mexpr.func) or (
            mexpr.arg is not None and needs_locals(mexpr.arg))
    if t is S.MConstraint:
        return needs_locals(mexpr.mexpr)
    return True


def module_env(sc, mexpr):
    """The code that gives the environment in which to evaluate a module
    expression."""
    return materialize(sc) if needs_locals(mexpr) else env_getter(sc)


# Several tables here are keyed by the id of a node of the syntax tree
# (memo below, COMPILED, SOME_CONSTANTS, FORMATS): nodes are mutable
# dataclasses, which cannot be keys. Each entry also holds the node, which
# keeps it alive, so that its id is not reused by another node.

def contains(node, kinds, memo):
    """Does a piece of syntax contain nodes of the given types? (`memo`:
    the answers so far, by id of node.)"""
    if type(node) in kinds:
        return True
    if isinstance(node, (list, tuple)):
        return any(contains(x, kinds, memo) for x in node)
    if not hasattr(node, "__dataclass_fields__"):
        return False
    entry = memo.get(id(node))
    if entry is None:
        entry = memo[id(node)] = (node, any(
            contains(getattr(node, f.name), kinds, memo)
            for f in dataclass_fields(node)
            if f.name not in ("cache", "shared", "annot")))
    return entry[1]


CLOSURES = (S.Fun, S.Lazy)
CLOSURES_MEMO = {}


def creates_closures(node):
    """Does a piece of syntax contain functions (or lazy values)?"""
    return contains(node, CLOSURES, CLOSURES_MEMO)


# -- Entry points -------------------------------------------------------------

COMPILED = {}       # id of a node -> (it, compiled code, frame size)


def toplevel_frame(env, size):
    frame = [None] * size
    frame[1] = env
    return frame


def eval_expr(expr, env):
    """The value of the expression `expr` (at the level of a structure)
    in the environment `env`."""
    entry = COMPILED.get(id(expr))
    if entry is None:
        sc = toplevel_scope()
        code = compile(expr, sc)
        entry = COMPILED[id(expr)] = (expr, code, sc.frame.size)
    return entry[1](toplevel_frame(env, entry[2]))


def eval_let(rec, bindings, env):
    """Evaluate the bindings of a `let` item of a structure; return the
    extended environment."""
    entry = COMPILED.get(id(bindings))
    if entry is None:
        sc = toplevel_scope()
        bind, inner = compile_bindings(rec, bindings, sc)
        names, envs = [], []
        while inner is not sc:
            if inner.kind is VAR:
                names.append((inner.name, inner.slot))
            else:
                envs.append(inner.slot)     # modules: see bind_pattern
            inner = inner.next
        entry = COMPILED[id(bindings)] = (bindings, (bind, names, envs),
                                          sc.frame.size)
    (bind, names, envs), size = entry[1], entry[2]
    frame = toplevel_frame(env, size)
    bind(frame)
    vars = {}
    for slot in envs:
        vars.update(frame[slot].vars)
    for name, slot in names:
        vars[name] = frame[slot]
    return Env(vars, env)


def compile(expr, sc, tail=False):
    """The code of an expression: a function of the frame."""
    try:
        compiler = COMPILERS[type(expr)]
    except KeyError:
        raise OCamlError("cannot evaluate %r" % (expr,)) from None
    return compiler(expr, sc, tail)


# -- Functions ----------------------------------------------------------------


class FunCode:
    """A function, compiled: its parameters (syntax.Param), whether some
    are labelled, the code of its body (in tail position), the size of its
    frames, and how to bind its parameters: if they are all variables
    without default value (`simple`), to slots 1, 2...; else with
    `binders`: (code of the default value or None, matcher, pattern, code
    of the environment for the matcher, post) for each (see bind_pattern
    for post).

    `plain_arity`: its number of parameters if none is labelled, else -1.
    The common case, a closure not partially applied, without labels,
    given exactly its arguments, is then `plain_arity == len(values)`
    (see the fast paths of call, apply and compile_apply)."""
    __slots__ = ("params", "labelled", "plain_arity", "body", "size",
                 "simple", "binders", "padding")

    def __init__(self, params, body, sc):
        self.params = params
        self.labelled = any(p.label for p in params)
        self.plain_arity = -1 if self.labelled else len(params)
        sc = sc.new_frame()
        frame = sc.frame
        self.simple = all(type(p.pat) is S.PVar and p.default is None
                          for p in params)
        if self.simple:
            self.binders = None
            for p in params:
                sc = sc.bind(p.pat.name, frame.alloc(), p.pat.annot)
        else:
            self.binders = []
            for p in params:
                default = None if p.default is None else compile(p.default,
                                                                  sc)
                env = env_getter(sc)
                matcher, sc, post = bind_pattern(p.pat, sc)
                self.binders.append((default, matcher, p.pat, env, post))
        self.body = compile(body, sc, True)
        self.size = frame.size
        self.padding = (None,) * (frame.size - 1 - len(params))


def bind_params(fc, parent, values):
    """The frame in which to evaluate the body of the function `fc`
    (closed in the frame `parent`), with its parameters bound to `values`
    (one per parameter). Default values of optional parameters are
    computed here, in order, in the scope of the previous parameters."""
    if fc.simple:
        return [parent, *values, *fc.padding]
    f = [parent, *((None,) * (fc.size - 1))]
    for (default, matcher, pat, env, post), value in zip(fc.binders,
                                                         values):
        if default is not None:
            value = default(f) if value == 0 else value.fields[0]
        e = env(f)
        if not matcher(value, f, e):
            raise match_failure(pat.loc)
        if post is not None:
            post(f, e)
    return f


# -- Labelled and optional arguments ------------------------------------------
#
# Labelled and optional arguments are matched with parameters at run time,
# following what the type checker does at compile time (collect_apply_args
# in typing/typecore.ml), with the parameters of the closure being applied
# standing for the type of the function:
#
#   - each parameter, in order, takes the first argument with its label
#     (the first unlabelled argument for an unlabelled parameter); `~l:e`
#     given for an optional parameter `?l` is passed as `Some e`;
#   - an optional parameter without an argument is "eliminated" (gets None)
#     if an unlabelled argument remains to be matched at that point;
#   - other parameters without an argument stay missing: the result is a
#     partial application;
#   - arguments not matched by any parameter are for the result of the
#     function;
#   - as an exception, if all arguments are unlabelled and there are at
#     least as many of them as (non-optional) parameters, at least one of
#     which is labelled, labels are ignored: arguments are matched in order,
#     and optional parameters are eliminated.

ELIMINATED = object()       # an optional parameter that gets None

SOME_CONSTANTS = {}         # id of an expression -> (it, Some its value)


def some(e, v):
    """`Some v`, for an argument `~l:e` (of value v) given for an optional
    parameter `?l`: the type checker wraps it in `Some`, which is a
    constant if e is (see is_static), the same value each time."""
    if e is None or not is_static(e, v):
        return Block(0, [v])
    entry = SOME_CONSTANTS.get(id(e))
    if entry is None:
        entry = SOME_CONSTANTS[id(e)] = (e, Block(0, [v]))
    return entry[1]


def assign(params, filled, labels):
    """Match arguments (given by their labels) with the parameters of a
    closure (those still missing, if `filled` is not None). Returns a dict
    mapping parameter indices to argument indices (or ELIMINATED), and the
    list of the indices of the arguments left over, in order."""
    missing = [i for i in range(len(params))
               if filled is None or filled[i] is MISSING]
    remaining = list(range(len(labels)))
    assignment = {}
    ignore_labels = (
        all(label == "" for label in labels)
        and any(params[i].label and not params[i].optional for i in missing)
        and len(labels) >= sum(not params[i].optional for i in missing))
    for i in missing:
        if not remaining:
            break
        p = params[i]
        if ignore_labels:
            if p.optional:
                assignment[i] = ELIMINATED
            else:
                assignment[i] = remaining.pop(0)
            continue
        for j in remaining:
            if labels[j][1:] == p.label:       # (~l or ?l)
                assignment[i] = j
                remaining.remove(j)
                break
        else:
            if p.optional and any(labels[j] == "" for j in remaining):
                assignment[i] = ELIMINATED
    return assignment, remaining


def saturate(f, values, labels, assignment=None, exprs=None):
    """Give arguments to the closure `f`. If all its parameters then have an
    argument, returns the frame and the code of the body to evaluate, and
    the arguments left over for the result (values, labels); otherwise
    returns (None, partially applied closure, [], None). `assignment` is
    the result of `assign` for these arguments if already known; `exprs`,
    the expressions of the arguments, if known (see some)."""
    fc = f.code
    params = fc.params
    n = len(params)
    if f.filled is None and labels is None and not fc.labelled:
        # Fast path: no labels
        if len(values) < n:
            filled = values + [MISSING] * (n - len(values))
            return None, Closure(fc, f.frame, filled), [], None
        return (bind_params(fc, f.frame, values[:n]), fc.body, values[n:],
                None)
    if labels is None:
        labels = [""] * len(values)
    if assignment is None:
        assignment, leftover = assign(params, f.filled, labels)
    else:
        used = set(assignment.values())
        leftover = [j for j in range(len(values)) if j not in used]
    filled = list(f.filled) if f.filled is not None else [MISSING] * n
    for i, j in assignment.items():
        if j is ELIMINATED:
            filled[i] = 0                               # None
        elif params[i].optional and labels[j].startswith("~"):
            filled[i] = some(exprs and exprs[j], values[j])
        else:
            filled[i] = values[j]
    rest = list(f.pending or []) + [(labels[j], values[j]) for j in leftover]
    if any(v is MISSING for v in filled):
        return None, Closure(fc, f.frame, filled, rest), [], None
    rest_labels = [label for label, _ in rest]
    rest_values = [v for _, v in rest]
    if all(label == "" for label in rest_labels):
        rest_labels = None
    return (bind_params(fc, f.frame, filled), fc.body, rest_values,
            rest_labels)


def call(f, values, labels, assignment, exprs, tail):
    """Apply the function value `f` to the values of the arguments of an
    application (see saturate for `assignment` and `exprs`). All calls but
    the last are made here; the last one is a tail call if `tail`."""
    frame = None
    while type(f) is Closure:
        fc = f.code
        if labels is None and f.filled is None and \
                fc.plain_arity == len(values):
            # Fast path: exactly its arguments, no labels
            frame, body = bind_params(fc, f.frame, values), fc.body
            values = []
            break
        frame, body, values, labels = saturate(f, values, labels,
                                               assignment, exprs)
        assignment = exprs = None
        if frame is None:
            return body                 # partial application
        if not values:
            break
        f = run(body, frame)
        frame = None
    if frame is not None:
        return TailCall(body, frame) if tail else run(body, frame)
    if values:
        return apply(f, values, labels)
    return f


def apply(f, values, labels=None):
    """Apply the function value `f` to a list of values (with their labels,
    see Apply in syntax.py)."""
    while True:
        if type(f) is Closure:
            fc = f.code
            if labels is None and f.filled is None and \
                    fc.plain_arity == len(values):
                return run(fc.body, bind_params(fc, f.frame, values))
            frame, body, values, labels = saturate(f, values, labels)
            if frame is None:
                return body                 # partial application
            result = run(body, frame)
        elif type(f) is Prim:
            if labels is not None:
                raise OCamlError("labelled arguments for primitive %s"
                                 % f.name)
            values = list(f.args) + values
            if len(values) < f.arity:
                return Prim(f.name, f.arity, f.fn, tuple(values))
            result = f.fn(*values[:f.arity])
            values = values[f.arity:]
        else:
            raise OCamlError("applying a non-function value %r" % (f,))
        if not values:
            return result
        f = result


prims.apply = apply


def compile_fun(expr, sc, tail):
    fc = FunCode(expr.params, expr.body, sc)
    return lambda f: Closure(fc, f)


def function(params, body, env):
    """A closure, at the level of a structure whose environment is `env`
    (for modules.make_external)."""
    sc = toplevel_scope()
    fc = FunCode(params, body, sc)
    return Closure(fc, toplevel_frame(env, sc.frame.size))


# -- Applications -------------------------------------------------------------

# For debugging (CAMLPYRUN_TRACE=1): the last function applications
# evaluated (their function, a Var); see also
# __main__.print_ocaml_backtrace.
RECENT_CALLS = (collections.deque(maxlen=40)
                if os.environ.get("CAMLPYRUN_TRACE") else None)


LAZY_OPERATOR_NAMES = {"&&", "||", "&", "or"}
# The names of operators that may need special evaluation in an application
SPECIAL_NAMES = LAZY_OPERATOR_NAMES | {"|>", "@@"}


LAZY_OPERATORS = ("%sequand", "%sequor")


def compile_apply(expr, sc, tail):
    func, args, labels = expr.func, expr.args, expr.labels
    func_code = compile(func, sc)
    codes = [compile(a, sc) for a in args]
    is_var = type(func) is S.Var
    trace = RECENT_CALLS is not None and is_var
    # (The functions below have a parameter expr=expr, not used: for
    # debugging, __main__.print_ocaml_backtrace finds the OCaml
    # applications being evaluated in the frames of the Python stack.)

    if labels is not None:
        def code(f, expr=expr):
            if trace:
                RECENT_CALLS.append(func)
            g, values, assignment = labelled_args(func_code, is_var, codes,
                                                  labels, f)
            return call(g, values, labels, assignment, args, tail)
        return code

    def general(values, g):
        # (after the evaluation of the arguments and of the function)
        if type(g) is Prim and not g.args and len(values) == g.arity:
            return g.fn(*values)
        if type(g) is Closure:
            fc = g.code
            if g.filled is None and fc.plain_arity == len(values):
                frame = bind_params(fc, g.frame, values)
                return TailCall(fc.body, frame) if tail \
                    else run(fc.body, frame)
        return call(g, values, None, None, None, tail)

    if is_var and len(args) == 2 and func.name in SPECIAL_NAMES:
        # e1 && e2 and e1 || e2 (if && and || are the primitives): the
        # second operand is in tail position, and only evaluated if needed.
        # x |> f and f @@ x: ocamlc compiles them as f x, x first.
        a0, a1 = codes
        # (compiled again in tail position only if needed: compiling it
        # twice at every level of e1 && e2 && ... would be exponential)
        a1_tail = compile(args[1], sc, True) if tail else a1
        revapply = {"|>": "%revapply", "@@": "%apply"}.get(func.name)

        def code(f, expr=expr):
            if trace:
                RECENT_CALLS.append(func)
            g = func_code(f)
            if type(g) is Prim and not g.args:
                if g.name in LAZY_OPERATORS:
                    is_and = g.name == "%sequand"
                    if bool(a0(f)) != is_and:
                        return 1 - is_and
                    return a1_tail(f)
                if revapply is not None and g.name == revapply:
                    if revapply == "%revapply":
                        values = [a0(f)]
                        h = a1(f)
                    else:
                        values = [a1(f)]
                        h = a0(f)
                    return general(values, h)
            # Not one of those primitives: an ordinary application (the
            # arguments right to left; the function, a variable, was
            # looked up first, which has no effect)
            second = a1(f)
            values = [a0(f), second]
            return general(values, g)
        return code

    # One or two arguments, the most common cases: `general`, written out
    # (this is the hottest code of the interpreter)
    if len(codes) == 1:
        a0, = codes

        def code(f, expr=expr):
            if trace:
                RECENT_CALLS.append(func)
            value = a0(f)
            g = func_code(f)
            if type(g) is Closure:
                fc = g.code
                if g.filled is None and fc.plain_arity == 1:
                    if fc.simple:
                        frame = [g.frame, value, *fc.padding]
                    else:
                        frame = bind_params(fc, g.frame, [value])
                    return TailCall(fc.body, frame) if tail \
                        else run(fc.body, frame)
            elif type(g) is Prim and not g.args and g.arity == 1:
                return g.fn(value)
            return call(g, [value], None, None, None, tail)
        return code

    if len(codes) == 2:
        a0, a1 = codes

        def code(f, expr=expr):
            if trace:
                RECENT_CALLS.append(func)
            second = a1(f)
            values = [a0(f), second]
            g = func_code(f)
            # (as general, inlined)
            if type(g) is Prim:
                if not g.args and g.arity == 2:
                    return g.fn(values[0], second)
            elif type(g) is Closure:
                fc = g.code
                if g.filled is None and fc.plain_arity == 2:
                    if fc.simple:
                        frame = [g.frame, values[0], second, *fc.padding]
                    else:
                        frame = bind_params(fc, g.frame, values)
                    return TailCall(fc.body, frame) if tail \
                        else run(fc.body, frame)
            return call(g, values, None, None, None, tail)
        return code

    reversed_codes = list(enumerate(codes))[::-1]

    def code(f, expr=expr):
        if trace:
            RECENT_CALLS.append(func)
        values = [None] * len(codes)
        for i, c in reversed_codes:
            values[i] = c(f)
        return general(values, func_code(f))
    return code


def labelled_args(func_code, is_var, codes, labels, f):
    """Evaluate the function and the arguments of an application with
    labels. Returns the function, the values of the arguments, and their
    assignment to the parameters of the function (if it is a closure), or
    None.

    As in ocamlc, arguments are evaluated right to left in the order of the
    parameters they are matched with (whatever their order in the source),
    after the arguments that are for the result of the function. To know
    that order, the function is evaluated first, if this has no side effect
    (it is a variable); otherwise, the arguments are evaluated right to left
    in the order of the source, then the function."""
    values = [None] * len(codes)
    if is_var:
        g = func_code(f)
        if type(g) is Closure:
            assignment, leftover = assign(g.code.params, g.filled, labels)
            matched = [assignment[i] for i in sorted(assignment)
                       if assignment[i] is not ELIMINATED]
            for j in list(reversed(leftover)) + list(reversed(matched)):
                values[j] = codes[j](f)
            return g, values, assignment
        for j in range(len(codes) - 1, -1, -1):
            values[j] = codes[j](f)
        return g, values, None
    for j in range(len(codes) - 1, -1, -1):
        values[j] = codes[j](f)
    return func_code(f), values, None


# -- Variables and constants --------------------------------------------------

LOCATION_VALUES = {}


def location_value(kind, loc):
    """The value of __LOC__ and the like at location `loc` (as computed
    by Translprim.lambda_of_loc): a constant (see is_static), the same
    value each time."""
    key = (kind, loc)
    if key not in LOCATION_VALUES:
        LOCATION_VALUES[key] = compute_location_value(kind, loc)
    return LOCATION_VALUES[key]


def compute_location_value(kind, loc):
    file, line, start, end = loc
    if kind == "FILE":
        return ocaml_string(file)
    if kind == "LINE":
        return line
    if kind == "LOC":
        return ocaml_string('File "%s", line %d, characters %d-%d'
                            % (file, line, start, end))
    if kind == "POS":
        return Block(0, [ocaml_string(file), line, start, end])
    if kind == "MODULE":
        name = os.path.basename(file).split(".")[0]
        return ocaml_string(name[:1].upper() + name[1:])
    raise OCamlError("unsupported primitive %%loc_%s" % kind)


def located(v, loc):
    """The value v of a variable used at `loc`; for __LOC__ and the like
    (a LocPrim), its value there: it depends on where it is used."""
    return location_value(v.kind, loc) if type(v) is LocPrim else v


def compile_var(expr, sc, tail):
    name, loc = expr.name, expr.loc
    # For what is looked up in the environment: the last environment and
    # value (environments do not change once made, and code usually runs
    # in the same environment, e.g. that of the structure where a function
    # is defined)
    last = [None, None]
    if expr.path is not None:
        path, env = expr.path, env_getter(sc)

        def code(f):
            e = env(f)
            if e is last[0]:
                return last[1]
            v = located(lookup_component(e.module_path(path), "", name),
                        loc)
            last[0], last[1] = e, v
            return v
        return code
    found = resolve(sc, name)
    if found is None:
        # a component of a structure, or a primitive
        env = env_getter(sc)

        def code(f):
            e = env(f)
            if e is last[0]:
                return last[1]
            v = located(e.lookup(name), loc)
            last[0], last[1] = e, v
            return v
        return code
    binding, opens = found
    local = getter(sc.frame, binding.frame, binding.slot)
    if not opens:
        return local
    hiding = [getter(sc.frame, o.frame, o.slot) for o in opens]

    def code(f):
        for h in hiding:
            vars = h(f).vars
            if name in vars:
                return located(vars[name], loc)
        return local(f)
    return code


def compile_const(expr, sc, tail):
    value = expr.value
    return lambda f: value


# -- Constructors, tuples, records --------------------------------------------


def is_static(e, v):
    """Is the expression e, whose value is v, a constant? As ocamlc
    compiles them (Translcore), constructors (but extension constructors),
    tuples, polymorphic variants and immutable records whose arguments are
    constants are constants: the same block each time they are evaluated
    (this matters for Marshal, which shares physically equal values). The
    nodes of such expressions keep their value (`shared`)."""
    t = type(e)
    if t is S.Const:
        return True
    if t is S.Construct or t is S.Variant:
        return (e.arg is None and type(v) is int) or e.shared is v
    if t is S.Tuple or t is S.Record:
        return e.shared is v
    return False


def static_record(e, record, value):
    """Is the record expression e (without base), whose value is `value`,
    of type `record`, a constant (see is_static)?"""
    if e.base is not None or any(record.mutable) or record.unboxed or \
            record.offset:
        return False
    return all(is_static(f, value.fields[record.index(name)])
               for name, f in e.fields)


def compile_construct(expr, sc, tail):
    """The code of a constructor (applied or not). It takes the type of
    the expected value (a TypeInfo), if known from the context: see
    hinted."""
    arg, annot, where = expr.arg, expr.annot, expr.where
    env = env_getter(sc)
    build, arg_code = (None, None) if arg is None else \
        construct_builder(expr, sc)
    if arg is not None and tail:
        # for an unboxed constructor (rare): its argument is in tail
        # position
        arg_code = deferred(arg, sc, tail)

    def code(f, t=None):
        e = env(f)
        hint = t if annot is None else annotation_hint(annot, e)
        c = node_constructor(expr, arg, hint, e, where)
        if arg is None:
            return construct_constant(c, expr)
        if c.unboxed and c.record is None:
            return arg_code(f)              # the value is the argument
        shared = expr.shared
        if shared:
            return shared
        value = build(c, f, e)
        if shared is None:
            expr.shared = value if c.slot is None and not c.unboxed and (
                static_record(arg, c.record, value)
                if c.record is not None else
                is_static(arg, value.fields[0]) if c.arity == 1 else
                all(is_static(a, v)
                    for a, v in zip(arg.items, value.fields))) else False
        return value
    return code


def construct_constant(c, expr):
    """A constructor without argument."""
    if c.arity == 0:
        value = c.tag if c.slot is None else c.slot
        if expr.shared is None:
            expr.shared = value if c.slot is None else False
        return value
    raise located_error(OCamlError(
        "constructor %s used without its argument (wrong constructor of "
        "that name?)" % c.name), expr.where)


def deferred(e, sc, tail=False):
    """The code of e, compiled when first used (for code that is seldom
    needed: compiling it each time would make compilation exponential in
    the nesting of constructors). As compilation allocates slots in the
    frame, which must be done before the frame is created, this is only
    for code that binds no variable."""
    if binds_variables(e):
        return compile(e, sc, tail)
    compiled = []

    def code(f, *args):
        if not compiled:
            compiled.append(compile(e, sc, tail))
        return compiled[0](f, *args)
    return code


BINDERS = (S.Let, S.Match, S.Try, S.For, S.While, S.Fun, S.Lazy,
           S.LetModule, S.LetOpen, S.LetException)
BINDERS_MEMO = {}


def binds_variables(node):
    """Does a piece of syntax bind variables (let, match, fun...), or
    allocate slots of the frame?"""
    return contains(node, BINDERS, BINDERS_MEMO)


def hinted(e, sc):
    """For an expression whose expected type may be known (an argument of
    a constructor, a field of a record): its code, and whether it takes
    that type (a TypeInfo or None) as second argument. A constructor there
    has that type (type-directed disambiguation)."""
    return compile(e, sc), type(e) is S.Construct and e.annot is None


def construct_builder(expr, sc):
    """For a constructor with an argument: a function of the constructor
    (once resolved), the frame and the environment that builds its value,
    and the code of its argument (each part of the argument is compiled
    once: that code is built from the code of the components of a tuple
    or record)."""
    arg = expr.arg
    record_code = items = None
    whole_typed = False
    if type(arg) is S.Record:
        record_code = record_builder(arg, sc)
        whole = compile_record(arg, sc, False, record_code)
    elif type(arg) is S.Tuple:
        items = [hinted(e, sc) for e in arg.items]
        whole = compile_tuple(arg, sc, False, [c for c, _ in items])
    else:
        whole, whole_typed = hinted(arg, sc)

    def build(c, f, env):
        # (c is not unboxed without a record: see compile_construct)
        if c.arity == 0:
            raise located_error(OCamlError(
                "constructor %s applied to an argument (wrong constructor "
                "of that name?)" % c.name), expr.where)
        if c.record is not None:
            if record_code is None:
                raise OCamlError("constructor %s expects a record" % c.name)
            block = record_code(f, env, c.record, c.tag)
            if c.slot is not None:
                block.fields[0] = c.slot
            return block
        if c.arity == 1:
            args = [whole(f, argument_type(c, 0)) if whole_typed
                    else whole(f)]
        elif items is None or len(items) != c.arity:
            raise OCamlError("constructor %s expects %d arguments"
                             % (c.name, c.arity))
        else:
            args = [None] * c.arity
            for i in range(c.arity - 1, -1, -1):
                item, typed = items[i]
                args[i] = item(f, argument_type(c, i)) if typed \
                    else item(f)
        if c.slot is not None:
            return Block(0, [c.slot] + args)
        return Block(c.tag, args)
    return build, whole


def compile_tuple(expr, sc, tail, codes=None):
    """(`codes`: those of the components, if already compiled.)"""
    items = expr.items
    if codes is None:
        codes = [compile(e, sc) for e in items]
    reversed_codes = list(enumerate(codes))[::-1]
    n = len(codes)

    def code(f):
        shared = expr.shared
        if shared:
            return shared
        values = [None] * n
        for i, c in reversed_codes:
            values[i] = c(f)
        block = Block(0, values)
        if shared is None:
            expr.shared = block if all(
                is_static(e, v) for e, v in zip(items, values)) else False
        return block
    return code


def record_builder(rexpr, sc):
    """`{ f1 = e1; ... }` or `{ base with f1 = e1; ... }`: a function of
    the frame, the environment, the RecordType, the tag of the block and
    the value of the base (if already evaluated) that builds the record.

    As in ocamlc, the base is evaluated first, then the fields in reverse
    order of the type definition (whatever their order in the source)."""
    fields = [(name,) + hinted(e, sc) for name, e in rexpr.fields]
    base_code = None if rexpr.base is None else compile(rexpr.base, sc)
    orders = {}     # RecordType -> the fields in the order of evaluation

    def build(f, env, record, tag, base=None):
        if base_code is not None and base is None:
            base = base_code(f)
        if record.unboxed:
            # a single field_code: the record is its value
            name, field_code, typed = fields[0]
            return field_code(f, record.field_type(name)) if typed \
                else field_code(f)
        order = orders.get(record)
        if order is None:
            order = orders[record] = sorted(
                ((record.index(name), name, field_code, typed)
                 for name, field_code, typed in fields),
                key=lambda x: x[0], reverse=True)
        if base_code is None:
            if len(fields) != len(record.names):
                raise OCamlError("some record fields are undefined")
            values = [None] * (record.offset + len(record.names))
        else:
            values = list(base.fields)
        for i, name, field_code, typed in order:
            values[i] = field_code(f, record.field_type(name)) if typed \
                else field_code(f)
        if record.float and tag == 0:
            tag = DOUBLE_ARRAY_TAG
        block = Block(tag, values)
        block.rtype = record
        return block
    return build


def compile_record(expr, sc, tail, build=None):
    """(`build`: its record_builder, if already made.)"""
    if build is None:
        build = record_builder(expr, sc)
    names = [name for name, _ in expr.fields]
    env = env_getter(sc)
    if expr.base is None:
        def code(f):
            shared = expr.shared
            if shared:
                return shared
            e = env(f)
            record = record_type(e, names, True)
            value = build(f, e, record, 0)
            if shared is None:
                expr.shared = value if static_record(expr, record, value) \
                    else False
            return value
        return code
    base_code = compile(expr.base, sc)
    shorts = [n.rpartition(".")[2] for n in names]

    def code(f):
        # { base with ... }: the base is evaluated first; its record type
        # is that of the result
        b = base_code(f)
        e = env(f)
        if type(b) is Block and b.rtype is not None and all(
                n in b.rtype.names for n in shorts):
            record = b.rtype
        else:
            record = record_type(
                e, names, False, len(b.fields) if type(b) is Block else None)
        return build(f, e, record, 0, b)
    return code


def compile_variant(expr, sc, tail):
    h = hash_variant(expr.tag)
    arg = expr.arg
    if arg is None:
        return lambda f: h
    arg_code = compile(arg, sc)

    def code(f):
        shared = expr.shared
        if shared:
            return shared
        v = arg_code(f)
        block = Block(0, [h, v])
        if shared is None:
            expr.shared = block if is_static(arg, v) else False
        return block
    return code


def compile_field(expr, sc, tail):
    record_code, name, where = compile(expr.expr, sc), expr.name, expr.where
    short = name.rpartition(".")[2]
    env = env_getter(sc)
    # `x.f` where x is a parameter `(x : M.t)`: f is a field of M.t (as the
    # type checker would pick, e.g. for a record read from a .cmi, which
    # does not remember its type)
    annot = None
    if type(expr.expr) is S.Var and expr.expr.path is None and "." not in name:
        found = resolve(sc, expr.expr.name)
        if found is not None and not found[1]:
            annot = found[0].annot
    annotated = [None, None]        # (environment, position) last looked up

    def annotated_position(e):
        if annotated[0] is not e:
            position = None
            try:
                t = e.lookup_in(TYPE, ".".join(annot))
            except OCamlError:
                t = None
            if t is not None:
                t = t.resolve()
                if t.record is not None:
                    position = t.record.positions.get(short)
            annotated[0], annotated[1] = e, position
        return annotated[1]

    def code(f):
        r = record_code(f)
        if type(r) is Block:
            rtype = r.rtype
            if rtype is not None:
                position = rtype.positions.get(short)
                if position is not None:
                    return r.fields[position]
            if annot is not None:
                position = annotated_position(env(f))
                if position is not None and position < len(r.fields):
                    return r.fields[position]
        fld = field(env(f), name, len(r.fields) if type(r) is Block
                    else None)
        if fld.record.unboxed:
            return r
        if fld.index >= len(r.fields):
            candidates = ALL_FIELDS.get(short, [])
            raise located_error(OCamlError(
                "field %s: no record type with this field has %d fields "
                "(candidates: %s)" % (name, len(r.fields), ", ".join(
                    "{%s}" % "; ".join(x.record.names)
                    for x in candidates))), where)
        return r.fields[fld.index]
    return code


def compile_set_field(expr, sc, tail):
    record_code, value_code = compile(expr.expr, sc), compile(expr.value,
                                                                sc)
    name = expr.name
    short = name.rpartition(".")[2]
    env = env_getter(sc)

    def code(f):
        v = value_code(f)
        r = record_code(f)
        if r.rtype is not None and short in r.rtype.positions:
            r.fields[r.rtype.positions[short]] = v
        else:
            r.fields[field(env(f), name, len(r.fields)).index] = v
        return 0
    return code


def compile_array(expr, sc, tail):
    codes = [compile(e, sc) for e in expr.items]
    reversed_codes = list(enumerate(codes))[::-1]

    def code(f):
        values = [None] * len(codes)
        for i, c in reversed_codes:
            values[i] = c(f)
        return make_array(values)
    return code


def compile_object(expr, sc, tail):
    codes = [compile(e, sc) for e in expr.vals]

    def code(f):
        # As built by CamlinternalOO: [methods; id; variables...]
        # (there are no methods)
        values = [c(f) for c in codes]
        return Block(OBJECT_TAG, [0, fresh_oo_id()] + values)
    return code


def compile_extension_constructor(expr, sc, tail):
    name, env = expr.name, env_getter(sc)
    return lambda f: constructor(env(f), name).slot


def compile_atomic_loc(expr, sc, tail):
    record_code, name, env = compile(expr.expr, sc), expr.field, \
        env_getter(sc)
    return lambda f: Block(0, [record_code(f), field(env(f), name).index])


# -- Control ------------------------------------------------------------------


def compile_if(expr, sc, tail):
    cond = compile(expr.cond, sc)
    then_ = compile(expr.then_, sc, tail)
    if expr.else_ is None:
        return lambda f: then_(f) if cond(f) else 0
    else_ = compile(expr.else_, sc, tail)
    return lambda f: then_(f) if cond(f) else else_(f)


def compile_sequence(expr, sc, tail):
    first, second = compile(expr.first, sc), compile(expr.second, sc, tail)

    def code(f):
        first(f)
        return second(f)
    return code


def loop_body(body, sc, var=None):
    """The body of a loop: (code, whether it runs in a frame of its own,
    the size of that frame, the slot of the loop variable). If it creates
    closures, each iteration has its own frame, so that the closures see
    the variables of their iteration."""
    own = creates_closures(body)
    if own:
        sc = sc.new_frame()
    slot = None
    if var:
        slot = sc.frame.alloc()
        sc = sc.bind(var, slot)
    code = compile(body, sc)
    return code, own, sc.frame.size, slot


def compile_while(expr, sc, tail):
    cond = compile(expr.cond, sc)
    body, own, size, _ = loop_body(expr.body, sc)
    if own:
        padding = (None,) * (size - 1)

        def code(f):
            while cond(f):
                body([f, *padding])
            return 0
        return code

    def code(f):
        while cond(f):
            body(f)
        return 0
    return code


def compile_for(expr, sc, tail):
    start_code, stop_code = compile(expr.start, sc), compile(expr.stop, sc)
    upward = expr.upward
    body, own, size, slot = loop_body(expr.body, sc, expr.var)

    def indices(f):
        # the bounds are evaluated left to right (as in ocamlc)
        start = start_code(f)
        stop = stop_code(f)
        return (range(start, stop + 1) if upward
                else range(start, stop - 1, -1))
    if own:
        # (the loop variable is the first slot of the frame of the body)
        padding = (None,) * (size - 2)

        def code(f):
            for i in indices(f):
                body([f, i, *padding])
            return 0
        return code
    if slot is None:
        def code(f):
            for _ in indices(f):
                body(f)
            return 0
        return code

    def code(f):
        for i in indices(f):
            f[slot] = i
            body(f)
        return 0
    return code


def compile_assert(expr, sc, tail):
    cond, loc = compile(expr.cond, sc), expr.keyword_loc

    def code(f):
        # `assert false` always raises (even with -noassert)
        if not cond(f):
            raise location_exception("Assert_failure", loc)
        return 0
    return code


def compile_lazy(expr, sc, tail):
    """`lazy e`. As in the compiler (Translcore, Typeopt.
    classify_lazy_argument), no thunk is created when `e` needs no
    computation: constants and functions are their own lazy value, and
    identifiers too, unless their value is a float or a lazy value (then
    they are wrapped in a Forward block). The compiler decides this last
    case from the type of the identifier, we do from its value."""
    e = expr.expr
    if type(e) is S.Const:
        v = e.value
        value = Block(FORWARD_TAG, [v]) if type(v) is float else v
        return lambda f: value
    if type(e) is S.Fun or type(e) is S.Construct and e.arg is None:
        return compile(e, sc)
    if type(e) is S.Var:
        var = compile(e, sc)

        def code(f):
            v = var(f)
            if type(v) is float or (type(v) is Block and v.tag in (
                    LAZY_TAG, FORWARD_TAG, FORCING_TAG)):
                return Block(FORWARD_TAG, [v])
            return v
        return code
    fc = FunCode([S.Param("", False, S.PConstruct("()", None))], e, sc)
    return lambda f: Block(LAZY_TAG, [Closure(fc, f)])


# -- Let, match, try ----------------------------------------------------------


def compile_bindings(rec, bindings, sc, loc=None):
    """The bindings of a `let`: returns the code that binds the variables
    (a function of the frame), and the scope where they are bound.

    If a pattern does not match, Match_failure is raised with the location
    `loc` of the `let ... in` expression if it has a single binding, and the
    location of the pattern otherwise (as ocamlc does)."""
    frame = sc.frame
    if rec:
        # The right-hand sides see the variables. Functions are created
        # directly. For other values (e.g. `let rec l = 1 :: l`), as in
        # OCaml, a dummy block is bound first, then updated in place with
        # the contents of the actual value.
        for b in bindings:
            if type(b.pat) is not S.PVar:
                raise OCamlError("unsupported `let rec` pattern")
        slots = []
        for b in bindings:
            slot = frame.alloc()
            sc = sc.bind(b.pat.name, slot)
            slots.append(slot)
        functions = [(slot, FunCode(b.expr.params, b.expr.body, sc))
                     for slot, b in zip(slots, bindings)
                     if type(b.expr) is S.Fun]
        others = [(slot, compile(b.expr, sc))
                  for slot, b in zip(slots, bindings)
                  if type(b.expr) is not S.Fun]

        def code(f):
            for slot, fc in functions:
                f[slot] = Closure(fc, f)
            for slot, _ in others:
                f[slot] = Block(0, [])
            for slot, value_code in others:
                dummy = f[slot]
                value = value_code(f)
                if type(value) is Block:
                    dummy.tag, dummy.fields = value.tag, list(value.fields)
                else:
                    f[slot] = value
        return code, sc
    values = [compile(b.expr, sc) for b in bindings]
    if len(bindings) == 1 and type(bindings[0].pat) is S.PVar:
        slot, value_code = frame.alloc(), values[0]

        def code(f):
            f[slot] = value_code(f)
        return code, sc.bind(bindings[0].pat.name, slot)
    env = env_getter(sc)
    single = loc is not None and len(bindings) == 1
    compiled = []
    inner = sc
    for b, value_code in zip(bindings, values):
        matcher, inner, post = bind_pattern(b.pat, inner)
        compiled.append((value_code, matcher, post,
                         loc if single else b.pat.loc))

    def code(f):
        # (the values don't see the variables: they are compiled in the
        # scope before them)
        e = env(f)
        for value_code, matcher, post, failure_loc in compiled:
            if not matcher(value_code(f), f, e):
                raise match_failure(failure_loc)
            if post is not None:
                post(f, e)
    return code, inner


def compile_let(expr, sc, tail):
    bind, inner = compile_bindings(expr.rec, expr.bindings, sc, expr.loc)
    body = compile(expr.body, inner, tail)

    def code(f):
        bind(f)
        return body(f)
    return code


def compile_cases(cases, sc, tail):
    """The cases of a match: a function of the value and the frame that
    evaluates the first case whose pattern matches (and whose guard is
    true), or returns NO_MATCH."""
    env = env_getter(sc)
    compiled = []
    for c in cases:
        matcher, inner, post = bind_pattern(c.pat, sc)
        compiled.append((matcher, post,
                         None if c.guard is None else compile(c.guard, inner),
                         compile(c.body, inner, tail)))

    def select(value, f):
        e = env(f)
        for matcher, post, guard, body in compiled:
            if matcher(value, f, e):
                if post is not None:
                    post(f, e)
                if guard is None or guard(f):
                    return body(f)
        return NO_MATCH
    return select


NO_MATCH = object()


def compile_match(expr, sc, tail):
    select = compile_cases(expr.cases, sc, tail)
    loc = expr.loc
    scrutinee = expr.scrutinee
    if expr.exn_cases is not None:
        # match ... with exception p -> ...: only exceptions raised by the
        # scrutinee are caught.
        scrutinee_code = compile(scrutinee, sc)
        select_exn = compile_cases(expr.exn_cases, sc, tail)

        def code(f):
            try:
                value = scrutinee_code(f)
            except CAUGHT as e:
                result = select_exn(exception_value(e), f)
                if result is NO_MATCH:
                    raise
                return result
            result = select(value, f)
            if result is NO_MATCH:
                raise match_failure(loc)
            return result
        return code
    if type(scrutinee) is S.Tuple:
        # match (e1, ..., en) with ...: ocamlc evaluates the components
        # left to right (Matching.for_multiple_match; with exception cases,
        # right to left, as tuples)
        items = [compile(e, sc) for e in scrutinee.items]

        def code(f):
            result = select(Block(0, [c(f) for c in items]), f)
            if result is NO_MATCH:
                raise match_failure(loc)
            return result
        return code
    scrutinee_code = compile(scrutinee, sc)

    def code(f):
        result = select(scrutinee_code(f), f)
        if result is NO_MATCH:
            raise match_failure(loc)
        return result
    return code


def compile_try(expr, sc, tail):
    body = compile(expr.body, sc)
    select = compile_cases(expr.cases, sc, tail)

    def code(f):
        try:
            return body(f)
        except CAUGHT as e:
            result = select(exception_value(e), f)
            if result is NO_MATCH:
                raise
            return result
    return code


# -- Modules in expressions ---------------------------------------------------


def compile_let_module(expr, sc, tail):
    mexpr, key = expr.mexpr, MODULE + expr.name
    menv, env = module_env(sc, mexpr), env_getter(sc)
    slot = sc.frame.alloc()
    body = compile(expr.body, sc.with_env(slot), tail)

    def code(f):
        # Exceptions in a `let module` are not qualified by a path.
        module = eval_module_expr(mexpr, menv(f), None)
        f[slot] = Env({key: module}, env(f))
        return body(f)
    return code


def compile_pack(expr, sc, tail):
    mexpr, menv = expr.mexpr, module_env(sc, expr.mexpr)
    return lambda f: eval_module_expr(mexpr, menv(f), None)


def compile_let_open(expr, sc, tail):
    mexpr = expr.mexpr
    menv, env = module_env(sc, mexpr), env_getter(sc)
    slot = sc.frame.alloc()
    body = compile(expr.body, sc.with_env(slot, opened=True), tail)

    def code(f):
        f[slot] = Env(eval_module_expr(mexpr, menv(f), None).vars, env(f))
        return body(f)
    return code


def compile_let_exception(expr, sc, tail):
    decl, env = expr.decl, env_getter(sc)
    slot = sc.frame.alloc()
    body = compile(expr.body, sc.with_env(slot), tail)

    def code(f):
        f[slot] = declare_extension_constructors([decl], env(f), None)
        return body(f)
    return code


COMPILERS = {
    S.Var: compile_var, S.Apply: compile_apply, S.Const: compile_const,
    S.Construct: compile_construct, S.Field: compile_field,
    S.Let: compile_let, S.Match: compile_match, S.If: compile_if,
    S.Sequence: compile_sequence, S.Tuple: compile_tuple,
    S.Fun: compile_fun, S.Record: compile_record,
    S.Variant: compile_variant, S.SetField: compile_set_field,
    S.Object: compile_object,
    S.ExtensionConstructor: compile_extension_constructor,
    S.AtomicLoc: compile_atomic_loc, S.Array: compile_array,
    S.While: compile_while, S.For: compile_for, S.Assert: compile_assert,
    S.Lazy: compile_lazy, S.Try: compile_try,
    S.LetModule: compile_let_module, S.Pack: compile_pack,
    S.LetOpen: compile_let_open, S.LetException: compile_let_exception,
}


# -- Format strings -----------------------------------------------------------
#
# When the expected type of a string literal is a format type, the type
# checker turns it into a format value `Format (fmt, "...")`
# (CamlinternalFormatBasics), where `fmt` is computed by
# CamlinternalFormat.fmt_ebb_of_string. Without types, we do this when a
# string is matched against the constructor Format, which is how the
# functions using formats (Printf.fprintf, (^^), string_of_format...) take
# them apart.

FORMATS = {}        # id of a string -> (the string, its format value)


def string_to_format(s, format_constructor):
    entry = FORMATS.get(id(s))
    if entry is not None:
        return entry[1]
    if prims.fmt_ebb_of_string is None:
        raise OCamlError("format string without CamlinternalFormat")
    # fmt_ebb_of_string ~legacy_behavior:false s (-strict-formats is the
    # default), which returns Fmt_EBB fmt
    ebb = apply(prims.fmt_ebb_of_string, [Block(0, [0]), s],
                ["?legacy_behavior", ""])
    value = Block(format_constructor.tag, [ebb.fields[0], s])
    FORMATS[id(s)] = (s, value)
    return value


# -- Patterns -----------------------------------------------------------------
#
# A pattern is compiled to a matcher: a function of the value, the frame
# where it binds its variables (in slots allocated when compiling), the
# environment (where constructors and fields are looked up) and,
# optionally, the TypeInfo of the type of the value, if known (from the
# declaration of a constructor argument or record field: for a constructor
# pattern without siblings, the constructors of that type are its
# siblings, see disambiguate.py). It returns whether the value matched.


def bind_pattern(pat, sc):
    """Compile a pattern that binds variables in the current frame:
    returns its matcher, the scope where they are bound, and, if it binds
    modules (`(module M)`), the code (`post`, a function of the frame and
    the environment) that puts them in a new environment, after the match
    (else None)."""
    slots, modules = {}, []
    matcher = compile_pattern(pat, PatternScope(sc.frame, slots, modules))
    for name, slot in slots.items():
        sc = sc.bind(name, slot)
    if not modules:
        return matcher, sc, None
    env_slot = sc.frame.alloc()

    def post(f, env):
        f[env_slot] = Env({key: f[slot] for key, slot in modules}, env)
    return matcher, sc.with_env(env_slot), post


class PatternScope:
    """When compiling a pattern: the frame and the slots of its variables
    (the two sides of an or-pattern bind the same ones), and the modules
    it binds, as (key, slot)."""
    __slots__ = ("frame", "slots", "modules")

    def __init__(self, frame, slots, modules):
        self.frame = frame
        self.slots = slots
        self.modules = modules

    def slot(self, name):
        if name not in self.slots:
            self.slots[name] = self.frame.alloc()
        return self.slots[name]


def compile_pattern(pat, ps):
    try:
        compiler = PATTERN_COMPILERS[type(pat)]
    except KeyError:
        raise OCamlError("cannot match pattern %r" % (pat,)) from None
    return compiler(pat, ps)


def pattern_var(pat, ps):
    slot = ps.slot(pat.name)

    def match(value, f, env, t=None):
        f[slot] = value
        return True
    return match


def pattern_any(pat, ps):
    return lambda value, f, env, t=None: True


def pattern_construct(pat, ps):
    name, arg, siblings, annot, where = (pat.name, pat.arg, pat.siblings,
                                         pat.annot, pat.where)
    whole = None if arg is None else compile_pattern(arg, ps)
    # (the sub-patterns that use the declared type of the argument: see
    # the matchers of constructors and records)
    typed_patterns = (S.PConstruct, S.PRecord)
    whole_typed = type(arg) in typed_patterns
    record = arg if type(arg) is S.PRecord else None
    record_fields = None if record is None else record_matchers(record, ps)
    items = [(compile_pattern(p, ps), type(p) in typed_patterns)
             for p in arg.items] if type(arg) is S.PTuple else None
    arg_is_any = type(arg) is S.PAny

    def match(value, f, env, t=None):
        hint = siblings
        if annot is not None:
            hint = annotation_hint(annot, env) or hint
        elif hint is None and t is not None and t.constructors:
            hint = t.constructor_names()
        c = node_constructor(pat, arg, hint, env, where)
        if type(value) is bytearray and c.name == "Format" and \
                c.arity == 2:
            value = string_to_format(value, c)
        if c.unboxed:
            if c.record is not None and record is not None:
                return match_record(record_fields, value, f, env, c.record)
            return whole(value, f, env)
        if c.slot is None:
            if c.arity == 0:
                return type(value) is int and value == c.tag
            if type(value) is not Block or value.tag != c.tag:
                return False
            args = value.fields
        else:
            if c.arity == 0:
                return value is c.slot
            if (type(value) is not Block or value.tag != 0
                    or value.fields[0] is not c.slot):
                return False
            args = value.fields[1:]
        if c.record is not None:
            if record is not None:
                if record_size(c.record) != len(value.fields):
                    raise located_error(OCamlError(
                        "constructor %s: its inline record has %d "
                        "fields, not %d (wrong constructor?)"
                        % (name, record_size(c.record),
                           len(value.fields))), pat.loc)
                return match_record(record_fields, value, f, env, c.record)
            # C r: r is the block itself (or C _)
            return whole(value, f, env)
        if c.arity == 1:
            if whole_typed:
                return whole(args[0], f, env, argument_type(c, 0))
            return whole(args[0], f, env)
        if arg_is_any:                  # C _ for any number of args
            return True
        if items is None or len(items) != c.arity:
            raise OCamlError("constructor %s expects %d arguments"
                             % (name, c.arity))
        for i in range(c.arity):
            item, typed = items[i]
            if not (item(args[i], f, env, argument_type(c, i)) if typed
                    else item(args[i], f, env)):
                return False
        return True
    return match


def pattern_const(pat, ps):
    const = pat.value
    kind = type(const)
    return lambda value, f, env, t=None: \
        type(value) is kind and value == const


def pattern_tuple(pat, ps):
    items = [compile_pattern(p, ps) for p in pat.items]

    def match(value, f, env, t=None):
        for item, v in zip(items, value.fields):
            if not item(v, f, env):
                return False
        return True
    return match


def record_matchers(pat, ps):
    """The fields of a record pattern, with their matchers (and whether
    they take the type of the field)."""
    return [(name, compile_pattern(p, ps), type(p) is S.PConstruct)
            for name, p in pat.fields]


def match_record(fields, value, f, env, record):
    """Match the fields of a record pattern against a block of the given
    RecordType. A constructor there has the type of the field."""
    for name, matcher, typed in fields:
        v = value if record.unboxed else value.fields[record.index(name)]
        if not (matcher(v, f, env, record.field_type(name)) if typed
                else matcher(v, f, env)):
            return False
    return True


def pattern_record(pat, ps):
    fields = record_matchers(pat, ps)
    names = [name for name, _ in pat.fields]
    shorts = [n.rpartition(".")[2] for n in names]

    def match(value, f, env, t=None):
        size = len(value.fields) if type(value) is Block else None
        if size is not None and value.rtype is not None and all(
                n in value.rtype.names for n in shorts):
            return match_record(fields, value, f, env, value.rtype)
        # The type of the value, if known (`C {f = ...}`, from the declared
        # type of the argument of C), e.g. Val_prim {prim_name = ...} in
        # 5.6's typecore.ml, where another record with a prim_name field,
        # and as many fields, is in scope (Typedtree.primitive_description)
        if t is not None and t.record is not None and size is not None \
                and all(n in t.record.names for n in shorts) \
                and (t.record.unboxed or record_size(t.record) == size):
            return match_record(fields, value, f, env, t.record)
        record = record_type(env, names, exact=False, size=size)
        return match_record(fields, value, f, env, record)
    return match


def pattern_alias(pat, ps):
    inner, slot = compile_pattern(pat.pat, ps), ps.slot(pat.name)

    def match(value, f, env, t=None):
        if not inner(value, f, env):
            return False
        f[slot] = value
        return True
    return match


def pattern_or(pat, ps):
    left, right = compile_pattern(pat.left, ps), compile_pattern(pat.right,
                                                                 ps)
    # Both sides bind the same variables (in the same slots), so bindings
    # left over by a failed attempt on the left are overwritten on the
    # right.
    return lambda value, f, env, t=None: \
        left(value, f, env) or right(value, f, env)


def pattern_range(pat, ps):
    low, high = pat.low, pat.high
    return lambda value, f, env, t=None: \
        type(value) is int and low <= value <= high


def pattern_variant(pat, ps):
    h = hash_variant(pat.tag)
    if pat.arg is None:
        return lambda value, f, env, t=None: \
            type(value) is int and value == h
    arg = compile_pattern(pat.arg, ps)
    return lambda value, f, env, t=None: (
        type(value) is Block and value.fields[0] == h
        and arg(value.fields[1], f, env))


def pattern_array(pat, ps):
    items = [compile_pattern(p, ps) for p in pat.items]
    n = len(items)

    def match(value, f, env, t=None):
        if type(value) is not Block or \
                value.tag not in (0, DOUBLE_ARRAY_TAG) or \
                len(value.fields) != n:
            return False
        for item, v in zip(items, value.fields):
            if not item(v, f, env):
                return False
        return True
    return match


def pattern_lazy(pat, ps):
    inner = compile_pattern(pat.pat, ps)
    return lambda value, f, env, t=None: \
        inner(lazy_force(value), f, env)


def pattern_local_open(pat, ps):
    mexpr, inner = pat.mexpr, compile_pattern(pat.pat, ps)

    def match(value, f, env, t=None):
        module = eval_module_expr(mexpr, env, None)
        return inner(value, f, Env(module.vars, env))
    return match


def pattern_type(pat, ps):
    path = ".".join(pat.names)

    def match(value, f, env, t=None):
        typ = env.lookup_in(TYPE, path)
        if typ is None:
            raise OCamlError("#%s: not a polymorphic variant type" % path)
        tag = value if type(value) is int else value.fields[0]
        return tag in typ.all_tags()
    return match


def pattern_unpack(pat, ps):
    if pat.name is None:
        return pattern_any(pat, ps)
    slot = ps.frame.alloc()
    ps.modules.append((MODULE + pat.name, slot))

    def match(value, f, env, t=None):
        f[slot] = value
        return True
    return match


PATTERN_COMPILERS = {
    S.PVar: pattern_var, S.PAny: pattern_any,
    S.PConstruct: pattern_construct, S.PConst: pattern_const,
    S.PTuple: pattern_tuple, S.PRecord: pattern_record,
    S.PAlias: pattern_alias, S.POr: pattern_or, S.PRange: pattern_range,
    S.PVariant: pattern_variant, S.PArray: pattern_array,
    S.PLazy: pattern_lazy, S.PLocalOpen: pattern_local_open,
    S.PType: pattern_type, S.PUnpack: pattern_unpack,
}
