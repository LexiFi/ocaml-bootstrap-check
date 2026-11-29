"""Unit tests for camlpyrun.lexer.

These don't need OCaml. For a much larger check against the real OCaml
lexer, see tools/compare_lexer.py.
"""

import unittest

from camlpyrun.lexer import LexError, tokenize


def toks(text):
    """The tokens of `text` (without EOF), as compact strings."""
    out = []
    for t in tokenize(text)[:-1]:
        out.append(t.kind if t.value is None else "%s %s" % (t.kind, t.value))
    return out


class TestLexer(unittest.TestCase):

    def check(self, text, expected):
        self.assertEqual(toks(text), expected)

    def check_error(self, text):
        with self.assertRaises(LexError):
            tokenize(text)

    def test_identifiers_and_keywords(self):
        self.check("let x = Foo.bar in _ _x x' if",
                   ["LET", "LIDENT x", "EQUAL", "UIDENT Foo", "DOT",
                    "LIDENT bar", "IN", "UNDERSCORE", "LIDENT _x",
                    "LIDENT x'", "IF"])
        self.check("a mod b lsl c", ["LIDENT a", "INFIXOP3 mod", "LIDENT b",
                                     "INFIXOP4 lsl", "LIDENT c"])
        self.check(r"\#let", ["LIDENT let"])
        self.check("effect", ["EFFECT"])

    def test_labels(self):
        self.check("f ~x ~y:1 ?z ?w:v ~ ?",
                   ["LIDENT f", "TILDE", "LIDENT x", "LABEL y", "INT ('1', None)",
                    "QUESTION", "LIDENT z", "OPTLABEL w", "LIDENT v",
                    "TILDE", "QUESTION"])
        self.check_error("~Foo:")
        self.check_error("~let:")

    def test_numbers(self):
        self.check("1 1_000 0x1F 0o17 0b101 1L 2n 3l",
                   ["INT ('1', None)", "INT ('1_000', None)",
                    "INT ('0x1F', None)", "INT ('0o17', None)",
                    "INT ('0b101', None)", "INT ('1', 'L')",
                    "INT ('2', 'n')", "INT ('3', 'l')"])
        self.check("1.5 1. 1e3 1.5E-3 0x1p3 1.0g",
                   ["FLOAT ('1.5', None)", "FLOAT ('1.', None)",
                    "FLOAT ('1e3', None)", "FLOAT ('1.5E-3', None)",
                    "FLOAT ('0x1p3', None)", "FLOAT ('1.0', 'g')"])
        self.check("1..2", ["FLOAT ('1.', None)", "DOT", "INT ('2', None)"])
        self.check_error("1e")
        self.check_error("12abc")

    def test_chars(self):
        self.check(r"'a' '\n' '\\' '\'' '\065' '\o101' '\x41' ' '",
                   ["CHAR a", "CHAR \n", "CHAR \\", "CHAR '", "CHAR A",
                    "CHAR A", "CHAR A", "CHAR  "])
        self.check("'a list", ["QUOTE", "LIDENT a", "LIDENT list"])
        self.check_error("''")
        self.check_error(r"'\q'")
        self.check_error(r"'\300'")

    def test_strings(self):
        self.check(r'"a\tb\"c\\" "\065\o101\x41"',
                   ["STRING ('a\\tb\"c\\\\', None)", "STRING ('AAA', None)"])
        self.check('"a\\\n    b"', ["STRING ('ab', None)"])
        self.check('"\\u{e9}"', ["STRING ('\xc3\xa9', None)"])
        self.check('"a\r\nb"', ["STRING ('a\\nb', None)"])
        self.check('"\\q"', ["STRING ('\\\\q', None)"])
        self.check("{|a\\n\"|} {foo|x|}y|bar}|foo}",
                   ["STRING ('a\\\\n\"', '')",
                    "STRING ('x|}y|bar}', 'foo')"])
        self.check("{%ext|x|} {%%ext.y foo|z|foo}",
                   ["QUOTED_STRING_EXPR ('ext', 'x', '')",
                    "QUOTED_STRING_ITEM ('ext.y', 'z', 'foo')"])
        self.check_error('"abc')
        self.check_error("{Foo|x|Foo}")

    def test_comments(self):
        self.check("a (* b (* c *) d *) e", ["LIDENT a", "LIDENT e"])
        self.check('a (* "*)" *) e', ["LIDENT a", "LIDENT e"])
        self.check("a (* {|*)|} *) e", ["LIDENT a", "LIDENT e"])
        self.check("a (* '\"' *) e", ["LIDENT a", "LIDENT e"])
        # "it's" is one identifier, so the quote does not start a char.
        self.check("a (* it's *) e", ["LIDENT a", "LIDENT e"])
        self.check("a (** doc *) (*) e *) f", ["LIDENT a", "LIDENT f"])
        self.check_error("(* a")
        self.check_error('(* " *)')

    def test_operators(self):
        self.check("a >>= b |> c @@ d ** e",
                   ["LIDENT a", "INFIXOP0 >>=", "LIDENT b", "INFIXOP0 |>",
                    "LIDENT c", "INFIXOP1 @@", "LIDENT d", "INFIXOP4 **",
                    "LIDENT e"])
        self.check("x := !y :: [] != <> == ||",
                   ["LIDENT x", "COLONEQUAL", "BANG", "LIDENT y",
                    "COLONCOLON", "LBRACKET", "RBRACKET", "INFIXOP0 !=",
                    "INFIXOP0 <>", "INFIXOP0 ==", "BARBAR"])
        self.check("+ +. - -. -> +=", ["PLUS", "PLUSDOT", "MINUS", "MINUSDOT",
                                       "MINUSGREATER", "PLUSEQ"])
        self.check("!! ~- ?? % %% * */",
                   ["PREFIXOP !!", "PREFIXOP ~-", "PREFIXOP ??", "PERCENT",
                    "INFIXOP3 %%", "STAR", "INFIXOP3 */"])
        self.check("a.%(b) a.(b)",
                   ["LIDENT a", "DOTOP %", "LPAREN", "LIDENT b", "RPAREN",
                    "LIDENT a", "DOT", "LPAREN", "LIDENT b", "RPAREN"])
        self.check("let* x and+ y let*&", ["LETOP let*", "LIDENT x",
                                           "ANDOP and+", "LIDENT y",
                                           "LETOP let*&"])
        self.check("x #= y #x", ["LIDENT x", "HASHOP #=", "LIDENT y",
                                 "HASH", "LIDENT x"])
        self.check("[| |] [< [> >] {< >} [@ [@@ [@@@ [% [%%",
                   ["LBRACKETBAR", "BARRBRACKET", "LBRACKETLESS",
                    "LBRACKETGREATER", "GREATERRBRACKET", "LBRACELESS",
                    "GREATERRBRACE", "LBRACKETAT", "LBRACKETATAT",
                    "LBRACKETATATAT", "LBRACKETPERCENT",
                    "LBRACKETPERCENTPERCENT"])
        # "*)" outside a comment is a STAR followed by ")".
        self.check("( *)", ["LPAREN", "STAR", "RPAREN"])
        self.check_error("a .~ b")

    def test_positions(self):
        ts = tokenize("let x =\n  (* \n *) 42\n")
        self.assertEqual([(t.kind, t.line, t.col) for t in ts],
                         [("LET", 1, 0), ("LIDENT", 1, 4), ("EQUAL", 1, 6),
                          ("INT", 3, 4), ("EOF", 4, 0)])

    def test_line_directive(self):
        ts = tokenize('a\n# 10 "foo.ml"\nb #c\n')
        self.assertEqual([(t.kind, t.file, t.line) for t in ts],
                         [("LIDENT", "_none_", 1), ("LIDENT", "foo.ml", 10),
                          ("HASH", "foo.ml", 10), ("LIDENT", "foo.ml", 10),
                          ("EOF", "foo.ml", 11)])


if __name__ == "__main__":
    unittest.main()
