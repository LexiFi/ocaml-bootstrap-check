"""Unit tests for the evaluator that are awkward as program tests."""

import os
import subprocess
import sys
import tempfile
import unittest

from camlpyrun.driver import Program, Stdlib
from camlpyrun.values import (Block, OCamlException, format_exception,
                              hash_variant)

STDLIB = Stdlib()


class Unit:
    """A compilation unit, run (see run)."""

    def __init__(self, module):
        self.module = module

    def lookup(self, name):
        return self.module.vars[name]

    def constructor(self, name):
        return self.module.vars["constructor " + name]


def run(source, name="Foo"):
    """Run `source` as the compilation unit `name` (in the file _none_, as
    in the toplevel), with the standard library; return it."""
    program = Program(STDLIB)
    program.link_stdlib([("_none_", source)])
    return Unit(program.load("_none_", source, name))


class TestTailCalls(unittest.TestCase):
    """With a low recursion limit, a loop of 100_000 iterations only works
    if tail calls don't use the Python stack."""

    def setUp(self):
        self.saved_limit = sys.getrecursionlimit()
        sys.setrecursionlimit(2000)

    def tearDown(self):
        sys.setrecursionlimit(self.saved_limit)

    def check(self, source, name, expected):
        self.assertEqual(run(source).lookup(name), expected)

    def test_self_tail_call(self):
        self.check("let rec loop i acc = if i = 0 then acc "
                   "else loop (i - 1) (acc + 1)\n"
                   "let r = loop 100_000 0", "r", 100_000)

    def test_mutual_tail_calls(self):
        self.check("let rec even n = if n = 0 then true else odd (n - 1)\n"
                   "and odd n = if n = 0 then false else even (n - 1)\n"
                   "let r = even 100_000", "r", 1)

    def test_tail_call_in_boolean_operators(self):
        self.check("let rec all i = i = 0 || (i > 0 && all (i - 1))\n"
                   "let r = all 100_000", "r", 1)

    def test_tail_call_after_sequence_and_let(self):
        self.check("let rec loop i = if i = 0 then 7 else "
                   "(ignore i; let j = i - 1 in loop j)\n"
                   "let r = loop 100_000", "r", 7)

    def test_over_application_in_tail_position(self):
        self.check("let rec loop i = if i = 0 then (fun x -> x) "
                   "else fun x -> loop (i - 1) x\n"
                   "let r = loop 100_000 5", "r", 5)

    def test_non_tail_recursion_hits_the_limit(self):
        with self.assertRaises(RecursionError):
            run("let rec sum n = if n = 0 then 0 else n + sum (n - 1)\n"
                "let r = sum 100_000")


class TestRepresentation(unittest.TestCase):
    """Values must be laid out exactly as in OCaml (for Marshal, Obj and
    Hashtbl.hash)."""

    def value(self, source):
        return run("let v = " + source).lookup("v")

    def test_variant_hash(self):
        # Observed with ocamlc 5.5.2: (Obj.magic `Foo : int), etc.
        self.assertEqual(hash_variant("Foo"), 3505894)
        self.assertEqual(hash_variant("bar_Baz"), 377570831)
        self.assertEqual(self.value("`Foo"), 3505894)

    def test_constructor_tags(self):
        env = run("type t = A | B of int | C | D of int * int | E of { x : int }")
        tags = [(c.tag, c.arity) for c in
                (env.constructor(n) for n in "ABCDE")]
        self.assertEqual(tags, [(0, 0), (0, 1), (1, 0), (1, 2), (2, 1)])

    def test_blocks(self):
        def show(v):
            if type(v) is Block:
                return "[%d: %s]" % (v.tag, " ".join(show(f) for f in v.fields))
            return repr(v)
        self.assertEqual(show(self.value("[1; 2]")), "[0: 1 [0: 2 0]]")
        self.assertEqual(show(self.value("Some (1, 2)")), "[0: [0: 1 2]]")
        self.assertEqual(show(run("type t = A | B of int * int | C of { x : int; y : int }\n"
                                  "let v = (A, B (1, 2), C { y = 4; x = 3 })")
                              .lookup("v")),
                         "[0: 0 [0: 1 2] [1: 3 4]]")
        self.assertEqual(show(run("type r = { a : int; b : bool }\n"
                                  "let v = { b = true; a = 2 }").lookup("v")),
                         "[0: 2 1]")
        self.assertEqual(show(self.value("`A 1")), "[0: 65 1]")

    def test_lazy_and_arrays(self):
        # Observed with ocamlc 5.5.2 (Obj.tag, Obj.is_int).
        self.assertEqual(self.value("lazy 1"), 1)
        self.assertEqual(self.value("lazy None"), 0)
        self.assertEqual(self.value("lazy (print_string \"x\")").tag, 246)
        env = run("let l = lazy (1 + 1)\nlet v = Lazy.force l")
        self.assertEqual((env.lookup("l").tag, env.lookup("l").fields), (250, [2]))
        self.assertEqual(self.value("[| 1. |]").tag, 254)
        self.assertEqual(self.value("Array.make 2 0.").tag, 254)
        self.assertIs(self.value("[||]"), self.value("Array.make 0 1"))


