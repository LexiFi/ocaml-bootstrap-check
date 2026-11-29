"""The evaluator.

`eval_expr` is a loop rather than a plain recursive function: expressions in
tail position (branches of `if`, body of `let`, second part of `;`, and
calls in tail position) are evaluated by going around the loop instead of
by a recursive call. OCaml programs rely heavily on tail calls for loops, so
without this a long loop would exhaust the Python stack.

Evaluation order follows ocamlc: the arguments of an application, and the
components of tuples and constructor arguments, are evaluated right to left
(then the function, for applications); `let ... and ...` bindings left to
right.
"""

from . import prims
from . import syntax as S
from .values import Block, Closure, OCamlError, Prim, hash_variant

# Namespaces other than values are distinguished by a prefix of the key
# in environments. (Prefixes contain a space, so they can't clash with
# identifiers.)
CONSTRUCTOR = "constructor "
FIELD = "field "


class Env:
    """An environment: a chain of frames, each mapping names to values (or
    to descriptions of constructors and fields)."""
    __slots__ = ("vars", "parent")

    def __init__(self, vars, parent):
        self.vars = vars
        self.parent = parent

    def lookup(self, name):
        """The value of the value identifier `name`."""
        env = self
        while env is not None:
            vars = env.vars
            if name in vars:
                return vars[name]
            env = env.parent
        raise OCamlError("Unbound value %s" % name)

    def lookup_in(self, namespace, name):
        try:
            return self.lookup(namespace + name)
        except OCamlError:
            raise OCamlError("Unbound %s%s" % (namespace, name)) from None

    def constructor(self, name):
        return self.lookup_in(CONSTRUCTOR, name)

    def field(self, name):
        return self.lookup_in(FIELD, name)


# -- Constructors and records ------------------------------------------------

class Constructor:
    """A constructor of a variant type. A constant constructor (arity 0) is
    represented by the int `tag`; the others by a Block with that tag and
    one field per argument. Constant and non-constant constructors of a
    type are numbered separately, in the order of the type definition: for
    `type 'a option = None | Some of 'a`, None is 0 and Some has tag 0.

    For a constructor with an inline record argument (`C of { ... }`),
    `record` is its RecordType: the fields are those of the block."""
    __slots__ = ("name", "tag", "arity", "record")

    def __init__(self, name, tag, arity, record=None):
        self.name = name
        self.tag = tag
        self.arity = arity
        self.record = record


class RecordType:
    """A record type: its fields in order. Records are blocks with tag 0
    and one field per record field, in the order of the definition."""
    __slots__ = ("names", "mutable")

    def __init__(self, field_decls):
        self.names = [f.name for f in field_decls]
        self.mutable = [f.mutable for f in field_decls]

    def index(self, name):
        try:
            return self.names.index(name)
        except ValueError:
            raise OCamlError("no field %s in this record" % name) from None


class Field:
    """A record field: its record type and position."""
    __slots__ = ("record", "index")

    def __init__(self, record, index):
        self.record = record
        self.index = index


def declare_types(decls, env):
    """Bring the constructors and fields of type declarations in scope;
    return the new environment."""
    vars = {}
    for decl in decls:
        if decl.constructors is not None:
            constant_tag = block_tag = 0
            for c in decl.constructors:
                if c.arity == 0:
                    tag, constant_tag = constant_tag, constant_tag + 1
                else:
                    tag, block_tag = block_tag, block_tag + 1
                record = None
                if c.record is not None:
                    record = RecordType(c.record)
                    # TODO: in OCaml, the fields of an inline record are not
                    # in scope; resolving `r.x` needs type information.
                    for i, name in enumerate(record.names):
                        vars[FIELD + name] = Field(record, i)
                vars[CONSTRUCTOR + c.name] = Constructor(c.name, tag, c.arity,
                                                         record)
        if decl.fields is not None:
            record = RecordType(decl.fields)
            for i, name in enumerate(record.names):
                vars[FIELD + name] = Field(record, i)
    return Env(vars, env)


PREDEFINED_CONSTRUCTORS = [
    Constructor("false", 0, 0), Constructor("true", 1, 0),
    Constructor("()", 0, 0),
    Constructor("[]", 0, 0), Constructor("::", 0, 2),
    Constructor("None", 0, 0), Constructor("Some", 0, 1),
]


def initial_env():
    """The initial environment: predefined constructors and the (temporary)
    prelude."""
    vars = prims.prelude()
    for c in PREDEFINED_CONSTRUCTORS:
        vars[CONSTRUCTOR + c.name] = c
    return Env(vars, None)


def match_failure(loc):
    """The Match_failure exception for location `loc`.
    TODO (step 6): make it a real OCaml exception."""
    file, line, col = loc
    return OCamlError('exception Match_failure("%s", %d, %d)'
                      % (file, line, col))


