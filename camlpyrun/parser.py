"""OCaml parser: recursive descent, with precedence climbing for infix
operators.

The grammar follows parsing/parser.mly; precedences and associativities are
those of the table in the OCaml manual ("Expressions"), from loosest to
tightest:

    let match fun function try      (extend as far to the right as possible)
    ;                               right
    if
    <- :=                           right
    ,
    || or                           right
    && &                            right
    =... <... >... |... &... $... !=  left
    @... ^...                       right
    ::                              right
    +... -...                       left
    *... /... %... mod land lor lxor  left
    **... lsl lsr asr               right
    - -. (prefix)
    application                     left
    !... ~... (prefix)

Expressions starting with a keyword (let, fun, if, ...) may appear wherever
an operand is expected, e.g. `x + let y = 1 in y` or `f @@ fun x -> x`; they
then extend as far to the right as possible.
"""

from . import syntax as S
from .lexer import tokenize
from .values import float_of_literal, int_of_literal, wrap


class ParseError(Exception):
    def __init__(self, message, tok):
        Exception.__init__(self, "%s:%d:%d: %s" % (tok.file, tok.line,
                                                   tok.col, message))


# Infix operators: token kind -> (precedence, right associative?).
# Higher precedence binds tighter.
BINARY_OPERATORS = {
    "OR": (1, True), "BARBAR": (1, True),
    "AMPERSAND": (2, True), "AMPERAMPER": (2, True),
    "INFIXOP0": (3, False), "EQUAL": (3, False), "LESS": (3, False),
    "GREATER": (3, False),
    "INFIXOP1": (4, True),
    # 5 is `::`, added with lists
    "INFIXOP2": (6, False), "PLUS": (6, False), "MINUS": (6, False),
    "PLUSDOT": (6, False), "MINUSDOT": (6, False), "PLUSEQ": (6, False),
    "INFIXOP3": (7, False), "STAR": (7, False), "PERCENT": (7, False),
    "INFIXOP4": (8, True),
}

# Tokens that are operators, with the name of the identifier they stand for
# (for kinds that carry their name as value, e.g. INFIXOP0, it is None).
OPERATOR_NAMES = {
    "OR": "or", "BARBAR": "||", "AMPERSAND": "&", "AMPERAMPER": "&&",
    "EQUAL": "=", "LESS": "<", "GREATER": ">", "PLUS": "+", "MINUS": "-",
    "PLUSDOT": "+.", "MINUSDOT": "-.", "PLUSEQ": "+=", "STAR": "*",
    "PERCENT": "%", "COLONEQUAL": ":=", "BANG": "!",
    "INFIXOP0": None, "INFIXOP1": None, "INFIXOP2": None, "INFIXOP3": None,
    "INFIXOP4": None, "PREFIXOP": None, "HASHOP": None, "LETOP": None,
    "ANDOP": None,
}

# Tokens that can start an argument of an application (a "simple" expr).
SIMPLE_EXPR_START = {
    "INT", "FLOAT", "CHAR", "STRING", "TRUE", "FALSE", "LIDENT", "LPAREN",
    "BEGIN", "PREFIXOP", "BANG",
}

# Keywords starting an expression that extends as far right as possible.
KEYWORD_EXPR_START = {"LET", "FUN", "IF"}


