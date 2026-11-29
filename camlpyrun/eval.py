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

from . import syntax as S
from .values import Block, Closure, OCamlError, Prim


class Env:
    """An environment: a chain of frames mapping names to values."""
    __slots__ = ("vars", "parent")

    def __init__(self, vars, parent):
        self.vars = vars
        self.parent = parent

    def lookup(self, name):
        env = self
        while env is not None:
            vars = env.vars
            if name in vars:
                return vars[name]
            env = env.parent
        raise OCamlError("Unbound value %s" % name)


# Constructors: name -> (tag, arity). A constant constructor (arity 0) is
# represented by the int `tag`; the others by a Block with that tag and one
# field per argument. Constant and non-constant constructors of a type are
# numbered separately, in the order of the type definition: for
# `type 'a option = None | Some of 'a`, None is 0 and Some has tag 0.
PREDEFINED_CONSTRUCTORS = {
    "false": (0, 0), "true": (1, 0), "()": (0, 0),
    "[]": (0, 0), "::": (0, 2),
    "None": (0, 0), "Some": (0, 1),
}


def constructor(name):
    try:
        return PREDEFINED_CONSTRUCTORS[name]
    except KeyError:
        raise OCamlError("Unbound constructor %s" % name) from None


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
                tag, arity = constructor(name)
                if arity == 0:
                    return tag
                if arity == 1:
                    return Block(tag, [eval_expr(arg, env)])
                if type(arg) is not S.Tuple or len(arg.items) != arity:
                    raise OCamlError("constructor %s expects %d arguments"
                                     % (name, arity))
                return Block(tag, eval_right_to_left(arg.items, env))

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
                    if match_pattern(c.pat, value, vars):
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
        if not match_pattern(pat, value, vars):
            raise match_failure(pat.loc)
    return Env(vars, closure.env)


# -- Patterns -----------------------------------------------------------------

def match_pattern(pat, value, vars):
    """Match `value` against `pat`, adding the variables it binds to the dict
    `vars`. Returns whether it matched."""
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
            return all(match_pattern(p, v, vars)
                       for p, v in zip(items, value.fields))
        case S.PConstruct(name, arg):
            tag, arity = constructor(name)
            if arity == 0:
                return type(value) is int and value == tag
            if type(value) is not Block or value.tag != tag:
                return False
            if arity == 1:
                return match_pattern(arg, value.fields[0], vars)
            if type(arg) is S.PAny:         # C _ for any number of args
                return True
            if type(arg) is not S.PTuple or len(arg.items) != arity:
                raise OCamlError("constructor %s expects %d arguments"
                                 % (name, arity))
            return all(match_pattern(p, v, vars)
                       for p, v in zip(arg.items, value.fields))
        case S.PAlias(p, name):
            if not match_pattern(p, value, vars):
                return False
            vars[name] = value
            return True
        case S.POr(left, right):
            # Both sides bind the same variables, so bindings left over by
            # a failed attempt on the left are overwritten on the right.
            return (match_pattern(left, value, vars)
                    or match_pattern(right, value, vars))
    raise OCamlError("cannot match pattern %r" % (pat,))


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
        if not match_pattern(b.pat, value, vars):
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
            case _:
                raise OCamlError("cannot evaluate %r" % (item,))
    return env
