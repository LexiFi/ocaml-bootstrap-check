"""Expressions and patterns compiled to Python closures.

`compile(expr, tail)` turns an expression into a Python function of an
environment (eval.Env) that returns its value: the syntax tree is examined
once, not each time the expression is evaluated. Patterns are compiled the
same way (`compile_pattern`) into matchers.

Tail calls: OCaml programs loop with tail calls, which must not use up the
Python stack. An application in tail position (`tail`: the body of a
function, and the branches, bodies and second parts of what is in tail
position) does not call the function: it returns a TailCall (the compiled
body of the function and its environment), and whatever runs the body of a
function (`run`) loops until it gets a value.

Evaluation order follows ocamlc, as in the rest of the evaluator: the
arguments of an application, and the components of tuples and
constructors, right to left (then the function, for applications); `let ...
and ...` left to right; the components of a tuple that is matched (without
exception cases) left to right.
"""

from . import prims
from . import syntax as S
from . import eval as E
from .eval import (MODULE, TYPE, Env, ALL_FIELDS, ELIMINATED,
                   annotation_hint, argument_type, assign,
                   declare_extension_constructors, eval_module_expr,
                   exception_value, is_static, location_value,
                   located_error, match_failure, node_constructor,
                   record_size, some, static_record, string_to_format)
from .values import (DOUBLE_ARRAY_TAG, FORCING_TAG, FORWARD_TAG, LAZY_TAG,
                     MISSING, OBJECT_TAG, Block, Closure, LocPrim,
                     OCamlError, OCamlException, Prim, fresh_oo_id,
                     hash_variant, location_exception, make_array)

CAUGHT = (OCamlException, RecursionError)   # see eval.exception_value


class TailCall:
    """A call in tail position, to be made by `run`: evaluate `code` in
    `env`."""
    __slots__ = ("code", "env")

    def __init__(self, code, env):
        self.code = code
        self.env = env


def run(code, env):
    """Evaluate compiled code that may end with tail calls (the body of a
    function)."""
    result = code(env)
    while type(result) is TailCall:
        result = result.code(result.env)
    return result


# -- Entry points ---------------------------------------------------------

COMPILED = {}       # id of an expression -> (it, its code)


def code_of(expr):
    """The code of an expression (not in tail position), compiled once."""
    entry = COMPILED.get(id(expr))
    if entry is None or entry[0] is not expr:
        entry = COMPILED[id(expr)] = (expr, compile(expr, False))
    return entry[1]


def eval_expr(expr, env):
    """The value of the expression `expr` in the environment `env`."""
    return code_of(expr)(env)


def eval_let(rec, bindings, env, loc=None):
    """Evaluate the bindings of a `let` (e.g. an item of a structure);
    return the extended environment."""
    key = id(bindings)
    entry = COMPILED.get(key)
    if entry is None or entry[0] is not bindings:
        entry = COMPILED[key] = (bindings,
                                 compile_bindings(rec, bindings, loc))
    return entry[1](env)


def compile(expr, tail=False):
    """The code of an expression: a function of the environment."""
    try:
        compiler = COMPILERS[type(expr)]
    except KeyError:
        raise OCamlError("cannot evaluate %r" % (expr,)) from None
    return compiler(expr, tail)


# -- Functions --------------------------------------------------------------

class FunCode:
    """A function, compiled: its parameters (syntax.Param), whether some
    are labelled, the code of its body (in tail position), and how to bind
    its parameters: `names` if they are all variables without default
    value, else `binders`, (code of the default value or None, matcher,
    pattern) for each."""
    __slots__ = ("params", "labelled", "body", "names", "binders")

    def __init__(self, params, body):
        self.params = params
        self.labelled = any(p.label for p in params)
        self.body = compile(body, True)
        if all(type(p.pat) is S.PVar and p.default is None for p in params):
            self.names = [p.pat.name for p in params]
            self.binders = None
        else:
            self.names = None
            self.binders = [(None if p.default is None
                             else compile(p.default),
                             compile_pattern(p.pat), p.pat)
                            for p in params]


