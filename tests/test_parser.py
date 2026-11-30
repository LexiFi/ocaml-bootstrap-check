"""Unit tests for camlpyrun.parser: precedence and associativity.

Each expression is printed back fully parenthesized, in a compact form:
applications as (f a b), other nodes as (keyword ...).
"""

import unittest

from camlpyrun import syntax as S
from camlpyrun.parser import ParseError, parse_implementation


def show_cases(cases):
    return " | ".join("%s%s -> %s" % (show(c.pat),
                                      "" if c.guard is None
                                      else " when " + show(c.guard),
                                      show(c.body))
                      for c in cases)


def show(e):
    e_ = e
    match e:
        case S.Const(v):
            return v.decode() if type(v) is bytearray else repr(v)
        case S.Var(name, None):
            return name
        case S.Var(name, path):
            return ".".join(path + (name,))
        case S.Construct(name, None):
            return name
        case S.Construct(name, arg):
            return "(%s %s)" % (name, show(arg))
        case S.Tuple(items):
            return "(%s)" % ", ".join(show(x) for x in items)
        case S.Field(e, name):
            return "%s.%s" % (show(e), name)
        case S.Record(fields, base):
            return "{%s%s}" % ("" if base is None else show(base) + " with ",
                               "; ".join("%s = %s" % (n, show(v))
                                         for n, v in fields))
        case S.Variant(tag, None):
            return "`" + tag
        case S.Variant(tag, arg):
            return "(`%s %s)" % (tag, show(arg))
        case S.Match(e, cases):
            exn_cases = [S.Case(S.PException(c.pat), c.guard, c.body)
                         for c in e_.exn_cases or []]
            return "(match %s with %s)" % (show(e), show_cases(cases
                                                              + exn_cases))
        case S.Try(body, cases):
            return "(try %s with %s)" % (show(body), show_cases(cases))
        case S.LetException(decl, body):
            return "(let exception %s/%d in %s)" % (decl.name, decl.arity,
                                                    show(body))
        case S.PException(p):
            return "(exception %s)" % show(p)
        case S.LetOpen(m, body):
            return "(open %s in %s)" % (show(m), show(body))
        case S.LetModule(name, m, body):
            return "(module %s = %s in %s)" % (name, show(m), show(body))
        case S.MPath(names):
            return ".".join(names)
        case S.MStruct(items):
            return "(struct %d items)" % len(items)
        case S.SetField(e, name, v):
            return "(%s.%s <- %s)" % (show(e), name, show(v))
        case S.Array(items):
            return "[|%s|]" % "; ".join(show(x) for x in items)
        case S.While(c, body):
            return "(while %s do %s)" % (show(c), show(body))
        case S.For(var, a, b, up, body):
            return "(for %s = %s %s %s do %s)" % (
                var or "_", show(a), "to" if up else "downto", show(b),
                show(body))
        case S.Assert(c):
            return "(assert %s)" % show(c)
        case S.Lazy(e):
            return "(lazy %s)" % show(e)
        case S.PArray(items):
            return "[|%s|]" % "; ".join(show(x) for x in items)
        case S.PLazy(p):
            return "(lazy %s)" % show(p)
        case S.Apply(f, args, None):
            return "(%s)" % " ".join(show(x) for x in [f] + args)
        case S.Apply(f, args, labels):
            return "(%s)" % " ".join(
                [show(f)] + [label + (":" if label else "") + show(x)
                             for label, x in zip(labels, args)])
        case S.Fun(params, body):
            return "(fun %s -> %s)" % (" ".join(show(p) for p in params),
                                       show(body))
        case S.Param("", False, pat):
            return show(pat)
        case S.Param(label, optional, pat, default):
            return "%s%s:%s%s" % ("?" if optional else "~", label, show(pat),
                                  "" if default is None
                                  else "=" + show(default))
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
        case S.PConstruct(name, arg):
            return "(%s %s)" % (name, show(arg))
        case S.PTuple(items):
            return "(%s)" % ", ".join(show(x) for x in items)
        case S.PConst(v):
            return v.decode() if type(v) is bytearray else repr(v)
        case S.PRange(low, high):
            return "%r..%r" % (chr(low), chr(high))
        case S.PAlias(p, name):
            return "(%s as %s)" % (show(p), name)
        case S.POr(left, right):
            return "(%s | %s)" % (show(left), show(right))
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

    def test_tuples_and_lists(self):
        self.check("a, b, c", "(a, b, c)")
        self.check("a, b :: c", "(a, (:: (b, c)))")
        self.check("a :: b :: c", "(:: (a, (:: (b, c))))")
        self.check("1 + 2 :: l", "(:: ((+ 1 2), l))")
        self.check("a @ b :: c", "(@ a (:: (b, c)))")
        self.check("f x, g y", "((f x), (g y))")
        self.check("x := a, b", "(:= x (a, b))")
        self.check("[1; 2]", "(:: (1, (:: (2, []))))")
        self.check("[]", "[]")
        self.check("[a, b]", "(:: ((a, b), []))")
        self.check("[f x; -1;]", "(:: ((f x), (:: (-1, []))))")
        self.check("Some (a, b)", "(Some (a, b))")
        self.check("Some x :: l", "(:: ((Some x), l))")
        self.check("f None x", "(f None x)")
        self.check("if a then b else c, d", "(if a then b else (c, d))")

    def test_match(self):
        self.check("match x with A -> 1 | B -> 2",
                   "(match x with A -> 1 | B -> 2)")
        self.check("match x with | A -> 1 | B -> match y with C -> 2 | D -> 3",
                   "(match x with A -> 1 | B -> "
                   "(match y with C -> 2 | D -> 3))")
        self.check("match x with A -> a; b | B -> c",
                   "(match x with A -> (a; b) | B -> c)")
        self.check("match x with n when n > 0 -> n | _ -> 0",
                   "(match x with n when (> n 0) -> n | _ -> 0)")
        self.check("function A -> 1",
                   "(fun function arg -> (match function arg with A -> 1))")
        self.check("fun (a, b) [x] -> a",
                   "(fun (a, b) (:: (x, [])) -> a)")

    def test_patterns(self):
        def pat(source):
            return expr("match x with %s -> ()" % source)[14:-7]
        self.assertEqual(pat("a, b | c, d"), "((a, b) | (c, d))")
        self.assertEqual(pat("a :: b, c"), "((:: (a, b)), c)")
        self.assertEqual(pat("a :: b :: c"), "(:: (a, (:: (b, c))))")
        self.assertEqual(pat("Some x as y"), "((Some x) as y)")
        self.assertEqual(pat("x :: _ as l"), "((:: (x, _)) as l)")
        self.assertEqual(pat("a | b as c"), "((a | b) as c)")
        self.assertEqual(pat("(a as b), c"), "((a as b), c)")
        self.assertEqual(pat("C (a, b)"), "(C (a, b))")
        self.assertEqual(pat("Some (Some x)"), "(Some (Some x))")
        self.assertEqual(pat("-1 | 'a'..'z' | \"s\" | 1.5"),
                         "(((-1 | 'a'..'z') | s) | 1.5)")
        self.assertEqual(pat("[a; b]"), "(:: (a, (:: (b, []))))")
        self.assertEqual(pat("()"), "()")
        self.assertEqual(pat("true"), "true")

    def test_let_patterns(self):
        [item] = parse_implementation("let x, y = 1, 2")
        self.assertEqual(show(item.bindings[0].pat), "(x, y)")
        [item] = parse_implementation("let f (a, b) c = a")
        self.assertEqual(show(item.bindings[0].expr), "(fun (a, b) c -> a)")

    def test_records_and_variants(self):
        self.check("r.x.y", "r.x.y")
        self.check("f r.x", "(f r.x)")
        self.check("!r.x", "(! r).x")        # checked with ocamlc
        self.check("!a.(0)", "(Array.get (! a) 0)")
        self.check("{ x = 1; y }", "{x = 1; y = y}")
        self.check("{ r with x = a, b; }", "{r with x = (a, b)}")
        self.check("{ (f x) with x = 1 }", "{(f x) with x = 1}")
        self.check("`A", "`A")
        self.check("`A (1, 2)", "(`A (1, 2))")
        self.check("f `A x", "(f `A x)")

    def test_type_constraints_are_dropped(self):
        self.check("(x : int)", "x")
        self.check("(x : int list :> t)", "x")
        self.check("(x :> t)", "x")
        self.check("fun (x : (int, 'a) t) (type a) -> x", "(fun x -> x)")
        self.check("fun (type a) -> x", "x")

    def test_exceptions(self):
        self.check("try a; b with E -> c | F x -> d; e",
                   "(try (a; b) with E -> c | (F x) -> (d; e))")
        self.check("1 + try a with _ -> b", "(+ 1 (try a with _ -> b))")
        self.check("match x with A -> 1 | exception E -> 2 | B -> 3",
                   "(match x with A -> 1 | B -> 3 | (exception E) -> 2)")
        self.check("let exception E of int * int in raise E",
                   "(let exception E/2 in (raise E))")
        items = parse_implementation(
            "exception E\nexception F of int [@@attr]\nexception G = M.F\n"
            "type t += A | B of int\ntype 'a M.u += C")
        self.assertEqual([type(i).__name__ for i in items],
                         ["SException"] * 3 + ["STypeExtension"] * 2)
        self.assertEqual(items[2].alias, "M.F")
        self.assertEqual([d.name for d in items[3].decls], ["A", "B"])

    def test_imperative(self):
        self.check("a.(i)", "(Array.get a i)")
        self.check("a.(i).(j)", "(Array.get (Array.get a i) j)")
        self.check("s.[i + 1]", "(String.get s (+ i 1))")
        self.check("f a.(i) r.x", "(f (Array.get a i) r.x)")
        self.check("a.(i) <- x + 1", "(Array.set a i (+ x 1))")
        self.check("r.x <- 1, 2", "(r.x <- (1, 2))")
        self.check("r.x.y <- v", "(r.x.y <- v)")
        self.check("a.%(i)", "(.%() a i)")
        self.check("a.%{i} <- v", "(.%{}<- a i v)")
        self.check("if c then r.x <- 1; y", "((if c then (r.x <- 1)); y)")
        self.check("x := !y + 1", "(:= x (+ (! y) 1))")
        self.check("for i = 1 to n - 1 do f i; g i done",
                   "(for i = 1 to (- n 1) do ((f i); (g i)))")
        self.check("for _ = n downto 0 do () done",
                   "(for _ = n downto 0 do ())")
        self.check("while !x > 0 do decr x done",
                   "(while (> (! x) 0) do (decr x))")
        self.check("assert (x = 1) && b", "(&& (assert (= x 1)) b)")
        self.check("f (lazy x) [| 1; 2 |] [||]",
                   "(f (lazy x) [|1; 2|] [||])")
        self.check("Array.make n 0", "(Array.make n 0)")
        self.check("M.N.x + M.C", "(+ M.N.x M.C)")
        self.check("M.C (1, 2)", "(M.C (1, 2))")

    def test_imperative_patterns(self):
        def pat(source):
            return expr("match x with %s -> ()" % source)[14:-7]
        self.assertEqual(pat("[| a; _ |]"), "[|a; _|]")
        self.assertEqual(pat("lazy (Some x)"), "(lazy (Some x))")
        self.assertEqual(pat("lazy x :: t"), "(:: ((lazy x), t))")
        self.assertEqual(pat("M.C x"), "(M.C x)")

    def test_labels(self):
        self.check("f ~x ~y:1 ?z ?w:(g a) b",
                   "(f ~x:x ~y:1 ?z:z ?w:(g a) b)")
        self.check("f ~x:a.(0) ~y:r.f", "(f ~x:(Array.get a 0) ~y:r.f)")
        self.check("f ~(x : int) ?(y : t)", "(f ~x:x ?y:y)")
        self.check("fun ~x ?(y = 1) ?z:(a, b) ~(c : int) ?(d : int = 2) e -> x",
                   "(fun ~x:x ?y:y=1 ?z:(a, b) ~c:c ?d:d=2 e -> x)")
        self.check("fun ?x:(Some a = None) ~y:(b, c) -> a",
                   "(fun ?x:(Some a)=None ~y:(b, c) -> a)")
        self.check("let f ~x ?y () = x in f", "(let f = (fun ~x:x ?y:y () -> x) in f)")

    def test_modules(self):
        self.check("M.N.x + M.x", "(+ M.N.x M.x)")
        self.check("M.( + ) 1 M.C", "(M.+ 1 M.C)")
        self.check("M.(x + y) z", "((open M in (+ x y)) z)")
        self.check("M.N.(x)", "(open M.N in x)")
        self.check("M.[x; y]", "(open M in (:: (x, (:: (y, [])))))")
        self.check("M.{ a = 1 }", "(open M in {a = 1})")
        self.check("M.x.f.N.g", "M.x.f.N.g")
        self.check("r.M.f <- 1", "(r.M.f <- 1)")
        self.check("{ M.a = 1; b }", "{M.a = 1; b = b}")
        self.check("{ M.a }", "{M.a = a}")
        self.check("let open M in x; y", "(open M in (x; y))")
        self.check("let open! M in x", "(open M in x)")
        self.check("let module X = M.N in X.y",
                   "(module X = M.N in X.y)")
        self.check("let module X = struct let x = 1 end in X.x",
                   "(module X = (struct 1 items) in X.x)")
        self.check("f M.C x", "(f M.C x)")
        self.check("M.C (x, y)", "(M.C (x, y))")
        items = parse_implementation(
            "module M = struct let x = 1 module N = M end\n"
            "open M include N open! struct end module P = (M.N)")
        self.assertEqual([type(i).__name__ for i in items],
                         ["SModule", "SOpen", "SInclude", "SOpen", "SModule"])
        self.assertEqual(len(items[0].mexpr.items), 2)
        self.assertEqual(items[4].mexpr.names, ("M", "N"))

    def test_module_types_and_functors(self):
        items = parse_implementation(
            "module type S = sig\n"
            "  type t = A | B of int  val x : int  val ( + ) : t -> t\n"
            "  external f : int -> int = \"f\" \"g\"  exception E of t\n"
            "  module M : sig end  module rec N : S and O : S\n"
            "  module type T  module type U = sig end  module P = M\n"
            "  module F (X : S) : S  include S with type t := int\n"
            "  open M  type u += C  module Q := M  [@@@attr]\n"
            "end\n"
            "module type F = functor (X : S) -> (Y : S) -> S -> S\n"
            "module type W = S with type t = int and module M = N.P\n"
            "module type V = module type of M\n"
            "module F (X : S) (Y : S) : S = struct end\n"
            "module G = functor (X : S) () -> X\n"
            "module A = F (M) (N.P)\n"
            "module B = (val m : S with type t = int)\n"
            "module C = (M : S)\n"
            "module rec D : S = struct end and E : S = D\n"
            "let f (module M : S) = (module M : S)\n"
            "let g = let module X (Y : S) = Y in ()")
        self.assertEqual([type(i).__name__ for i in items],
                         ["SModuleType"] * 4 + ["SModule"] * 5 +
                         ["SRecModules", "SLet", "SLet"])
        sig = items[0].mtype
        self.assertEqual([type(i).__name__ for i in sig.items],
                         ["SigType", "SigValue", "SigValue", "SigValue",
                          "SigException", "SigModule", "SigModule",
                          "SigModule", "SigModuleType", "SigModuleType",
                          "SigModule", "SigModule", "SigInclude", "SigOpen",
                          "SigTypeExtension"])
        self.assertEqual(items[2].mtype.modules, [(("M",), False)])
        f = items[4].mexpr
        self.assertEqual((type(f).__name__, f.param, f.body.param,
                          type(f.body.body).__name__),
                         ("MFunctor", "X", "Y", "MConstraint"))
        self.assertEqual(items[5].mexpr.body.param, None)
        self.assertEqual(type(items[6].mexpr.func).__name__, "MApply")
        self.assertEqual(type(items[7].mexpr).__name__, "MUnpack")

    def test_errors(self):
        for source in ["1 +", "let x = in x", "(a", "fun -> x", "f )",
                       "f x <- 1", "for i = 1 do () done"]:
            with self.assertRaises(ParseError, msg=source):
                parse_implementation(source)


