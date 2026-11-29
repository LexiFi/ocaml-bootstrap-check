"""Unit tests for camlpyrun.parser: precedence and associativity.

Each expression is printed back fully parenthesized, in a compact form:
applications as (f a b), other nodes as (keyword ...).
"""

import unittest

from camlpyrun import syntax as S
from camlpyrun.parser import ParseError, parse_implementation


def show(e):
    match e:
        case S.Const(v):
            return v.decode() if type(v) is bytes else repr(v)
        case S.Var(name):
            return name
        case S.Construct(name, None):
            return name
        case S.Apply(f, args):
            return "(%s)" % " ".join(show(x) for x in [f] + args)
        case S.Fun(params, body):
            return "(fun %s -> %s)" % (" ".join(show(p) for p in params),
                                       show(body))
        case S.Let(rec, bindings, body):
            return "(let%s %s in %s)" % (
                " rec" if rec else "",
                " and ".join("%s = %s" % (show(b.pat), show(b.expr))
                             for b in bindings),
                show(body))
        case S.If(c, t, None):
            return "(if %s then %s)" % (show(c), show(t))
        case S.If(c, t, e):
            return "(if %s then %s else %s)" % (show(c), show(t), show(e))
        case S.Sequence(a, b):
            return "(%s; %s)" % (show(a), show(b))
        case S.PVar(name):
            return name
        case S.PAny():
            return "_"
        case S.PConstruct(name, None):
            return name
    raise ValueError(e)


def expr(source):
    [item] = parse_implementation(source)
    assert isinstance(item, S.SEval)
    return show(item.expr)


class TestPrecedence(unittest.TestCase):

    def check(self, source, expected):
        self.assertEqual(expr(source), expected)

    def test_arithmetic(self):
        self.check("1 + 2 * 3", "(+ 1 (* 2 3))")
        self.check("1 * 2 + 3", "(+ (* 1 2) 3)")
        self.check("a - b - c", "(- (- a b) c)")
        self.check("a / b mod c", "(mod (/ a b) c)")
        self.check("a ** b ** c", "(** a (** b c))")
        self.check("a lsl b lsl c", "(lsl a (lsl b c))")
        self.check("a + b lsl c", "(+ a (lsl b c))")
        self.check("a ^ b ^ c", "(^ a (^ b c))")
        self.check("a @@ b @@ c", "(@@ a (@@ b c))")
        self.check("a |> b |> c", "(|> (|> a b) c)")
        self.check("a + b = c * d", "(= (+ a b) (* c d))")
        self.check("a < b && c || d", "(|| (&& (< a b) c) d)")
        self.check("a || b || c", "(|| a (|| b c))")
        self.check("a := b := c", "(:= a (:= b c))")
        self.check("a := b + c", "(:= a (+ b c))")

    def test_unary(self):
        self.check("- 1", "-1")
        self.check("-(1)", "-1")
        self.check("- x", "(~- x)")
        self.check("-. 1.5", "-1.5")
        self.check("-. 1", "(~-. 1)")
        self.check("- f x", "(~- (f x))")
        self.check("- a ** b", "(** (~- a) b)")
        self.check("a - - b", "(- a (~- b))")
        self.check("f x - 1", "(- (f x) 1)")
        self.check("f !x", "(f (! x))")
        self.check("!f x", "((! f) x)")
        self.check("~-x", "(~- x)")
        self.check("+ 3", "3")

    def test_application(self):
        self.check("f x y + g z", "(+ (f x y) (g z))")
        self.check("f (g x) y", "(f (g x) y)")
        self.check("f () ( + ) (+)", "(f () + +)")
        self.check("( * ) a b", "(* a b)")

    def test_keyword_expressions(self):
        self.check("if a then b else c; d", "((if a then b else c); d)")
        self.check("if a then b; c", "((if a then b); c)")
        self.check("if a then b else c + 1", "(if a then b else (+ c 1))")
        self.check("if a then if b then c else d",
                   "(if a then (if b then c else d))")
        self.check("fun x -> a; b", "(fun x -> (a; b))")
        self.check("fun x y -> x", "(fun x y -> x)")
        self.check("a + let x = 1 in x + 2", "(+ a (let x = 1 in (+ x 2)))")
        self.check("let x = 1 in a; b", "(let x = 1 in (a; b))")
        self.check("f @@ fun x -> x + 1", "(@@ f (fun x -> (+ x 1)))")
        self.check("let f x y = x and g = 2 in f",
                   "(let f = (fun x y -> x) and g = 2 in f)")
        self.check("let rec f () = f () in f",
                   "(let rec f = (fun () -> (f ())) in f)")
        self.check("begin a; b end; c", "((a; b); c)")
        self.check("(a; b;)", "(a; b)")

    def test_errors(self):
        for source in ["1 +", "let x = in x", "(a", "fun -> x", "f )"]:
            with self.assertRaises(ParseError, msg=source):
                parse_implementation(source)


if __name__ == "__main__":
    unittest.main()
