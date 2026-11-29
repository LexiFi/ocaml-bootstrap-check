"""The evaluator.

`eval_expr` is a loop rather than a plain recursive function: expressions in
tail position (branches of `if`, body of `let`, second part of `;`, and
calls in tail position) are evaluated by going around the loop instead of
by a recursive call. OCaml programs rely heavily on tail calls for loops, so
without this a long loop would exhaust the Python stack.

Evaluation order follows ocamlc: the arguments of an application are
evaluated right to left, then the function; `let ... and ...` bindings left
to right.
"""

from . import syntax as S
from .values import Closure, OCamlError, Prim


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


# Values of the predefined constant constructors.
CONSTANT_CONSTRUCTORS = {"()": 0, "false": 0, "true": 1}


def eval_expr(expr, env):
    while True:
        match expr:
            case S.Const(value):
                return value

            case S.Var(name):
                return env.lookup(name)

            case S.Construct(name, None):
                return CONSTANT_CONSTRUCTORS[name]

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

            case S.Let(rec, bindings, body):
                env = eval_let(rec, bindings, env)
                expr = body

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
                values = [None] * len(args)
                for i in range(len(args) - 1, -1, -1):
                    values[i] = eval_expr(args[i], env)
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
            raise OCamlError("Match_failure")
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
        case S.PConstruct(name, None):
            return value == CONSTANT_CONSTRUCTORS[name]
    raise OCamlError("cannot match pattern %r" % (pat,))


# -- Let ------------------------------------------------------------------

def eval_let(rec, bindings, env):
    """Evaluate the bindings of a `let`; return the extended environment."""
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
            raise OCamlError("Match_failure")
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