class TestTypeDeclarations(unittest.TestCase):

    def decls(self, source):
        [item] = parse_implementation(source)
        assert isinstance(item, S.SType)
        return item.decls

    def constructors(self, source):
        [decl] = self.decls(source)
        return [(c.name, c.arity) for c in decl.constructors]

    def test_variants(self):
        self.assertEqual(
            self.constructors("type t = A | B of int * int | C of (int * int)"
                              " | D of int list * (int -> int) | E of 'a t"),
            [("A", 0), ("B", 2), ("C", 1), ("D", 2), ("E", 1)])
        self.assertEqual(
            self.constructors("type 'a t = | A [@attr] | B of { a : int; "
                              "mutable b : int } [@attr]"),
            [("A", 0), ("B", 2)])

    def test_gadts(self):
        self.assertEqual(
            self.constructors("type _ t = A : int -> int t | B : 'a t "
                              "| C : int * int -> unit t | D : 'a. 'a -> 'a t"
                              " | E : { x : int } -> int t"),
            [("A", 1), ("B", 0), ("C", 2), ("D", 1), ("E", 1)])

    def test_kinds(self):
        a, b, c, d, e = self.decls(
            "type a = int and b = M.t = X | Y and c = { mutable f : 'a. 'a; g"
            " : int } and d = .. and ('a, -'b) e = private M.N.t")
        self.assertEqual((a.constructors, a.fields), (None, None))
        self.assertEqual([c_.name for c_ in b.constructors], ["X", "Y"])
        self.assertEqual([(f.name, f.mutable) for f in c.fields],
                         [("f", True), ("g", False)])
        self.assertEqual(d.constructors, [])
        self.assertEqual((e.constructors, e.fields), (None, None))


class TestExternals(unittest.TestCase):

    def params(self, type_):
        [item] = parse_implementation('external f : %s = "p" "q" [@@noalloc]'
                                      % type_)
        return item.params, item.prim

    def test_arity(self):
        self.assertEqual(self.params("int -> int"), ([("", False)], "p"))
        self.assertEqual(len(self.params("int -> (int -> int)")[0]), 2)
        self.assertEqual(len(self.params("(int -> int) -> int")[0]), 1)
        self.assertEqual(len(self.params("int -> int * (int -> int)")[0]), 1)
        self.assertEqual(len(self.params("'a. 'a -> ('a -> 'b) list")[0]), 1)
        self.assertEqual(self.params("string")[0], [])
        self.assertEqual(self.params("x:int -> ?y:int -> unit -> t")[0],
                         [("x", False), ("y", True), ("", False)])


if __name__ == "__main__":
    unittest.main()