class TestExceptions(unittest.TestCase):

    def test_stack_overflow_can_be_caught(self):
        saved = sys.getrecursionlimit()
        sys.setrecursionlimit(2000)
        try:
            env = run("let rec f x = 1 + f x\n"
                      "let r = try f 0 with Stack_overflow -> -1")
        finally:
            sys.setrecursionlimit(saved)
        self.assertEqual(env.lookup("r"), -1)

    def test_slots(self):
        env = run("exception E\nexception F of int\n"
                  "let e = E and f = F 1\n"
                  "let g = let exception G in G", "Foo")
        e, f, g = env.lookup("e"), env.lookup("f"), env.lookup("g")
        self.assertEqual((e.tag, e.fields[0]), (248, b"Foo.E"))
        self.assertEqual(f.fields[0].fields[0], b"Foo.F")
        self.assertEqual(g.fields[0], b"G")
        # ids are allocated in order
        self.assertEqual(f.fields[0].fields[1], e.fields[1] + 1)
        self.assertEqual(g.fields[1], e.fields[1] + 2)
        # in modules (as observed with ocamlc 5.5.2)
        env = run("module M = struct module N = struct exception E end end\n"
                  "let e1 = M.N.E\n"
                  "let e2 = let module L = struct exception E end in L.E\n"
                  "include struct exception I end let e3 = I\n"
                  "module A = M.N let e4 = A.E", "Foo")
        self.assertEqual([env.lookup(v).fields[0] for v in
                          ("e1", "e2", "e3", "e4")],
                         [b"Foo.M.N.E", b"E", b"I", b"Foo.M.N.E"])
        # in functors (as observed with ocamlc 5.5.2)
        env = run("module F (X : sig end) = struct exception E\n"
                  "  module N = struct exception E end end\n"
                  "module A = F (struct end) let e1 = A.E let e2 = A.N.E\n"
                  "module G (X : sig end) (Y : sig end) = struct exception E end\n"
                  "module B = G (struct end) (struct end) let e3 = B.E\n"
                  "module H () = struct exception E end\n"
                  "module C = H () let e4 = C.E\n"
                  "module rec R : sig exception E end = struct exception E end\n"
                  "let e5 = R.E\n"
                  "module type S = sig exception E end\n"
                  "let m = (module struct exception E end : S)\n"
                  "module U = (val m) let e6 = U.E\n"
                  "module K = functor (X : sig end) -> struct exception E end\n"
                  "module D = K (struct end) let e7 = D.E", "Foo")
        self.assertEqual([env.lookup("e%d" % i).fields[0] for i in range(1, 8)],
                         [b"Foo.F(X).E", b"Foo.F(X).N.E", b"Foo.G(X)(Y).E",
                          b"E", b"Foo.R.E", b"E", b"Foo.K(X).E"])
        # predefined exceptions
        nf = run("let v = Not_found").lookup("v")
        self.assertEqual(nf.fields, [b"Not_found", -7])

    def test_uncaught(self):
        """Same output and exit status as ocamlc-compiled programs."""
        cases = [
            ('exception E of int * string * float\n'
             'let () = print_string "out"; raise (E (1, "s", 1.0))',
             b"out", 'Fatal error: exception Foo.E(1, "s", _)\n'),
            ("let () = match 1 with 2 -> ()", b"",
             'Fatal error: exception Match_failure("foo.ml", 1, 9)\n'),
            ('let () = failwith "x y"', b"",
             'Fatal error: exception Failure("x y")\n'),
        ]
        root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        with tempfile.TemporaryDirectory() as tmp:
            for source, out, err in cases:
                with open(os.path.join(tmp, "foo.ml"), "w") as f:
                    f.write(source)
                proc = subprocess.run(
                    [sys.executable, "-m", "camlpyrun", "foo.ml"], cwd=tmp,
                    env=dict(os.environ, PYTHONPATH=root),
                    capture_output=True)
                self.assertEqual((proc.returncode, proc.stdout,
                                  proc.stderr.decode()), (2, out, err))