def bind_params(fc, closure_env, values):
    """The environment in which to evaluate the body of the function `fc`
    (closed in `closure_env`), with its parameters bound to `values` (one
    per parameter). Default values of optional parameters are computed
    here, in order, in the environment of the previous parameters."""
    names = fc.names
    if names is not None:
        if len(names) == 1:
            return Env({names[0]: values[0]}, closure_env)
        return Env(dict(zip(names, values)), closure_env)
    vars = {}
    env = Env(vars, closure_env)
    for (default, matcher, pat), value in zip(fc.binders, values):
        if default is not None:
            value = default(env) if value == 0 else value.fields[0]
        if not matcher(value, vars, env):
            raise match_failure(pat.loc)
    return env


def saturate(f, values, labels, assignment=None, exprs=None):
    """Give arguments to the closure `f`. If all its parameters then have an
    argument, returns the environment and the code of the body to
    evaluate, and the arguments left over for the result (values, labels);
    otherwise returns (None, partially applied closure, [], None).
    `assignment` is the result of `assign` for these arguments if already
    known; `exprs`, the expressions of the arguments, if known (see
    eval.some)."""
    fc = f.code
    params = fc.params
    n = len(params)
    if f.filled is None and labels is None and not fc.labelled:
        # Fast path: no labels
        if len(values) < n:
            filled = values + [MISSING] * (n - len(values))
            return None, Closure(fc, f.env, filled), [], None
        return (bind_params(fc, f.env, values[:n]), fc.body, values[n:],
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
        return None, Closure(fc, f.env, filled, rest), [], None
    rest_labels = [label for label, _ in rest]
    rest_values = [v for _, v in rest]
    if all(label == "" for label in rest_labels):
        rest_labels = None
    return bind_params(fc, f.env, filled), fc.body, rest_values, rest_labels


def call(f, values, labels, assignment, exprs, tail):
    """Apply the function value `f` to the values of the arguments of an
    application (see saturate for `assignment` and `exprs`). All calls but
    the last are made here; the last one is a tail call if `tail`."""
    env = None
    while type(f) is Closure:
        fc = f.code
        if labels is None and f.filled is None and not fc.labelled and \
                len(values) == len(fc.params):
            # Fast path: exactly its arguments, no labels
            env, body = bind_params(fc, f.env, values), fc.body
            values = []
            break
        env, body, values, labels = saturate(f, values, labels, assignment,
                                             exprs)
        assignment = exprs = None
        if env is None:
            return body                 # partial application
        if not values:
            break
        f = run(body, env)
        env = None
    if env is not None:
        return TailCall(body, env) if tail else run(body, env)
    if values:
        return apply(f, values, labels)
    return f


def apply(f, values, labels=None):
    """Apply the function value `f` to a list of values (with their labels,
    see Apply in syntax.py)."""
    while True:
        if type(f) is Closure:
            fc = f.code
            if labels is None and f.filled is None and not fc.labelled and \
                    len(values) == len(fc.params):
                return run(fc.body, bind_params(fc, f.env, values))
            env, body, values, labels = saturate(f, values, labels)
            if env is None:
                return body                 # partial application
            result = run(body, env)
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


def compile_fun(expr, tail):
    fc = FunCode(expr.params, expr.body)
    return lambda env: Closure(fc, env)


def function(params, body, env):
    """A closure (for eval.make_external)."""
    return Closure(FunCode(params, body), env)


# -- Applications -------------------------------------------------------

LAZY_OPERATORS = ("%sequand", "%sequor")


def compile_apply(expr, tail):
    func, args, labels = expr.func, expr.args, expr.labels
    func_code = compile(func)
    codes = [compile(a) for a in args]
    is_var = type(func) is S.Var
    trace = E.RECENT_CALLS is not None and is_var

    if labels is not None:
        def code(env, expr=expr):
            if trace:
                E.RECENT_CALLS.append((func, env))
            f, values, assignment = labelled_args(func_code, is_var, codes,
                                                  labels, env)
            return call(f, values, labels, assignment, args, tail)
        return code

    def general(env, values, f):
        # (after the evaluation of the arguments and of the function)
        if type(f) is Prim and not f.args and len(values) == f.arity:
            return f.fn(*values)
        if type(f) is Closure:
            fc = f.code
            if f.filled is None and not fc.labelled and \
                    len(values) == len(fc.params):
                env = bind_params(fc, f.env, values)
                return TailCall(fc.body, env) if tail else run(fc.body, env)
        return call(f, values, None, None, None, tail)

    if is_var and len(args) == 2 and func.name in E.SPECIAL_NAMES:
        # e1 && e2 and e1 || e2 (if && and || are the primitives): the
        # second operand is in tail position, and only evaluated if needed.
        # x |> f and f @@ x: ocamlc compiles them as f x, x first.
        a0, a1 = codes
        a1_tail = compile(args[1], tail)
        revapply = {"|>": "%revapply", "@@": "%apply"}.get(func.name)

        def code(env, expr=expr):
            if trace:
                E.RECENT_CALLS.append((func, env))
            f = func_code(env)
            if type(f) is Prim and not f.args:
                if f.name in LAZY_OPERATORS:
                    is_and = f.name == "%sequand"
                    if bool(a0(env)) != is_and:
                        return 1 - is_and
                    return a1_tail(env)
                if revapply is not None and f.name == revapply:
                    if revapply == "%revapply":
                        values = [a0(env)]
                        g = a1(env)
                    else:
                        values = [a1(env)]
                        g = a0(env)
                    return general(env, values, g)
            second = a1(env)
            values = [a0(env), second]
            return general(env, values, func_code(env))
        return code

    if len(codes) == 1:
        a0, = codes

        def code(env, expr=expr):
            if trace:
                E.RECENT_CALLS.append((func, env))
            values = [a0(env)]
            f = func_code(env)
            if type(f) is Closure:
                fc = f.code
                if f.filled is None and not fc.labelled and \
                        len(fc.params) == 1:
                    names = fc.names
                    if names is not None:
                        env = Env({names[0]: values[0]}, f.env)
                    else:
                        env = bind_params(fc, f.env, values)
                    return TailCall(fc.body, env) if tail \
                        else run(fc.body, env)
            elif type(f) is Prim and not f.args and f.arity == 1:
                return f.fn(values[0])
            return call(f, values, None, None, None, tail)
        return code

    if len(codes) == 2:
        a0, a1 = codes

        def code(env, expr=expr):
            if trace:
                E.RECENT_CALLS.append((func, env))
            second = a1(env)
            values = [a0(env), second]
            return general(env, values, func_code(env))
        return code

    reversed_codes = list(enumerate(codes))[::-1]

    def code(env, expr=expr):
        if trace:
            E.RECENT_CALLS.append((func, env))
        values = [None] * len(codes)
        for i, c in reversed_codes:
            values[i] = c(env)
        return general(env, values, func_code(env))
    return code


def labelled_args(func_code, is_var, codes, labels, env):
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
        f = func_code(env)
        if type(f) is Closure:
            assignment, leftover = assign(f.code.params, f.filled, labels)
            matched = [assignment[i] for i in sorted(assignment)
                       if assignment[i] is not ELIMINATED]
            for j in list(reversed(leftover)) + list(reversed(matched)):
                values[j] = codes[j](env)
            return f, values, assignment
        for j in range(len(codes) - 1, -1, -1):
            values[j] = codes[j](env)
        return f, values, None
    for j in range(len(codes) - 1, -1, -1):
        values[j] = codes[j](env)
    return func_code(env), values, None


# -- Variables and constants ------------------------------------------------

def compile_var(expr, tail):
    name, loc = expr.name, expr.loc
    if expr.path is None:
        def code(env):
            v = env.lookup(name)
            if type(v) is LocPrim:
                return location_value(v.kind, loc)
            return v
        return code
    path = expr.path

    def code(env):
        v = E.lookup_component(env.module_path(path), "", name)
        if type(v) is LocPrim:
            return location_value(v.kind, loc)
        return v
    return code


def compile_const(expr, tail):
    value = expr.value
    return lambda env: value


# -- Constructors, tuples, records --------------------------------------------

def compile_construct(expr, tail):
    """The code of a constructor (applied or not). It takes the type of
    the expected value (a TypeInfo), if known from the context: see
    hinted."""
    arg, annot, where = expr.arg, expr.annot, expr.where
    build = construct_builder(expr) if arg is not None else None
    # (for an unboxed constructor: rare)
    arg_code = None if arg is None else deferred(arg, tail)

    def code(env, t=None):
        hint = t if annot is None else annotation_hint(annot, env)
        c = node_constructor(expr, arg, hint, env, where)
        if arg is None:
            return construct_constant(c, expr)
        if c.unboxed and c.record is None:
            return arg_code(env)            # the value is the argument
        shared = expr.shared
        if shared:
            return shared
        value = build(c, env)
        if shared is None:
            expr.shared = value if c.slot is None and not c.unboxed and (
                static_record(arg, c.record, value)
                if c.record is not None else
                is_static(arg, value.fields[0]) if c.arity == 1 else
                all(is_static(e, v)
                    for e, v in zip(arg.items, value.fields))) else False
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


def deferred(e, tail=False):
    """The code of e, compiled when first used (for code that is seldom
    needed: compiling it each time would make compilation exponential in
    the nesting of constructors)."""
    compiled = []

    def code(env, *args):
        if not compiled:
            compiled.append(compile(e, tail))
        return compiled[0](env, *args)
    return code


def hinted(e):
    """For an expression whose expected type may be known (an argument of
    a constructor, a field of a record): its code, and whether it takes
    that type (a TypeInfo or None) as second argument. A constructor there
    has that type (type-directed disambiguation)."""
    return compile(e), type(e) is S.Construct and e.annot is None


def construct_builder(expr):
    """For a constructor with an argument: a function of the constructor
    (once resolved) and of the environment that builds its value."""
    arg = expr.arg
    if type(arg) is S.Record:
        record_code = record_builder(arg)
    else:
        record_code = None
    if type(arg) in (S.Tuple, S.Record):
        # the components are compiled; the whole is seldom needed
        whole, whole_typed = deferred(arg), False
    else:
        whole, whole_typed = hinted(arg)
    items = [hinted(e) for e in arg.items] if type(arg) is S.Tuple else None

    def build(c, env):
        if c.arity == 0:
            return c.tag if c.slot is None else c.slot
        if c.unboxed and c.record is None:
            return whole(env)
        if c.record is not None:
            if record_code is None:
                raise OCamlError("constructor %s expects a record" % c.name)
            block = record_code(env, c.record, c.tag)
            if c.slot is not None:
                block.fields[0] = c.slot
            return block
        if c.arity == 1:
            args = [whole(env, argument_type(c, 0)) if whole_typed
                    else whole(env)]
        elif items is None or len(items) != c.arity:
            raise OCamlError("constructor %s expects %d arguments"
                             % (c.name, c.arity))
        else:
            args = [None] * c.arity
            for i in range(c.arity - 1, -1, -1):
                item, typed = items[i]
                args[i] = item(env, argument_type(c, i)) if typed \
                    else item(env)
        if c.slot is not None:
            return Block(0, [c.slot] + args)
        return Block(c.tag, args)
    return build


def compile_tuple(expr, tail):
    items = expr.items
    codes = [compile(e) for e in items]
    reversed_codes = list(enumerate(codes))[::-1]
    n = len(codes)

    def code(env):
        shared = expr.shared
        if shared:
            return shared
        values = [None] * n
        for i, c in reversed_codes:
            values[i] = c(env)
        block = Block(0, values)
        if shared is None:
            expr.shared = block if all(
                is_static(e, v) for e, v in zip(items, values)) else False
        return block
    return code


def record_builder(rexpr):
    """`{ f1 = e1; ... }` or `{ base with f1 = e1; ... }`: a function of
    the environment, the RecordType, the tag of the block and the value of
    the base (if already evaluated) that builds the record.

    As in ocamlc, the base is evaluated first, then the fields in reverse
    order of the type definition (whatever their order in the source)."""
    fields = [(name,) + hinted(e) for name, e in rexpr.fields]
    base_code = None if rexpr.base is None else compile(rexpr.base)
    orders = {}     # RecordType -> the fields in the order of evaluation

    def build(env, record, tag, base=None):
        if base_code is not None and base is None:
            base = base_code(env)
        if record.unboxed:
            # a single field: the record is its value
            name, field, typed = fields[0]
            return field(env, record.field_type(name)) if typed \
                else field(env)
        order = orders.get(record)
        if order is None:
            order = orders[record] = sorted(
                ((record.index(name), name, field, typed)
                 for name, field, typed in fields),
                key=lambda x: x[0], reverse=True)
        if base_code is None:
            if len(fields) != len(record.names):
                raise OCamlError("some record fields are undefined")
            values = [None] * (record.offset + len(record.names))
        else:
            values = list(base.fields)
        for i, name, field, typed in order:
            values[i] = field(env, record.field_type(name)) if typed \
                else field(env)
        if record.float and tag == 0:
            tag = DOUBLE_ARRAY_TAG
        block = Block(tag, values)
        block.rtype = record
        return block
    return build


def compile_record(expr, tail):
    build = record_builder(expr)
    names = [name for name, _ in expr.fields]
    if expr.base is None:
        def code(env):
            shared = expr.shared
            if shared:
                return shared
            record = env.record_type(names, True)
            value = build(env, record, 0)
            if shared is None:
                expr.shared = value if static_record(expr, record, value) \
                    else False
            return value
        return code
    base_code = compile(expr.base)
    shorts = [n.rpartition(".")[2] for n in names]

    def code(env):
        # { base with ... }: the base is evaluated first; its record type
        # is that of the result
        b = base_code(env)
        if type(b) is Block and b.rtype is not None and all(
                n in b.rtype.names for n in shorts):
            record = b.rtype
        else:
            record = env.record_type(
                names, False, len(b.fields) if type(b) is Block else None)
        return build(env, record, 0, b)
    return code


def compile_variant(expr, tail):
    h = hash_variant(expr.tag)
    arg = expr.arg
    if arg is None:
        return lambda env: h
    arg_code = compile(arg)

    def code(env):
        shared = expr.shared
        if shared:
            return shared
        v = arg_code(env)
        block = Block(0, [h, v])
        if shared is None:
            expr.shared = block if is_static(arg, v) else False
        return block
    return code


def compile_field(expr, tail):
    record_code, name, where = compile(expr.expr), expr.name, expr.where
    short = name.rpartition(".")[2]

    def code(env):
        r = record_code(env)
        if type(r) is Block:
            rtype = r.rtype
            if rtype is not None and short in rtype.names:
                return r.fields[rtype.index(short)]
        field = env.field(name, len(r.fields) if type(r) is Block else None)
        if field.record.unboxed:
            return r
        if field.index >= len(r.fields):
            candidates = ALL_FIELDS.get(short, [])
            raise located_error(OCamlError(
                "field %s: no record type with this field has %d fields "
                "(candidates: %s)" % (name, len(r.fields), ", ".join(
                    "{%s}" % "; ".join(x.record.names)
                    for x in candidates))), where)
        return r.fields[field.index]
    return code


def compile_set_field(expr, tail):
    record_code, value_code = compile(expr.expr), compile(expr.value)
    name = expr.name
    short = name.rpartition(".")[2]

    def code(env):
        v = value_code(env)
        r = record_code(env)
        if r.rtype is not None and short in r.rtype.names:
            r.fields[r.rtype.index(short)] = v
        else:
            r.fields[env.field(name, len(r.fields)).index] = v
        return 0
    return code


def compile_array(expr, tail):
    codes = [compile(e) for e in expr.items]
    reversed_codes = list(enumerate(codes))[::-1]

    def code(env):
        values = [None] * len(codes)
        for i, c in reversed_codes:
            values[i] = c(env)
        return make_array(values)
    return code


def compile_object(expr, tail):
    codes = [compile(e) for e in expr.vals]

    def code(env):
        # As built by CamlinternalOO: [methods; id; variables...]
        # (there are no methods)
        values = [c(env) for c in codes]
        return Block(OBJECT_TAG, [0, fresh_oo_id()] + values)
    return code


def compile_extension_constructor(expr, tail):
    name = expr.name
    return lambda env: env.constructor(name).slot


def compile_atomic_loc(expr, tail):
    record_code, name = compile(expr.expr), expr.field
    return lambda env: Block(0, [record_code(env), env.field(name).index])


# -- Control ------------------------------------------------------------------

def compile_if(expr, tail):
    cond = compile(expr.cond)
    then_ = compile(expr.then_, tail)
    if expr.else_ is None:
        return lambda env: then_(env) if cond(env) else 0
    else_ = compile(expr.else_, tail)
    return lambda env: then_(env) if cond(env) else else_(env)


def compile_sequence(expr, tail):
    first, second = compile(expr.first), compile(expr.second, tail)

    def code(env):
        first(env)
        return second(env)
    return code


def compile_while(expr, tail):
    cond, body = compile(expr.cond), compile(expr.body)

    def code(env):
        while cond(env):
            body(env)
        return 0
    return code


def compile_for(expr, tail):
    start_code, stop_code = compile(expr.start), compile(expr.stop)
    body, var, upward = compile(expr.body), expr.var, expr.upward

    def code(env):
        # the bounds are evaluated left to right (as in ocamlc)
        start = start_code(env)
        stop = stop_code(env)
        indices = (range(start, stop + 1) if upward
                   else range(start, stop - 1, -1))
        for i in indices:
            body(Env({var: i}, env) if var else env)
        return 0
    return code


def compile_assert(expr, tail):
    cond, loc = compile(expr.cond), expr.keyword_loc

    def code(env):
        # `assert false` always raises (even with -noassert)
        if not cond(env):
            raise location_exception("Assert_failure", loc)
        return 0
    return code


def compile_lazy(expr, tail):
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
        return lambda env: value
    if type(e) is S.Fun or type(e) is S.Construct and e.arg is None:
        return compile(e)
    if type(e) is S.Var:
        var = compile(e)

        def code(env):
            v = var(env)
            if type(v) is float or (type(v) is Block and v.tag in (
                    LAZY_TAG, FORWARD_TAG, FORCING_TAG)):
                return Block(FORWARD_TAG, [v])
            return v
        return code
    fc = FunCode([S.Param("", False, S.PConstruct("()", None))], e)
    return lambda env: Block(LAZY_TAG, [Closure(fc, env)])


# -- Let, match, try ------------------------------------------------------------

def compile_bindings(rec, bindings, loc=None):
    """The bindings of a `let`: a function of the environment that returns
    the extended environment.

    If a pattern does not match, Match_failure is raised with the location
    `loc` of the `let ... in` expression if it has a single binding, and the
    location of the pattern otherwise (as ocamlc does)."""
    if rec:
        # The right-hand sides see the new environment. Functions are
        # created directly. For other values (e.g. `let rec l = 1 :: l`),
        # as in OCaml, a dummy block is bound first, then updated in place
        # with the contents of the actual value.
        for b in bindings:
            if type(b.pat) is not S.PVar:
                raise OCamlError("unsupported `let rec` pattern")
        functions = [(b.pat.name, FunCode(b.expr.params, b.expr.body))
                     for b in bindings if type(b.expr) is S.Fun]
        others = [(b.pat.name, compile(b.expr))
                  for b in bindings if type(b.expr) is not S.Fun]

        def code(env):
            vars = {}
            new_env = Env(vars, env)
            for name, fc in functions:
                vars[name] = Closure(fc, new_env)
            for name, _ in others:
                vars[name] = Block(0, [])
            for name, value_code in others:
                dummy = vars[name]
                value = value_code(new_env)
                if type(value) is Block:
                    dummy.tag, dummy.fields = value.tag, list(value.fields)
                else:
                    vars[name] = value
            return new_env
        return code
    if len(bindings) == 1 and type(bindings[0].pat) is S.PVar:
        name, value_code = bindings[0].pat.name, compile(bindings[0].expr)
        return lambda env: Env({name: value_code(env)}, env)
    single = loc is not None and len(bindings) == 1
    compiled = [(compile(b.expr), compile_pattern(b.pat),
                 loc if single else b.pat.loc) for b in bindings]

    def code(env):
        vars = {}
        for value_code, matcher, failure_loc in compiled:
            if not matcher(value_code(env), vars, env):
                raise match_failure(failure_loc)
        return Env(vars, env)
    return code


def compile_let(expr, tail):
    bind = compile_bindings(expr.rec, expr.bindings, expr.loc)
    body = compile(expr.body, tail)
    return lambda env: body(bind(env))


def compile_cases(cases, tail):
    """The cases of a match: a function of the value and the environment
    that evaluates the first case whose pattern matches (and whose guard is
    true), or returns NO_MATCH."""
    compiled = [(compile_pattern(c.pat),
                 None if c.guard is None else compile(c.guard),
                 compile(c.body, tail)) for c in cases]

    def select(value, env):
        for matcher, guard, body in compiled:
            vars = {}
            if matcher(value, vars, env):
                case_env = Env(vars, env)
                if guard is None or guard(case_env):
                    return body(case_env)
        return NO_MATCH
    return select


NO_MATCH = object()


def compile_match(expr, tail):
    select = compile_cases(expr.cases, tail)
    loc = expr.loc
    scrutinee = expr.scrutinee
    if expr.exn_cases is not None:
        # match ... with exception p -> ...: only exceptions raised by the
        # scrutinee are caught.
        scrutinee_code = compile(scrutinee)
        select_exn = compile_cases(expr.exn_cases, tail)

        def code(env):
            try:
                value = scrutinee_code(env)
            except CAUGHT as e:
                result = select_exn(exception_value(e), env)
                if result is NO_MATCH:
                    raise
                return result
            result = select(value, env)
            if result is NO_MATCH:
                raise match_failure(loc)
            return result
        return code
    if type(scrutinee) is S.Tuple:
        # match (e1, ..., en) with ...: ocamlc evaluates the components
        # left to right (Matching.for_multiple_match; with exception cases,
        # right to left, as tuples)
        items = [compile(e) for e in scrutinee.items]

        def code(env):
            result = select(Block(0, [c(env) for c in items]), env)
            if result is NO_MATCH:
                raise match_failure(loc)
            return result
        return code
    scrutinee_code = compile(scrutinee)

    def code(env):
        result = select(scrutinee_code(env), env)
        if result is NO_MATCH:
            raise match_failure(loc)
        return result
    return code


def compile_try(expr, tail):
    body = compile(expr.body)
    select = compile_cases(expr.cases, tail)

    def code(env):
        try:
            return body(env)
        except CAUGHT as e:
            result = select(exception_value(e), env)
            if result is NO_MATCH:
                raise
            return result
    return code


# -- Modules in expressions ---------------------------------------------------

def compile_let_module(expr, tail):
    mexpr, key, body = expr.mexpr, MODULE + expr.name, compile(expr.body,
                                                                tail)

    def code(env):
        # Exceptions in a `let module` are not qualified by a path.
        module = eval_module_expr(mexpr, env, None)
        return body(Env({key: module}, env))
    return code


def compile_pack(expr, tail):
    mexpr = expr.mexpr
    return lambda env: eval_module_expr(mexpr, env, None)


def compile_let_open(expr, tail):
    mexpr, body = expr.mexpr, compile(expr.body, tail)
    return lambda env: body(Env(eval_module_expr(mexpr, env, None).vars,
                                env))


def compile_let_exception(expr, tail):
    decl, body = expr.decl, compile(expr.body, tail)
    return lambda env: body(declare_extension_constructors([decl], env,
                                                           None))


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


# -- Patterns -----------------------------------------------------------------
#
# A pattern is compiled to a matcher: a function of the value, the dict
# where it adds the variables it binds, the environment (where constructors
# and fields are looked up) and, optionally, the TypeInfo of the type of the
# value, if known (from the declaration of a constructor argument or record
# field: for a constructor pattern without siblings, the constructors of
# that type are its siblings, see Env.constructor). It returns whether the
# value matched.

def compile_pattern(pat):
    try:
        compiler = PATTERN_COMPILERS[type(pat)]
    except KeyError:
        raise OCamlError("cannot match pattern %r" % (pat,)) from None
    return compiler(pat)


def pattern_var(pat):
    name = pat.name

    def match(value, vars, env, t=None):
        vars[name] = value
        return True
    return match


def pattern_any(pat):
    return lambda value, vars, env, t=None: True


def pattern_construct(pat):
    name, arg, siblings, annot, where = (pat.name, pat.arg, pat.siblings,
                                         pat.annot, pat.where)
    whole = None if arg is None else compile_pattern(arg)
    whole_typed = type(arg) is S.PConstruct     # (see pattern_construct)
    record = arg if type(arg) is S.PRecord else None
    record_fields = None if record is None else record_matchers(record)
    items = [(compile_pattern(p), type(p) is S.PConstruct)
             for p in arg.items] if type(arg) is S.PTuple else None
    arg_is_any = type(arg) is S.PAny

    def match(value, vars, env, t=None):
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
                return match_record(record_fields, value, vars, env,
                                    c.record)
            return whole(value, vars, env)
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
                return match_record(record_fields, value, vars, env,
                                    c.record)
            # C r: r is the block itself (or C _)
            return whole(value, vars, env)
        if c.arity == 1:
            if whole_typed:
                return whole(args[0], vars, env, argument_type(c, 0))
            return whole(args[0], vars, env)
        if arg_is_any:                  # C _ for any number of args
            return True
        if items is None or len(items) != c.arity:
            raise OCamlError("constructor %s expects %d arguments"
                             % (name, c.arity))
        for i in range(c.arity):
            item, typed = items[i]
            if not (item(args[i], vars, env, argument_type(c, i)) if typed
                    else item(args[i], vars, env)):
                return False
        return True
    return match


def pattern_const(pat):
    const = pat.value
    kind = type(const)
    return lambda value, vars, env, t=None: \
        type(value) is kind and value == const


def pattern_tuple(pat):
    items = [compile_pattern(p) for p in pat.items]

    def match(value, vars, env, t=None):
        for item, v in zip(items, value.fields):
            if not item(v, vars, env):
                return False
        return True
    return match


def record_matchers(pat):
    """The fields of a record pattern, with their matchers (and whether
    they take the type of the field, see pattern_construct)."""
    return [(name, compile_pattern(p), type(p) is S.PConstruct)
            for name, p in pat.fields]


def match_record(fields, value, vars, env, record):
    """Match the fields of a record pattern against a block of the given
    RecordType. A constructor there has the type of the field."""
    for name, matcher, typed in fields:
        v = value if record.unboxed else value.fields[record.index(name)]
        if not (matcher(v, vars, env, record.field_type(name)) if typed
                else matcher(v, vars, env)):
            return False
    return True


def pattern_record(pat):
    fields = record_matchers(pat)
    names = [name for name, _ in pat.fields]
    shorts = [n.rpartition(".")[2] for n in names]

    def match(value, vars, env, t=None):
        size = len(value.fields) if type(value) is Block else None
        if size is not None and value.rtype is not None and all(
                n in value.rtype.names for n in shorts):
            return match_record(fields, value, vars, env, value.rtype)
        record = env.record_type(names, exact=False, size=size)
        if size is not None and not record.unboxed and \
                record_size(record) != size:
            raise located_error(OCamlError(
                "record pattern {%s}: no record type of size %d"
                % ("; ".join(names), size)), pat.loc)
        return match_record(fields, value, vars, env, record)
    return match


def pattern_alias(pat):
    inner, name = compile_pattern(pat.pat), pat.name

    def match(value, vars, env, t=None):
        if not inner(value, vars, env):
            return False
        vars[name] = value
        return True
    return match


def pattern_or(pat):
    left, right = compile_pattern(pat.left), compile_pattern(pat.right)
    # Both sides bind the same variables, so bindings left over by a
    # failed attempt on the left are overwritten on the right.
    return lambda value, vars, env, t=None: \
        left(value, vars, env) or right(value, vars, env)


def pattern_range(pat):
    low, high = pat.low, pat.high
    return lambda value, vars, env, t=None: \
        type(value) is int and low <= value <= high


def pattern_variant(pat):
    h = hash_variant(pat.tag)
    if pat.arg is None:
        return lambda value, vars, env, t=None: \
            type(value) is int and value == h
    arg = compile_pattern(pat.arg)
    return lambda value, vars, env, t=None: (
        type(value) is Block and value.fields[0] == h
        and arg(value.fields[1], vars, env))


def pattern_array(pat):
    items = [compile_pattern(p) for p in pat.items]
    n = len(items)

    def match(value, vars, env, t=None):
        if type(value) is not Block or \
                value.tag not in (0, DOUBLE_ARRAY_TAG) or \
                len(value.fields) != n:
            return False
        for item, v in zip(items, value.fields):
            if not item(v, vars, env):
                return False
        return True
    return match


def pattern_lazy(pat):
    inner = compile_pattern(pat.pat)
    return lambda value, vars, env, t=None: \
        inner(prims.lazy_force(value), vars, env)


def pattern_local_open(pat):
    mexpr, inner = pat.mexpr, compile_pattern(pat.pat)

    def match(value, vars, env, t=None):
        module = eval_module_expr(mexpr, env, None)
        return inner(value, vars, Env(module.vars, env))
    return match


def pattern_type(pat):
    path = ".".join(pat.names)

    def match(value, vars, env, t=None):
        typ = env.lookup_in(TYPE, path)
        if typ is None:
            raise OCamlError("#%s: not a polymorphic variant type" % path)
        tag = value if type(value) is int else value.fields[0]
        return tag in typ.all_tags()
    return match


def pattern_unpack(pat):
    if pat.name is None:
        return pattern_any(pat)
    key = MODULE + pat.name

    def match(value, vars, env, t=None):
        vars[key] = value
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
