"""Unit tests for the evaluator that are awkward as program tests."""

import sys
import unittest

from camlpyrun import prims
from camlpyrun.eval import Env, eval_structure
from camlpyrun.parser import parse_implementation
from camlpyrun.values import OCamlError


def run(source):
    """Evaluate `source`; return the final environment."""
    return eval_structure(parse_implementation(source),
                          Env(prims.prelude(), None))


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


class TestMatchFailureLocations(unittest.TestCase):
    """Locations reported by Match_failure, as observed with ocamlc 5.5.2.
    TODO (step 6): turn into a program test using try ... with."""

    def check(self, source, line, col):
        with self.assertRaises(OCamlError) as cm:
            run(source)
        self.assertEqual(str(cm.exception),
                         'exception Match_failure("_none_", %d, %d)'
                         % (line, col))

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