class TestRecursiveValues(unittest.TestCase):

    def test_cyclic_list(self):
        env = run("let rec l = 1 :: 2 :: l")
        l = env.lookup("l")
        self.assertIs(l.fields[1].fields[1], l)

    def test_mixed(self):
        env = run("let rec f () = Lazy.force x and x = lazy (g 1) "
                  "and g n = n + 1\nlet r = f ()")
        self.assertEqual(env.lookup("r"), 2)


class TestUnits(unittest.TestCase):

    def test_exception_names_and_interfaces(self):
        with tempfile.TemporaryDirectory() as tmp:
            def write(name, text):
                with open(os.path.join(tmp, name), "w") as f:
                    f.write(text)
            write("shapes.ml", "exception Bad\nlet hidden = 1\nlet v = 2")
            write("shapes.mli", "exception Bad\nval v : int")
            write("main.ml", "let e = Shapes.Bad")
            program = Program(STDLIB)
            program.link_stdlib([])
            shapes = program.load(os.path.join(tmp, "shapes.ml"))
            # (exceptions are also in their own namespace, see
            # eval.EXCEPTION)
            self.assertEqual(sorted(shapes.vars),
                             ["constructor Bad", "exception Bad", "v"])
            main = program.load(os.path.join(tmp, "main.ml"))
            self.assertEqual(main.vars["e"].fields[0], b"Shapes.Bad")


class TestMatchFailureLocations(unittest.TestCase):
    """Locations reported by Match_failure, as observed with ocamlc 5.5.2
    (see also tests/019_match_failure.ml)."""

    def check(self, source, line, col):
        with self.assertRaises(OCamlException) as cm:
            run(source)
        self.assertEqual(format_exception(cm.exception.value),
                         'Match_failure("_none_", %d, %d)' % (line, col))

    def test_function(self):
        self.check("let f = function 1 -> ()\nlet () = f 2", 1, 8)
        self.check("let () = ignore (((function 2 -> ())) 1)", 1, 19)
        self.check("let () = (fun x -> function 3 -> ()) 1 2", 1, 19)

    def test_match(self):
        # the location includes the outermost parentheses or begin
        self.check("let () = (match 3 with 1 -> ())", 1, 9)
        self.check("let () =   match 3 with 1 -> ()", 1, 11)
        self.check("let () = ignore (begin match 1 with 2 -> () end)", 1, 16)
        self.check("let () = ignore ( (* c *) (match 1 with 2 -> ()))", 1, 16)

    def test_let(self):
        # a single binding: the whole let; several: the pattern
        self.check("let () = let (Some x) = None in x", 1, 9)
        self.check("let () = ignore (let (Some x) = None and y = 1 in x)",
                   1, 21)
        self.check("let (Some x) = None", 1, 4)
        self.check("  let a = 1 and (Some x) = None", 1, 16)

    def test_parameters(self):
        self.check("let f (Some x) = x\nlet () = f None", 1, 6)
        self.check("let g a (Some x) = x\nlet () = g 1 None", 1, 8)
        self.check("let () = (fun (Some x) -> x) None", 1, 14)
        self.check("let () = (let x = 1 in fun (Some y) -> y) None", 1, 27)


if __name__ == "__main__":
    unittest.main()