def eval_expr(expr, env):
    while True:
        match expr:
            case S.Const(value):
                return value

            case S.Var(name):
                return env.lookup(name)

            case S.Construct(name, arg):
                c = env.constructor(name)
                if c.arity == 0:
                    return c.tag
                if c.record is not None:
                    if type(arg) is not S.Record:
                        raise OCamlError("constructor %s expects a record"
                                         % name)
                    return eval_record(arg, env, c.record, c.tag)
                if c.arity == 1:
                    return Block(c.tag, [eval_expr(arg, env)])
                if type(arg) is not S.Tuple or len(arg.items) != c.arity:
                    raise OCamlError("constructor %s expects %d arguments"
                                     % (name, c.arity))
                return Block(c.tag, eval_right_to_left(arg.items, env))

            case S.Variant(tag, arg):
                if arg is None:
                    return hash_variant(tag)
                return Block(0, [hash_variant(tag), eval_expr(arg, env)])

            case S.Record(fields):
                record = env.field(fields[0][0]).record
                return eval_record(expr, env, record, 0)

            case S.Field(e, name):
                return eval_expr(e, env).fields[env.field(name).index]

            case S.Tuple(items):
                return Block(0, eval_right_to_left(items, env))

            case S.Fun(params, body):
                return Closure(params, body, env)

            case S.If(cond, then_, else_):
                if eval_expr(cond, env):
                    expr = then_
                elif else_ is not None:
                    expr = else_
                else:
                    return 0

            case S.Sequence(first, second):
                eval_expr(first, env)
                expr = second

            case S.Let(rec, bindings, body, loc):
                env = eval_let(rec, bindings, env, loc)
                expr = body

            case S.Match(scrutinee, cases, loc):
                value = eval_expr(scrutinee, env)
                for c in cases:
                    vars = {}
                    if match_pattern(c.pat, value, vars, env):
                        case_env = Env(vars, env)
                        if c.guard is None or eval_expr(c.guard, case_env):
                            env = case_env
                            expr = c.body
                            break
                else:
                    raise match_failure(loc)

            case S.Apply(func, args):
                op = lazy_operator(func, args, env)
                if op is not None:
                    # e1 && e2, e1 || e2: the second operand is in tail
                    # position, and only evaluated if needed.
                    is_and = op == "%sequand"
                    if bool(eval_expr(args[0], env)) != is_and:
                        return 1 - is_and
                    expr = args[1]
                    continue
                values = eval_right_to_left(args, env)
                f = eval_expr(func, env)
                # Apply all but the last call; the last one is a tail call.
                while type(f) is Closure and len(values) > len(f.params):
                    n = len(f.params)
                    f = eval_expr(f.body, bind_params(f, values[:n]))
                    values = values[n:]
                if type(f) is Closure and len(values) == len(f.params):
                    env = bind_params(f, values)
                    expr = f.body
                else:
                    return apply(f, values)

            case _:
                raise OCamlError("cannot evaluate %r" % (expr,))


def eval_record(record_expr, env, record, tag):
    """Evaluate `{ f1 = e1; ... }` or `{ base with f1 = e1; ... }` for the
    given RecordType, as a block with the given tag.

    As in ocamlc, the base is evaluated first, then the fields in reverse
    order of the type definition (whatever their order in the source)."""
    if record_expr.base is None:
        if len(record_expr.fields) != len(record.names):
            raise OCamlError("some record fields are undefined")
        fields = [None] * len(record.names)
    else:
        fields = list(eval_expr(record_expr.base, env).fields)
    by_index = sorted((record.index(name), e)
                      for name, e in record_expr.fields)
    for i, e in reversed(by_index):
        fields[i] = eval_expr(e, env)
    return Block(tag, fields)


def eval_right_to_left(exprs, env):
    """Evaluate a list of expressions, last first; return their values."""
    values = [None] * len(exprs)
    for i in range(len(exprs) - 1, -1, -1):
        values[i] = eval_expr(exprs[i], env)
    return values


LAZY_OPERATOR_NAMES = {"&&", "||", "&", "or"}


def lazy_operator(func, args, env):
    """If this is a full application of && or ||, return "%sequand" or
    "%sequor"; otherwise None.

    TODO (step 12): in OCaml, only a direct use of the identifier bound by
    the `external` declaration is lazy; `let ( &&& ) = ( && )` is strict.
    """
    if (type(func) is not S.Var or len(args) != 2
            or func.name not in LAZY_OPERATOR_NAMES):
        return None
    f = env.lookup(func.name)
    if type(f) is Prim and not f.args and f.name in ("%sequand", "%sequor"):
        return f.name
    return None


