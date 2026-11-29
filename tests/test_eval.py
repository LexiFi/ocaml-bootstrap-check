"""Unit tests for the evaluator that are awkward as program tests."""

import sys
import unittest

from camlpyrun import prims
from camlpyrun.eval import Env, eval_structure
from camlpyrun.parser import parse_implementation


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


if __name__ == "__main__":
    unittest.main()