class Parser:
    def __init__(self, tokens):
        self.tokens = tokens
        self.pos = 0

    # -- token helpers ---------------------------------------------------

    def peek(self, offset=0):
        return self.tokens[min(self.pos + offset, len(self.tokens) - 1)]

    def kind(self, offset=0):
        return self.peek(offset).kind

    def advance(self):
        tok = self.tokens[self.pos]
        if tok.kind != "EOF":
            self.pos += 1
        return tok

    def accept(self, kind):
        """Consume the next token if it has the given kind."""
        if self.kind() == kind:
            return self.advance()
        return None

    def expect(self, kind):
        if self.kind() != kind:
            self.error("expected %s" % kind)
        return self.advance()

    def error(self, message=None):
        tok = self.peek()
        if message is None:
            message = "syntax error"
        raise ParseError("%s (at %r)" % (message, tok), tok)

    # -- structures ------------------------------------------------------

    def parse_structure(self):
        """A whole implementation file: a list of structure items."""
        items = []
        while True:
            while self.accept("SEMISEMI"):
                pass
            if self.kind() == "EOF":
                return items
            items.append(self.parse_structure_item())

    def parse_structure_item(self):
        if self.kind() == "LET":
            self.advance()
            rec = bool(self.accept("REC"))
            bindings = self.parse_let_bindings()
            if self.accept("IN"):
                # Not a definition after all: `let ... in ...` expression.
                body = self.parse_seq_expr()
                return S.SEval(S.Let(rec, bindings, body))
            return S.SLet(rec, bindings)
        return S.SEval(self.parse_seq_expr())

    # -- expressions -------------------------------------------------------

    def parse_seq_expr(self):
        """`e1; e2; ...` (a trailing `;` is allowed)."""
        e = self.parse_expr()
        if self.accept("SEMI") and self.starts_expr():
            return S.Sequence(e, self.parse_seq_expr())
        return e

    def starts_expr(self):
        k = self.kind()
        return (k in SIMPLE_EXPR_START or k in KEYWORD_EXPR_START
                or k in ("MINUS", "MINUSDOT", "PLUS", "PLUSDOT"))

    def parse_expr(self):
        """An expression without `;` at the top: `:=` and below."""
        lhs = self.parse_binary(0)
        if self.kind() == "COLONEQUAL":
            self.advance()
            rhs = self.parse_expr()
            return S.Apply(S.Var(":="), [lhs, rhs])
        return lhs

    def parse_binary(self, min_prec):
        """Precedence climbing over BINARY_OPERATORS."""
        lhs = self.parse_unary()
        while True:
            tok = self.peek()
            info = BINARY_OPERATORS.get(tok.kind)
            if info is None or info[0] < min_prec:
                return lhs
            prec, right = info
            self.advance()
            rhs = self.parse_binary(prec if right else prec + 1)
            lhs = S.Apply(S.Var(operator_name(tok)), [lhs, rhs])

    def parse_unary(self):
        k = self.kind()
        if k in KEYWORD_EXPR_START:
            return self.parse_keyword_expr()
        if k in ("MINUS", "MINUSDOT", "PLUS", "PLUSDOT"):
            self.advance()
            arg = self.parse_unary()
            return unary_operator(k, arg)
        return self.parse_application()

    def parse_application(self):
        head = self.parse_simple_expr()
        args = []
        while self.kind() in SIMPLE_EXPR_START:
            args.append(self.parse_simple_expr())
        if args:
            return S.Apply(head, args)
        return head

    def parse_simple_expr(self):
        tok = self.advance()
        k = tok.kind
        if k == "INT":
            return S.Const(self.int_constant(tok))
        if k == "FLOAT":
            lit, modifier = tok.value
            if modifier is not None:
                raise ParseError("unknown modifier in float literal", tok)
            return S.Const(float_of_literal(lit))
        if k == "CHAR":
            return S.Const(ord(tok.value))
        if k == "STRING":
            return S.Const(tok.value[0].encode("latin-1"))
        if k == "TRUE":
            return S.Construct("true", None)
        if k == "FALSE":
            return S.Construct("false", None)
        if k == "LIDENT":
            return S.Var(tok.value)
        if k in ("PREFIXOP", "BANG"):
            arg = self.parse_simple_expr()
            return S.Apply(S.Var(operator_name(tok)), [arg])
        if k == "BEGIN":
            if self.accept("END"):
                return S.Construct("()", None)
            e = self.parse_seq_expr()
            self.expect("END")
            return e
        if k == "LPAREN":
            if self.accept("RPAREN"):
                return S.Construct("()", None)
            if self.kind() in OPERATOR_NAMES and self.kind(1) == "RPAREN":
                op = self.advance()
                self.advance()
                return S.Var(operator_name(op))
            e = self.parse_seq_expr()
            self.expect("RPAREN")
            return e
        self.pos -= 1
        self.error()

    def int_constant(self, tok):
        lit, modifier = tok.value
        if modifier is not None:
            raise ParseError("int32/int64/nativeint literals are not "
                             "supported yet", tok)
        n = int_of_literal(lit)
        if n is None:
            raise ParseError("integer literal exceeds the range of "
                             "representable integers", tok)
        return n

    def parse_keyword_expr(self):
        tok = self.advance()
        if tok.kind == "LET":
            rec = bool(self.accept("REC"))
            bindings = self.parse_let_bindings()
            self.expect("IN")
            body = self.parse_seq_expr()
            return S.Let(rec, bindings, body)
        if tok.kind == "FUN":
            params = self.parse_params()
            if not params:
                self.error("expected a parameter")
            self.expect("MINUSGREATER")
            return S.Fun(params, self.parse_seq_expr())
        if tok.kind == "IF":
            cond = self.parse_seq_expr()
            self.expect("THEN")
            then_ = self.parse_expr()
            else_ = self.parse_expr() if self.accept("ELSE") else None
            return S.If(cond, then_, else_)
        self.pos -= 1
        self.error()

    def parse_let_bindings(self):
        """`b1 and b2 and ...` after `let [rec]`."""
        bindings = [self.parse_let_binding()]
        while self.accept("AND"):
            bindings.append(self.parse_let_binding())
        return bindings

    def parse_let_binding(self):
        """`pat = e` or `f p1 ... pn = e` (sugar for `f = fun p1 ... pn -> e`)."""
        pat = self.parse_simple_pattern()
        if isinstance(pat, S.PVar) and self.kind() != "EQUAL":
            params = self.parse_params()
            self.expect("EQUAL")
            return S.Binding(pat, S.Fun(params, self.parse_seq_expr()))
        self.expect("EQUAL")
        return S.Binding(pat, self.parse_seq_expr())

    def parse_params(self):
        """Function parameters: simple patterns, as many as there are."""
        params = []
        while self.kind() in ("UNDERSCORE", "LIDENT", "LPAREN"):
            params.append(self.parse_simple_pattern())
        return params

    # -- patterns --------------------------------------------------------

    def parse_simple_pattern(self):
        tok = self.advance()
        k = tok.kind
        if k == "UNDERSCORE":
            return S.PAny()
        if k == "LIDENT":
            return S.PVar(tok.value)
        if k == "LPAREN":
            if self.accept("RPAREN"):
                return S.PConstruct("()", None)
            if self.kind() in OPERATOR_NAMES and self.kind(1) == "RPAREN":
                op = self.advance()
                self.advance()
                return S.PVar(operator_name(op))
            p = self.parse_simple_pattern()
            self.expect("RPAREN")
            return p
        self.pos -= 1
        self.error("expected a pattern")


def operator_name(tok):
    name = OPERATOR_NAMES[tok.kind]
    return tok.value if name is None else name


def unary_operator(kind, arg):
    """`-e`, `-.e`, `+e`, `+.e`. As in the compiler (mkuminus, mkuplus),
    the sign is folded into numeric constants."""
    if isinstance(arg, S.Const) and type(arg.value) in (int, float):
        v = arg.value
        if kind == "MINUS" or kind == "MINUSDOT" and type(v) is float:
            return S.Const(-v if type(v) is float else wrap(-v))
        if kind == "PLUS" or kind == "PLUSDOT" and type(v) is float:
            return arg
    name = {"MINUS": "~-", "MINUSDOT": "~-.", "PLUS": "~+",
            "PLUSDOT": "~+."}[kind]
    return S.Apply(S.Var(name), [arg])


def parse_implementation(text, file="_none_"):
    """Parse the contents of a .ml file."""
    return Parser(tokenize(text, file)).parse_structure()