def apply(f, args):
    """Apply the function value `f` to the list of values `args`."""
    while True:
        if type(f) is Closure:
            n = len(f.params)
            if len(args) < n:
                # Partial application: bind the first parameters now.
                env = bind_params(f, args)
                return Closure(f.params[len(args):], f.body, env)
            result = eval_expr(f.body, bind_params(f, args[:n]))
            args = args[n:]
        elif type(f) is Prim:
            args = list(f.args) + args
            if len(args) < f.arity:
                return Prim(f.name, f.arity, f.fn, tuple(args))
            result = f.fn(*args[:f.arity])
            args = args[f.arity:]
        else:
            raise OCamlError("applying a non-function value %r" % (f,))
        if not args:
            return result
        f = result


def bind_params(closure, values):
    """The environment in which to evaluate the body of `closure`, with its
    first len(values) parameters bound to `values`."""
    vars = {}
    for pat, value in zip(closure.params, values):
        if not match_pattern(pat, value, vars, closure.env):
            raise match_failure(pat.loc)
    return Env(vars, closure.env)


# -- Patterns -----------------------------------------------------------------

def match_pattern(pat, value, vars, env):
    """Match `value` against `pat`, adding the variables it binds to the dict
    `vars`. Constructors and fields are looked up in `env`. Returns whether
    it matched."""
    match pat:
        case S.PAny():
            return True
        case S.PVar(name):
            vars[name] = value
            return True
        case S.PConst(const):
            return type(value) is type(const) and value == const
        case S.PRange(low, high):
            return type(value) is int and low <= value <= high
        case S.PTuple(items):
            return all(match_pattern(p, v, vars, env)
                       for p, v in zip(items, value.fields))
        case S.PConstruct(name, arg):
            c = env.constructor(name)
            if c.arity == 0:
                return type(value) is int and value == c.tag
            if type(value) is not Block or value.tag != c.tag:
                return False
            if c.record is not None:
                if type(arg) is S.PRecord:
                    return match_record(arg, value, vars, env, c.record)
                # C r: r is the block itself (or C _)
                return match_pattern(arg, value, vars, env)
            if c.arity == 1:
                return match_pattern(arg, value.fields[0], vars, env)
            if type(arg) is S.PAny:         # C _ for any number of args
                return True
            if type(arg) is not S.PTuple or len(arg.items) != c.arity:
                raise OCamlError("constructor %s expects %d arguments"
                                 % (name, c.arity))
            return all(match_pattern(p, v, vars, env)
                       for p, v in zip(arg.items, value.fields))
        case S.PVariant(tag, arg):
            h = hash_variant(tag)
            if arg is None:
                return type(value) is int and value == h
            return (type(value) is Block and value.fields[0] == h
                    and match_pattern(arg, value.fields[1], vars, env))
        case S.PRecord(fields):
            record = env.field(fields[0][0]).record
            return match_record(pat, value, vars, env, record)
        case S.PAlias(p, name):
            if not match_pattern(p, value, vars, env):
                return False
            vars[name] = value
            return True
        case S.POr(left, right):
            # Both sides bind the same variables, so bindings left over by
            # a failed attempt on the left are overwritten on the right.
            return (match_pattern(left, value, vars, env)
                    or match_pattern(right, value, vars, env))
    raise OCamlError("cannot match pattern %r" % (pat,))


def match_record(pat, value, vars, env, record):
    """Match a record pattern `{ f1 = p1; ... }` against a block."""
    return all(match_pattern(p, value.fields[record.index(name)], vars, env)
               for name, p in pat.fields)


# -- Let ------------------------------------------------------------------

def eval_let(rec, bindings, env, loc=None):
    """Evaluate the bindings of a `let`; return the extended environment.

    If a pattern does not match, Match_failure is raised with the location
    `loc` of the `let ... in` expression if it has a single binding, and the
    location of the pattern otherwise (as ocamlc does)."""
    vars = {}
    new_env = Env(vars, env)
    if rec:
        # The right-hand sides are functions that see the new environment;
        # it is filled in once they are all created.
        for b in bindings:
            if type(b.pat) is not S.PVar or type(b.expr) is not S.Fun:
                raise OCamlError("unsupported `let rec`")
            vars[b.pat.name] = Closure(b.expr.params, b.expr.body, new_env)
        return new_env
    for b in bindings:
        value = eval_expr(b.expr, env)
        if not match_pattern(b.pat, value, vars, env):
            single = loc is not None and len(bindings) == 1
            raise match_failure(loc if single else b.pat.loc)
    return new_env


# -- Structures -------------------------------------------------------------

def eval_structure(items, env):
    """Evaluate the items of a structure in turn; return the final
    environment."""
    for item in items:
        match item:
            case S.SLet(rec, bindings):
                env = eval_let(rec, bindings, env)
            case S.SEval(expr):
                eval_expr(expr, env)
            case S.SType(decls):
                env = declare_types(decls, env)
            case _:
                raise OCamlError("cannot evaluate %r" % (item,))
    return env
