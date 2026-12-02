"""OCaml parser: recursive descent, with precedence climbing for infix
operators.

The grammar follows parsing/parser.mly; precedences and associativities are
those of the tables in the OCaml manual. For expressions, from loosest to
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
    application, constructor application  left
    !... ~... (prefix)

Expressions starting with a keyword (let, fun, if, ...) may appear wherever
an operand is expected, e.g. `x + let y = 1 in y` or `f @@ fun x -> x`; they
then extend as far to the right as possible.

For patterns, from loosest to tightest:

    as
    |                               left
    ,
    ::                              right
    constructor application

Type expressions are parsed (to know where they end) and then dropped.
Attributes ([@...], [@@...], [@@@...]) are skipped.

Besides building the syntax tree, the parser records what it can see of
types, for the disambiguation of constructors and record fields (there is
no type checker, see disambiguate.py): the other constructors of the cases
of a match (record_siblings), exception cases (mark_exception_cases), type
annotations (annotate), the module M of `M.f C` (application_hints), and
the type constructors of the arguments of constructors and of the fields of
records (type_name). See "Hints for disambiguation" at the end.

The entry points are parse_implementation and parse_interface.
"""

import math

from . import syntax as S
from .lexer import tokenize
from .values import (BoxedInt, Int32, Int64, Nativeint, ocaml_string,
                     parse_intnat, wrap)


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
    "COLONCOLON": (5, True),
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
    "INT", "FLOAT", "CHAR", "STRING", "TRUE", "FALSE", "LIDENT", "UIDENT",
    "LPAREN", "BEGIN", "LBRACKET", "LBRACE", "BACKQUOTE", "PREFIXOP", "BANG",
    "LBRACKETBAR", "WHILE", "FOR", "LBRACKETPERCENT", "OBJECT",
}

# Tokens starting a labelled argument (`~l`, `~l:e`, `?l`, `?l:e`), or a
# labelled parameter.
LABEL_START = {"LABEL", "OPTLABEL", "TILDE", "QUESTION"}

# Prefix keywords of applications (they cannot start an argument).
APPLICATION_KEYWORDS = {"ASSERT", "LAZY"}

# Keywords starting an expression that extends as far right as possible.
KEYWORD_EXPR_START = {"LET", "FUN", "FUNCTION", "MATCH", "TRY", "IF",
                      "LETOP"}

# Tokens that can start a simple pattern (e.g. a function parameter).
SIMPLE_PATTERN_START = {
    "UNDERSCORE", "LIDENT", "UIDENT", "LPAREN", "LBRACKET", "LBRACE",
    "BACKQUOTE", "INT", "FLOAT", "CHAR", "STRING", "TRUE", "FALSE", "MINUS",
    "PLUS", "LBRACKETBAR", "HASH",
}

# Brackets, for skipping balanced token sequences (attributes, and some
# type expressions).
OPENING_BRACKETS = {
    "LBRACKET", "LBRACKETBAR", "LBRACKETLESS", "LBRACKETGREATER",
    "LBRACKETAT", "LBRACKETATAT", "LBRACKETATATAT", "LBRACKETPERCENT",
    "LBRACKETPERCENTPERCENT", "LPAREN", "LBRACE", "LBRACELESS", "BEGIN",
    "STRUCT", "SIG", "OBJECT",
}
CLOSING_BRACKETS = {
    "RBRACKET", "BARRBRACKET", "GREATERRBRACKET", "RPAREN", "RBRACE",
    "GREATERRBRACE", "END",
}

# Tokens that can appear before a type parameter: variance and injectivity
# annotations (+ - ! +! -! !+ !-).
VARIANCE_TOKENS = {"PLUS", "MINUS", "BANG", "PREFIXOP", "INFIXOP2"}

# Indexing: brackets after a DOTOP, the suffix of the operator's name, and
# the closing bracket.
INDEX_BRACKETS = {"LPAREN": "()", "LBRACKET": "[]", "LBRACE": "{}"}
INDEX_CLOSING = {"LPAREN": "RPAREN", "LBRACKET": "RBRACKET",
                 "LBRACE": "RBRACE"}



# Name of the parameter introduced by `function`; it cannot clash with
# a real identifier since it contains a space.
FUNCTION_PARAM = "function arg"


def location(tok):
    return (tok.file, tok.line, tok.col)


class Parser:

    def __init__(self, tokens, file):
        self.type_head = None   # see parse_annotation
        self.tokens = tokens
        # The file parsed. (The tokens have the file given by line
        # directives, if any: that is the file of locations, while type
        # declarations need the real one, see TypeDecl.)
        self.file = file
        self.pos = 0

    # -- token helpers --------------------------------------------------------

    def relocate(self, node, opening):
        """Give `node` (in parentheses, or begin ... end) the location of
        the parentheses, from `opening` to the closing one, the token just
        read (see the docstring of syntax.py): for an identifier, its start
        and end columns (__LOC__ and the like), otherwise its start."""
        closing = self.tokens[self.pos - 1]
        if type(node) is S.Var:
            node.loc = (opening.file, opening.line, opening.col,
                        closing.end_col)
        elif hasattr(node, "loc"):
            node.loc = location(opening)
        return node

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

    def parse_semi_list(self, parse_item, closing):
        """`item; ...; item [;]` up to the token `closing` (read): the
        items."""
        items = []
        while self.kind() != closing:
            items.append(parse_item())
            if not self.accept("SEMI"):
                break
        self.expect(closing)
        return items

    def skip_balanced(self):
        """Skip an opening bracket and everything up to the matching closing
        bracket."""
        depth = 0
        while True:
            tok = self.advance()
            if tok.kind in OPENING_BRACKETS:
                depth += 1
            elif tok.kind in CLOSING_BRACKETS:
                depth -= 1
                if depth == 0:
                    return
            elif tok.kind == "EOF":
                self.error("unbalanced brackets")

    def skip_attributes(self):
        """Skip attributes `[@...]` (of an expression, a pattern, a
        type...)."""
        while self.kind() == "LBRACKETAT":
            self.skip_balanced()

    def attribute_name(self):
        """At `[@...` or `[@@...`: the (dotted) name of the attribute."""
        names, i = [], 1
        while self.kind(i) in ("LIDENT", "UIDENT"):
            names.append(self.peek(i).value)
            if self.kind(i + 1) != "DOT":
                break
            i += 2
        return ".".join(names)

    def skip_item_attributes(self):
        """Skip attributes `[@@...]` (of an item of a structure or
        signature)."""
        while self.kind() == "LBRACKETATAT":
            self.skip_balanced()

    def parse_ident(self):
        tok = self.advance()
        if tok.kind not in ("UIDENT", "LIDENT"):
            self.pos -= 1
            self.error("expected an identifier")
        return tok.value

    def at_operator_in_parens(self):
        """Are we at `op )`, after a `(`? (as in `( + )` or `( .%() )`)"""
        if self.kind() == "DOTOP" and self.kind(1) in INDEX_BRACKETS:
            return True
        return self.kind() in OPERATOR_NAMES and self.kind(1) == "RPAREN"

    def parse_operator_in_parens(self):
        """`op )` after a `(`: return the name of the operator."""
        tok = self.advance()
        if tok.kind == "DOTOP":
            # ( .%() ), ( .%[]<- )...
            name = "." + tok.value + INDEX_BRACKETS[self.kind()]
            self.expect(INDEX_CLOSING[self.advance().kind])
            if self.accept("LESSMINUS"):
                name += "<-"
            self.expect("RPAREN")
            return name
        self.expect("RPAREN")
        return operator_name(tok)

    # -- structures -----------------------------------------------------------

    def parse_structure(self, end="EOF"):
        """Structure items, up to the token `end` (not consumed): a whole
        implementation file, or the contents of `struct ... end`."""
        items = []
        while True:
            while self.accept("SEMISEMI"):
                pass
            if self.kind() == end:
                return items
            items.append(self.parse_structure_item())

    def parse_structure_item(self):
        k = self.kind()
        if k == "LBRACKETATATAT":
            # A floating attribute: an item that does nothing.
            self.skip_balanced()
            return S.SEval(S.Construct("()", None))
        if k == "TYPE":
            self.advance()
            extension = self.try_parse_type_extension()
            if extension is not None:
                return extension
            return S.SType(self.parse_type_declarations())
        if k == "EXTERNAL":
            self.advance()
            self.skip_attributes()
            if self.accept("LPAREN"):
                name = self.parse_operator_in_parens()
            else:
                name = self.expect("LIDENT").value
            self.expect("COLON")
            params = self.parse_poly_type()
            self.expect("EQUAL")
            prim = self.expect("STRING").value[0]   # the bytecode primitive
            while self.accept("STRING"):
                pass
            self.skip_item_attributes()
            return S.SExternal(name, params, prim)
        if k == "EXCEPTION":
            self.advance()
            self.skip_attributes()
            decl = self.parse_constructor_declaration()
            alias = None
            if self.accept("EQUAL"):
                alias = self.parse_constructor_path()
            self.skip_item_attributes()
            return S.SException(decl, alias)
        if k == "MODULE" and self.kind(1) == "TYPE":
            self.advance()
            self.advance()
            name = self.parse_ident()
            mtype = self.parse_module_type() if self.accept("EQUAL") else None
            self.skip_item_attributes()
            return S.SModuleType(name, mtype)
        if k == "MODULE" and self.kind(1) == "REC":
            self.advance()
            self.advance()
            bindings = []
            while True:
                name = self.expect("UIDENT").value
                self.expect("COLON")
                mtype = self.parse_module_type()
                self.expect("EQUAL")
                mexpr = self.parse_module_expr()
                self.skip_item_attributes()
                bindings.append((name, mtype, mexpr))
                if not self.accept("AND"):
                    return S.SRecModules(bindings)
        if k == "MODULE" and self.kind(1) in ("UIDENT", "UNDERSCORE"):
            # (module _ = M: evaluated for its effects, bound to no name)
            self.advance()
            name = self.advance().value or "_"
            mexpr = self.parse_module_binding_body("EQUAL")
            self.skip_item_attributes()
            return S.SModule(name, mexpr)
        if k in ("OPEN", "INCLUDE"):
            self.advance()
            self.accept("BANG")             # open! M
            self.skip_attributes()
            mexpr = self.parse_module_expr()
            self.skip_item_attributes()
            return S.SOpen(mexpr) if k == "OPEN" else S.SInclude(mexpr)
        if k == "LET" and self.kind(1) not in ("EXCEPTION", "MODULE", "OPEN"):
            let = self.advance()
            self.skip_attributes()
            rec = bool(self.accept("REC"))
            bindings = self.parse_let_bindings()
            if self.accept("IN"):
                # Not a definition after all: `let ... in ...` expression.
                body = self.parse_seq_expr()
                return S.SEval(S.Let(rec, bindings, body, location(let)))
            return S.SLet(rec, bindings)
        return S.SEval(self.parse_seq_expr())

    # -- expressions ----------------------------------------------------------

    def parse_seq_expr(self):
        """`e1; e2; ...` (a trailing `;` is allowed)."""
        e = self.parse_expr()
        if self.accept("SEMI") and self.starts_expr():
            return S.Sequence(e, self.parse_seq_expr())
        return e

    def starts_expr(self):
        k = self.kind()
        return (k in SIMPLE_EXPR_START or k in KEYWORD_EXPR_START
                or k in APPLICATION_KEYWORDS
                or k in ("MINUS", "MINUSDOT", "PLUS", "PLUSDOT"))

    def parse_expr(self):
        """An expression without `;` at the top: `:=`, `<-` and below."""
        lhs = self.parse_tuple()
        if self.kind() == "COLONEQUAL":
            self.advance()
            rhs = self.parse_expr()
            return S.Apply(S.Var(":="), [lhs, rhs])
        if self.kind() == "LESSMINUS":
            tok = self.advance()
            rhs = self.parse_expr()
            if type(lhs) is S.Field:
                return S.SetField(lhs.expr, lhs.name, rhs)
            if (type(lhs) is S.Apply and type(lhs.func) is S.Var
                    and is_index_getter(lhs.func)):
                return S.Apply(index_setter(lhs.func), lhs.args + [rhs])
            raise ParseError("invalid left-hand side for <-", tok)
        return lhs

    def parse_tuple(self):
        """`e1, ..., en` (or just e1)."""
        items = [self.parse_tuple_component()]
        while self.accept("COMMA"):
            items.append(self.parse_tuple_component())
        return items[0] if len(items) == 1 else S.Tuple(items)

    def parse_tuple_component(self):
        """A component of a tuple. Components of labelled tuples (`~x`,
        `~x:e`) are ordinary components at run time: labels are dropped
        (the compiler sources write them in the order of the type)."""
        k = self.kind()
        if k == "LABEL":
            self.advance()
            return self.parse_binary(0)
        if k == "TILDE" and self.kind(1) in ("LIDENT", "LPAREN"):
            return self.parse_labelled_arg()[1]
        return self.parse_binary(0)

    def parse_binary(self, min_prec):
        """Precedence climbing over BINARY_OPERATORS."""
        lhs = self.parse_unary()
        while True:
            self.skip_attributes()          # `expr [@attr]`
            tok = self.peek()
            info = BINARY_OPERATORS.get(tok.kind)
            if info is None or info[0] < min_prec:
                return lhs
            prec, right = info
            self.advance()
            rhs = self.parse_binary(prec if right else prec + 1)
            if tok.kind == "COLONCOLON":
                lhs = S.Construct("::", S.Tuple([lhs, rhs]))
            else:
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
        k = self.kind()
        if k == "UIDENT":
            head = self.parse_uident_expr()
            if type(head) is S.Construct:
                # Constructor application: `C arg` takes one simple
                # expression.
                if self.kind() in SIMPLE_EXPR_START:
                    head.arg = self.parse_simple_expr()
            else:
                head = self.parse_postfix(head)
        elif k in APPLICATION_KEYWORDS:
            tok = self.advance()
            arg = self.parse_simple_expr()
            if k == "ASSERT":
                return S.Assert(arg, location(tok))
            return S.Lazy(arg)
        elif self.kind() == "BACKQUOTE":
            tag = self.parse_variant_tag()
            arg = None
            if self.kind() in SIMPLE_EXPR_START:
                arg = self.parse_simple_expr()
            head = S.Variant(tag, arg)
        else:
            head = self.parse_simple_expr()
        args, labels = [], []
        while True:
            k = self.kind()
            if k in SIMPLE_EXPR_START:
                labels.append("")
                args.append(self.parse_simple_expr())
            elif k in LABEL_START:
                label, arg = self.parse_labelled_arg()
                labels.append(label)
                args.append(arg)
            else:
                break
        if args:
            labels = application_hints(head, args, labels)
            if all(label == "" for label in labels):
                labels = None
            return S.Apply(head, args, labels)
        return head

    def parse_labelled_arg(self):
        """`~l`, `~l:e`, `~(l : t)`, `?l`, `?l:e`, `?(l : t)`: return the
        label ("~l" or "?l") and the expression."""
        tok = self.advance()
        prefix = "~" if tok.kind in ("LABEL", "TILDE") else "?"
        if tok.kind in ("LABEL", "OPTLABEL"):
            return prefix + tok.value, self.parse_simple_expr()
        name = self.parse_punned_label()
        return prefix + name, S.Var(name)

    def parse_punned_label(self):
        """After `~` or `?`: `x` or `(x : t)`; returns x."""
        if not self.accept("LPAREN"):
            return self.expect("LIDENT").value
        name = self.expect("LIDENT").value
        if self.accept("COLON"):
            self.parse_core_type()
        self.expect("RPAREN")
        return name

    def parse_variant_tag(self):
        """`` `Name ``: return the name."""
        self.expect("BACKQUOTE")
        tok = self.advance()
        if tok.kind not in ("UIDENT", "LIDENT"):
            self.pos -= 1
            self.error("expected a polymorphic variant tag")
        return tok.value

    def parse_simple_expr(self):
        """A simple expression, followed by any number of field accesses
        `e.f` and indexing operations `e.(i)`, `e.[i]`, `e.%(i)`."""
        return self.parse_postfix(self.parse_simple_expr_base())

    def parse_postfix(self, e):
        """Field accesses and indexing operations after `e`."""
        while True:
            k, k1 = self.kind(), self.kind(1)
            if k == "DOT" and k1 in ("LIDENT", "UIDENT") and \
                    self.at_field_label(1):
                self.advance()
                where = location(self.peek())
                e = S.Field(e, self.parse_field_label(), where)
            elif k == "DOT" and k1 in ("LPAREN", "LBRACKET"):
                self.advance()
                module = "Array" if k1 == "LPAREN" else "String"
                e = S.Apply(S.Var("get", (module,)), [e, self.parse_index()])
            elif k == "DOTOP" and k1 in INDEX_BRACKETS:
                # user-defined indexing operator, e.g. .%() or .%{}
                op = self.advance().value
                name = "." + op + INDEX_BRACKETS[k1]
                e = S.Apply(S.Var(name), [e, self.parse_index()])
            elif k == "DOT" and self.at_qualified_index_operator():
                # the same, from a module: e.M.%(i), e.M.N.%[i]
                self.advance()
                path = [self.advance().value]
                while self.kind() == "DOT":
                    self.advance()
                    path.append(self.advance().value)
                op = self.advance().value
                name = "." + op + INDEX_BRACKETS[self.kind()]
                e = S.Apply(S.Var(name, tuple(path)),
                            [e, self.parse_index()])
            else:
                return e

    def parse_index(self):
        """`(e)`, `[e]` or `{e}` after a dot."""
        close = INDEX_CLOSING[self.advance().kind]
        e = self.parse_seq_expr()
        self.expect(close)
        return e

    def at_qualified_index_operator(self):
        """At `.M.N.%(`? (`.M` is lexed DOT UIDENT, `.%` DOTOP)"""
        i = 1
        while self.kind(i) == "UIDENT":
            if self.kind(i + 1) == "DOTOP":
                return self.kind(i + 2) in INDEX_BRACKETS
            if self.kind(i + 1) != "DOT":
                return False
            i += 2
        return False

    def at_field_label(self, i=0):
        """Is there a field label `f` or `M.N.f` at offset i?"""
        while self.kind(i) == "UIDENT" and self.kind(i + 1) == "DOT":
            i += 2
        return self.kind(i) == "LIDENT"

    def parse_field_label(self):
        """`f` or `M.N.f`: return the (dotted) name."""
        names = []
        while self.kind() == "UIDENT":
            names.append(self.advance().value)
            self.expect("DOT")
        names.append(self.expect("LIDENT").value)
        return ".".join(names)

    def parse_uident_expr(self):
        """At an uppercase identifier: a constructor `M.C` (returned as a
        Construct without argument), a value `M.x` or `M.( + )`, or a local
        open `M.(e)`, `M.[e]`, `M.{e}`, `M.[|e|]`."""
        first = self.expect("UIDENT")
        names = [first.value]
        while self.kind() == "DOT":
            k1 = self.kind(1)
            if k1 == "UIDENT":
                self.advance()
                names.append(self.advance().value)
            elif k1 == "LIDENT":
                self.advance()
                tok = self.advance()
                return S.Var(tok.value, tuple(names),
                             (tok.file, tok.line, tok.col, tok.end_col))
            elif k1 == "LPAREN":
                self.advance()
                lparen = self.advance()
                if self.at_operator_in_parens():
                    return S.Var(self.parse_operator_in_parens(),
                                 tuple(names))
                if self.accept("RPAREN"):
                    body = S.Construct("()", None)
                else:
                    body = self.parse_seq_expr()
                    if self.accept("COLON"):
                        self.parse_core_type()
                    self.expect("RPAREN")
                return S.LetOpen(S.MPath(tuple(names)),
                                 self.relocate(body, lparen))
            elif k1 in ("LBRACKET", "LBRACE", "LBRACKETBAR"):
                self.advance()
                return S.LetOpen(S.MPath(tuple(names)),
                                 self.parse_simple_expr_base())
            else:
                break
        return S.Construct(".".join(names), None, location(first))

    def parse_simple_expr_base(self):
        tok = self.advance()
        k = tok.kind
        if k in ("INT", "FLOAT", "CHAR", "STRING"):
            return S.Const(self.constant(tok))
        if k == "TRUE":
            return S.Construct("true", None)
        if k == "FALSE":
            return S.Construct("false", None)
        if k == "LIDENT":
            return S.Var(tok.value, None,
                         (tok.file, tok.line, tok.col, tok.end_col))
        if k == "UIDENT":
            self.pos -= 1
            return self.parse_uident_expr()
        if k == "BACKQUOTE":
            self.pos -= 1
            return S.Variant(self.parse_variant_tag(), None)
        if k == "OBJECT":
            vals = []
            while not self.accept("END"):
                if not self.accept("VAL"):
                    self.error("only objects with instance variables and no "
                               "methods are supported")
                self.accept("MUTABLE")
                self.expect("LIDENT")
                self.expect("EQUAL")
                vals.append(self.parse_seq_expr())
            return S.Object(vals)
        if k == "LBRACKETPERCENT":
            name = self.parse_mtype_path()
            if name == ("extension_constructor",):
                constructor = self.parse_constructor_path()
                self.expect("RBRACKET")
                return S.ExtensionConstructor(constructor)
            if name != ("atomic", "loc"):
                raise ParseError("unsupported extension %s" % ".".join(name),
                                 tok)
            e = self.parse_seq_expr()
            self.expect("RBRACKET")
            if type(e) is not S.Field:
                raise ParseError("[%atomic.loc] expects a field", tok)
            return S.AtomicLoc(e.expr, e.name)
        if k == "LBRACKETBAR":
            return S.Array(self.parse_semi_list(self.parse_expr,
                                                "BARRBRACKET"))
        if k == "WHILE":
            cond = self.parse_seq_expr()
            self.expect("DO")
            body = self.parse_seq_expr()
            self.expect("DONE")
            return S.While(cond, body)
        if k == "FOR":
            var = None if self.accept("UNDERSCORE") else \
                self.expect("LIDENT").value
            self.expect("EQUAL")
            start = self.parse_seq_expr()
            upward = self.advance()
            if upward.kind not in ("TO", "DOWNTO"):
                raise ParseError("expected to or downto", upward)
            stop = self.parse_seq_expr()
            self.expect("DO")
            body = self.parse_seq_expr()
            self.expect("DONE")
            return S.For(var, start, stop, upward.kind == "TO", body)
        if k in ("PREFIXOP", "BANG"):
            # binds tighter than field access and indexing: !r.f is (!r).f
            arg = self.parse_simple_expr_base()
            return S.Apply(S.Var(operator_name(tok)), [arg])
        if k == "BEGIN":
            if self.accept("END"):
                return S.Construct("()", None)
            e = self.parse_seq_expr()
            self.expect("END")
            return self.relocate(e, tok)
        if k == "LPAREN":
            if self.accept("RPAREN"):
                return S.Construct("()", None)
            if self.at_operator_in_parens():
                return S.Var(self.parse_operator_in_parens())
            if self.accept("MODULE"):
                # (module M), (module M : S): a first-class module
                mexpr = self.parse_module_expr()
                if self.accept("COLON"):
                    mexpr = S.MConstraint(mexpr, self.parse_package_type())
                self.expect("RPAREN")
                return S.Pack(mexpr)
            e = self.parse_seq_expr()
            # Type constraints and coercions: (e : t), (e :> t), (e : t :> u)
            if self.accept("COLON"):
                annotate(e, self.parse_annotation())
            if self.accept("COLONGREATER"):
                self.parse_core_type()
            self.expect("RPAREN")
            return self.relocate(e, tok)
        if k == "LBRACE":
            return self.parse_record_expr()
        if k == "LBRACKET":
            return list_expr(self.parse_semi_list(self.parse_expr,
                                                  "RBRACKET"))
        self.pos -= 1
        self.error()

    def parse_record_expr(self):
        """After `{`: `f1 = e1; ...}` or `e with f1 = e1; ...}`. A field
        without `= e` stands for `f = f` (punning)."""
        base = None
        i = 0
        while self.kind(i) == "UIDENT" and self.kind(i + 1) == "DOT":
            i += 2
        if not (self.kind(i) == "LIDENT" and
                self.kind(i + 1) in ("EQUAL", "SEMI", "RBRACE", "COLON")):
            base = self.parse_simple_expr()
            self.expect("WITH")
        fields = []
        while self.kind() != "RBRACE":
            name = self.parse_field_label()
            if self.accept("COLON"):
                self.parse_core_type()
            if self.accept("EQUAL"):
                value = self.parse_expr()
            else:
                value = S.Var(name.split(".")[-1])
            fields.append((name, value))
            if not self.accept("SEMI"):
                break
        self.expect("RBRACE")
        if not fields:
            self.error("expected a record field")
        return S.Record(fields, base)

    def constant(self, tok):
        """The value of an INT, FLOAT, CHAR or STRING token."""
        k = tok.kind
        if k == "INT":
            lit, modifier = tok.value
            if modifier is not None:
                if modifier not in BOXED_INT_MODIFIERS:
                    raise ParseError("unknown modifier in integer literal",
                                     tok)
                n = boxed_int_of_literal(lit, BOXED_INT_MODIFIERS[modifier])
                if n is None:
                    raise ParseError("integer literal exceeds the range of "
                                     "representable integers", tok)
                return n
            n = int_of_literal(lit)
            if n is None:
                raise ParseError("integer literal exceeds the range of "
                                 "representable integers", tok)
            return n
        if k == "FLOAT":
            lit, modifier = tok.value
            if modifier is not None:
                raise ParseError("unknown modifier in float literal", tok)
            return float_of_literal(lit)
        if k == "CHAR":
            return ord(tok.value)
        return ocaml_string(tok.value[0])

    def parse_keyword_expr(self):
        tok = self.advance()
        k = tok.kind
        self.skip_attributes()              # e.g. let[@inline] ...
        if k == "LET":
            if self.accept("MODULE"):
                name = "_" if self.accept("UNDERSCORE") else \
                    self.expect("UIDENT").value
                mexpr = self.parse_module_binding_body("EQUAL")
                self.expect("IN")
                return S.LetModule(name, mexpr, self.parse_seq_expr())
            if self.accept("OPEN"):
                self.accept("BANG")
                mexpr = self.parse_module_expr()
                self.expect("IN")
                return S.LetOpen(mexpr, self.parse_seq_expr())
            if self.accept("EXCEPTION"):
                decl = self.parse_constructor_declaration()
                self.expect("IN")
                return S.LetException(decl, self.parse_seq_expr())
            rec = bool(self.accept("REC"))
            bindings = self.parse_let_bindings()
            self.expect("IN")
            body = self.parse_seq_expr()
            return S.Let(rec, bindings, body, location(tok))
        if k == "LETOP":
            # let* p1 = e1 and* p2 = e2 in body is
            # ( let* ) (( and* ) e1 e2) (fun (p1, p2) -> body), except that,
            # as in ocamlc (Translcore.transl_letop), e1 is evaluated before
            # e2: let left = e1 in let right = e2 in ( and* ) left right
            pat, e = self.parse_letop_binding()
            while self.kind() == "ANDOP":
                op = self.advance().value
                pat2, e2 = self.parse_letop_binding()
                pat = S.PTuple([pat, pat2], pat.loc)
                left, right = "letop left", "letop right"   # can't clash
                e = S.Let(False, [S.Binding(S.PVar(left), e)], S.Let(
                    False, [S.Binding(S.PVar(right), e2)],
                    S.Apply(S.Var(op), [S.Var(left), S.Var(right)])))
            self.expect("IN")
            body = self.parse_seq_expr()
            fun = S.Fun([S.Param("", False, pat)], body)
            return S.Apply(S.Var(tok.value), [e, fun])
        if k == "FUN":
            start = self.pos
            params = self.parse_params()
            if self.pos == start:
                self.error("expected a parameter")
            if self.accept("COLON"):        # fun x : t -> e
                self.parse_app_type()
            self.expect("MINUSGREATER")
            return make_fun(params, self.parse_seq_expr())
        if k == "FUNCTION":
            cases = self.parse_cases()
            match = S.Match(S.Var(FUNCTION_PARAM), cases, location(tok))
            return S.Fun([S.Param("", False, S.PVar(FUNCTION_PARAM))], match)
        if k == "MATCH":
            scrutinee = self.parse_seq_expr()
            self.expect("WITH")
            cases, exn_cases = split_exception_cases(self.parse_cases())
            mark_exception_cases(exn_cases or [])
            return S.Match(scrutinee, cases, location(tok), exn_cases)
        if k == "TRY":
            body = self.parse_seq_expr()
            self.expect("WITH")
            return S.Try(body, mark_exception_cases(self.parse_cases()))
        if k == "IF":
            cond = self.parse_seq_expr()
            self.expect("THEN")
            then_ = self.parse_expr()
            else_ = self.parse_expr() if self.accept("ELSE") else None
            return S.If(cond, then_, else_)
        self.pos -= 1
        self.error()

    # -- let bindings, match cases, function parameters -----------------------

    def parse_letop_binding(self):
        """`p [: t] = e`, or `x` (for `x = x`), after let* or and*."""
        pat = self.parse_pattern()
        self.parse_optional_type_annotation()
        if not self.accept("EQUAL"):
            if type(pat) is not S.PVar:
                self.error("expected =")
            return pat, S.Var(pat.name)
        return pat, self.parse_seq_expr()

    def parse_cases(self):
        """`[|] p1 [when g1] -> e1 | ... | pn [when gn] -> en`"""
        self.accept("BAR")
        cases = [self.parse_case()]
        while self.accept("BAR"):
            cases.append(self.parse_case())
        record_siblings(cases)
        return cases

    def parse_case(self):
        pat = self.parse_pattern()
        guard = self.parse_seq_expr() if self.accept("WHEN") else None
        arrow = self.expect("MINUSGREATER")
        if self.kind() == "DOT":
            # A refutation case `p -> .`: the type checker proved that no
            # value matches p; it is never reached.
            self.advance()
            return S.Case(pat, guard, S.Assert(S.Construct("false", None),
                                               location(arrow)))
        return S.Case(pat, guard, self.parse_seq_expr())

    def parse_let_bindings(self):
        """`b1 and b2 and ...` after `let [rec]`."""
        bindings = [self.parse_let_binding()]
        while self.accept("AND"):
            self.skip_attributes()          # and[@attr] ...
            bindings.append(self.parse_let_binding())
        return bindings

    def parse_let_binding(self):
        """`pat [: t] = e` or `f p1 ... pn [: t] = e` (sugar for
        `f = fun p1 ... pn -> e`)."""
        pat = self.parse_pattern()
        if isinstance(pat, S.PVar) and self.kind() not in ("EQUAL", "COLON"):
            params = self.parse_params()
            typ = self.parse_optional_type_annotation()
            self.expect("EQUAL")
            body = self.parse_seq_expr()
            annotate(body, typ)
            binding = S.Binding(pat, make_fun(params, body))
        else:
            typ = self.parse_optional_type_annotation()
            self.expect("EQUAL")
            binding = S.Binding(pat, self.parse_seq_expr())
            annotate(binding.expr, typ)
        self.skip_item_attributes()
        return binding

    def parse_optional_type_annotation(self):
        """`: t`, `: 'a. t`, `: type a. t`, `:> t` or `: t :> u`, if present;
        returns the head of t (see parse_annotation)."""
        head = None
        if self.accept("COLON"):
            if self.accept("TYPE"):
                while self.accept("LIDENT"):
                    pass
                self.expect("DOT")
                self.parse_core_type()
            else:
                self.parse_poly_type()
            head = self.type_head
        if self.accept("COLONGREATER"):
            self.parse_core_type()
        return head

    def parse_params(self):
        """Function parameters, as many as there are: a list of Param.
        Locally abstract types `(type a b)` are skipped."""
        params = []
        while True:
            k = self.kind()
            if k == "LPAREN" and self.kind(1) == "TYPE":
                self.skip_balanced()
            elif k in SIMPLE_PATTERN_START:
                params.append(S.Param("", False, self.parse_simple_pattern()))
            elif k in LABEL_START:
                params.append(self.parse_labelled_param())
            else:
                return params

    def parse_labelled_param(self):
        """`~l`, `~l:p`, `~(l : t)`, `?l`, `?l:p`, `?(l [: t] [= e])`,
        `?l:(p [: t] [= e])`."""
        tok = self.advance()
        optional = tok.kind in ("OPTLABEL", "QUESTION")
        if tok.kind in ("LABEL", "OPTLABEL"):
            label = tok.value
            if optional and self.kind() == "LPAREN":
                # ?l:(p = e) : the parentheses may hold a default
                lparen = self.advance()
                pat = self.parse_pattern()
                if self.accept("COLON"):
                    self.parse_core_type()
                default = self.parse_expr() if self.accept("EQUAL") else None
                self.expect("RPAREN")
                return S.Param(label, True, self.relocate(pat, lparen),
                               default)
            return S.Param(label, optional, self.parse_simple_pattern())
        if self.kind() == "LPAREN":
            # ~(x : t), ?(x : t = e)
            lparen = self.advance()
            name_tok = self.expect("LIDENT")
            if self.accept("COLON"):
                self.parse_core_type()
            default = None
            if optional and self.accept("EQUAL"):
                default = self.parse_expr()
            self.expect("RPAREN")
            pat = S.PVar(name_tok.value, location(lparen))
            return S.Param(name_tok.value, optional, pat, default)
        name_tok = self.expect("LIDENT")
        return S.Param(name_tok.value, optional,
                       S.PVar(name_tok.value, location(name_tok)))

    # -- patterns -------------------------------------------------------------

    def parse_pattern(self):
        """A full pattern: `as` and below."""
        start = self.peek()
        p = self.parse_or_pattern()
        while self.accept("AS"):
            name = self.expect("LIDENT").value
            p = S.PAlias(p, name, location(start))
            # The alias may be the left operand of a looser operator:
            # `p as x :: l`, `p as x, q`, `p as x | q`.
            while True:
                if self.accept("COLONCOLON"):
                    tail = self.parse_cons_pattern()
                    p = S.PConstruct("::", S.PTuple([p, tail]),
                                     location(start))
                elif self.accept("COMMA"):
                    p = S.PTuple([p] + self.parse_tuple_pattern_items(),
                                 location(start))
                elif self.accept("BAR"):
                    p = S.POr(p, self.parse_tuple_pattern(), location(start))
                else:
                    break
        return p

    def parse_or_pattern(self):
        start = self.peek()
        p = self.parse_tuple_pattern()
        while self.accept("BAR"):
            p = S.POr(p, self.parse_tuple_pattern(), location(start))
        return p

    def parse_tuple_pattern(self):
        start = self.peek()
        p = self.parse_tuple_pattern_component()
        if self.accept("COMMA"):
            return S.PTuple([p] + self.parse_tuple_pattern_items(),
                            location(start))
        return p

    def parse_tuple_pattern_items(self):
        """The patterns after the first comma of a tuple pattern."""
        items = [self.parse_tuple_pattern_component()]
        while self.accept("COMMA"):
            items.append(self.parse_tuple_pattern_component())
        return items

    def parse_tuple_pattern_component(self):
        """A component of a tuple pattern; labels of labelled tuples
        (`~x`, `~x:p`, `~(x : t)`) are dropped, see parse_tuple_component."""
        k = self.kind()
        if k == "LABEL":
            self.advance()
            return self.parse_cons_pattern()
        if k == "TILDE":
            tok = self.advance()
            return S.PVar(self.parse_punned_label(), location(tok))
        if k == "DOTDOT":
            self.error("open labelled tuple patterns are not supported")
        return self.parse_cons_pattern()

    def parse_cons_pattern(self):
        start = self.peek()
        p = self.parse_constructor_pattern()
        if self.accept("COLONCOLON"):
            tail = self.parse_cons_pattern()
            return S.PConstruct("::", S.PTuple([p, tail]), location(start))
        return p

    def at_constructor_argument(self):
        return self.kind() in SIMPLE_PATTERN_START or self.kind() == "LAZY"

    def parse_constructor_pattern(self):
        """Constructor applications. As in OCaml, the argument of a
        constructor may itself be a constructor application:
        `Some Right x` is `Some (Right x)`."""
        if self.kind() == "EXCEPTION":
            tok = self.advance()
            return S.PException(self.parse_constructor_pattern(),
                                location(tok))
        if self.kind() == "LAZY":
            tok = self.advance()
            return S.PLazy(self.parse_simple_pattern(), location(tok))
        if self.kind() == "UIDENT" and not self.at_pattern_local_open():
            tok = self.peek()
            name = self.parse_constructor_path()
            arg = None
            if self.at_constructor_argument():
                arg = self.parse_constructor_pattern()
            return S.PConstruct(name, arg, location(tok))
        if self.kind() == "BACKQUOTE":
            tok = self.peek()
            tag = self.parse_variant_tag()
            arg = None
            if self.at_constructor_argument():
                arg = self.parse_constructor_pattern()
            return S.PVariant(tag, arg, location(tok))
        return self.parse_simple_pattern()

    def at_pattern_local_open(self):
        """Are we at `M.N.(`, `M.N.{`, `M.N.[` or `M.N.[|` in a pattern?"""
        i = 0
        while self.kind(i) == "UIDENT" and self.kind(i + 1) == "DOT":
            if self.kind(i + 2) in ("LPAREN", "LBRACE", "LBRACKET",
                                    "LBRACKETBAR"):
                return True
            i += 2
        return False

    def parse_simple_pattern(self):
        tok = self.advance()
        k = tok.kind
        loc = location(tok)
        if k == "UNDERSCORE":
            return S.PAny(loc)
        if k == "LIDENT":
            return S.PVar(tok.value, loc)
        if k == "UIDENT":
            self.pos -= 1
            if self.at_pattern_local_open():
                names = []
                while self.kind() == "UIDENT":
                    names.append(self.advance().value)
                    self.expect("DOT")
                return S.PLocalOpen(S.MPath(tuple(names)),
                                    self.parse_simple_pattern(), loc)
            return S.PConstruct(self.parse_constructor_path(), None, loc)
        if k == "HASH":
            names = [self.parse_ident()]
            while self.accept("DOT"):
                names.append(self.parse_ident())
            return S.PType(tuple(names), loc)
        if k == "BACKQUOTE":
            self.pos -= 1
            return S.PVariant(self.parse_variant_tag(), None, loc)
        if k == "LBRACKETBAR":
            return S.PArray(self.parse_semi_list(self.parse_pattern,
                                                 "BARRBRACKET"), loc)
        if k == "LBRACE":
            return self.parse_record_pattern(loc)
        if k == "TRUE":
            return S.PConstruct("true", None, loc)
        if k == "FALSE":
            return S.PConstruct("false", None, loc)
        if k in ("INT", "FLOAT", "CHAR", "STRING"):
            value = self.constant(tok)
            if k == "CHAR" and self.accept("DOTDOT"):
                high = self.expect("CHAR")
                return S.PRange(value, ord(high.value), loc)
            return S.PConst(value, loc)
        if k in ("MINUS", "PLUS") and self.kind() in ("INT", "FLOAT"):
            value = self.constant(self.advance())
            return S.PConst(negate(value) if k == "MINUS" else value, loc)
        if k == "LPAREN":
            if self.accept("RPAREN"):
                return S.PConstruct("()", None, loc)
            if self.at_operator_in_parens():
                return S.PVar(self.parse_operator_in_parens(), loc)
            if self.accept("MODULE"):
                # (module M), (module M : S)
                name = None if self.accept("UNDERSCORE") else \
                    self.expect("UIDENT").value
                if self.accept("COLON"):
                    self.parse_package_type()
                self.expect("RPAREN")
                return S.PUnpack(name, loc)
            p = self.parse_pattern()
            if self.accept("COLON"):        # (p : t)
                annotate_pattern(p, self.parse_annotation())
            self.expect("RPAREN")
            return self.relocate(p, tok)
        if k == "LBRACKET":
            return list_pattern(self.parse_semi_list(self.parse_pattern,
                                                     "RBRACKET"), loc)
        self.pos -= 1
        self.error("expected a pattern")

    def parse_record_pattern(self, loc):
        """After `{`: `f1 = p1; ...; fn [= pn] [; _] }`."""
        fields = []
        while self.kind() != "RBRACE":
            if self.accept("UNDERSCORE"):
                pass
            else:
                tok = self.peek()
                name = self.parse_field_label()
                if self.accept("COLON"):
                    self.parse_core_type()
                if self.accept("EQUAL"):
                    p = self.parse_pattern()
                else:
                    p = S.PVar(name.split(".")[-1], location(tok))
                fields.append((name, p))
            if not self.accept("SEMI"):
                break
        self.expect("RBRACE")
        return S.PRecord(fields, loc)

    # -- type expressions (parsed and dropped) --------------------------------
    # The functions parsing types return the parameters of the type, as
    # given by its arrows (for `external`): a list of (label, optional).
    # They also leave in self.type_head the path of the type constructor
    # of the type parsed, if any (for annotations: see parse_annotation).

    def parse_poly_type(self):
        """A type, possibly with explicit polymorphism: `'a 'b. t`."""
        self.skip_type_binder()
        return self.parse_core_type()

    def skip_type_binder(self):
        """Skip `'a 'b.` (explicit polymorphism), if there."""
        i = 0
        while self.kind(i) == "QUOTE" and self.kind(i + 1) in ("LIDENT",
                                                               "UIDENT"):
            i += 2
        if i > 0 and self.kind(i) == "DOT":
            self.pos += i + 1

    def parse_core_type(self):
        """`t as 'a` and below."""
        params = self.parse_arrow_type()
        while self.accept("AS"):
            self.expect("QUOTE")
            self.advance()
        return params

    def parse_annotation(self):
        """A type in an annotation (`e : t`): the path of its head type
        constructor if it is a type constructor (applied), e.g. ("M", "t")
        for `int M.t`, else None (see annotate)."""
        self.parse_core_type()
        return self.type_head

    def parse_arrow_type(self):
        """`[label:] t1 -> t2` (right associative) and below."""
        label, optional = "", False
        if self.kind() == "LIDENT" and self.kind(1) == "COLON":
            label = self.advance().value
            self.advance()
        elif self.kind() == "OPTLABEL":
            label, optional = self.advance().value, True
        elif (self.kind() == "QUESTION" and self.kind(1) == "LIDENT"
              and self.kind(2) == "COLON"):
            self.advance()
            label, optional = self.advance().value, True
            self.advance()
        params = self.parse_tuple_type()
        if self.accept("MINUSGREATER"):
            params = [(label, optional)] + self.parse_arrow_type()
            self.type_head = None
            return params
        if optional:
            self.error("expected ->")
        # (`l:t1 * t2` without arrow: a labelled tuple type)
        return params

    def parse_tuple_type(self):
        """`t1 * ... * tn`"""
        params = self.parse_app_type()
        while self.accept("STAR"):
            if self.kind() == "LIDENT" and self.kind(1) == "COLON":
                self.advance()          # a label of a labelled tuple type
                self.advance()
            self.parse_app_type()
            params = []
            self.type_head = None
        return params

    def parse_app_type(self):
        """An atomic type followed by type constructors: `int list option`."""
        params = self.parse_atom_type()
        while True:
            self.skip_attributes()
            if self.kind() in ("LIDENT", "UIDENT"):
                self.type_head = self.parse_type_path()
            elif self.kind() == "HASH":
                self.advance()
                self.parse_type_path()
                self.type_head = None
            else:
                return params
            params = []

    def parse_type_path(self):
        """`t`, `M.t`, `M.N.t`, `M(N).t`: returns the path as a tuple of
        names (None for a path with a functor application)."""
        names = []
        while self.kind() == "UIDENT":
            names.append(self.advance().value)
            if self.kind() == "LPAREN":
                self.skip_balanced()        # functor application
                names.append(None)
            self.expect("DOT")
        names.append(self.expect("LIDENT").value)
        return None if None in names else tuple(names)

    def parse_atom_type(self):
        """A type variable, `_`, a type constructor, `(t)`, a polymorphic
        variant or object type..."""
        k = self.kind()
        self.type_head = None
        if k == "QUOTE":
            self.advance()
            self.advance()
        elif k == "UNDERSCORE":
            self.advance()
        elif k == "LPAREN":
            if self.kind(1) == "MODULE":
                self.skip_balanced()        # (module S with type ...)
                return []
            self.advance()
            # `(a -> b)`: the parentheses don't count, `t -> (a -> b)` has
            # arity 2
            params = self.parse_poly_type()
            while self.accept("COMMA"):
                self.parse_core_type()
                params = []
                self.type_head = None
            self.expect("RPAREN")
            return params
        elif k in ("LIDENT", "UIDENT"):
            self.type_head = self.parse_type_path()
        elif k == "HASH":
            self.advance()
            self.parse_type_path()
        elif k in ("LBRACKET", "LBRACKETGREATER", "LBRACKETLESS",
                   "LBRACKETPERCENT"):
            self.skip_balanced()            # polymorphic variant types
        elif k == "LESS":
            self.skip_object_type()
        else:
            self.error("expected a type")
        return []

    def skip_object_type(self):
        """`< m1 : t1; ...; .. >`"""
        self.expect("LESS")
        depth = 1
        while depth > 0:
            tok = self.advance()
            if tok.kind == "LESS":
                depth += 1
            elif tok.kind == "GREATER":
                depth -= 1
            elif tok.kind == "EOF":
                self.error("unterminated object type")

    # -- type declarations ----------------------------------------------------

    def parse_type_declarations(self):
        """After `type`: `[nonrec] decl and ... and decl`."""
        self.skip_attributes()
        self.accept("NONREC")
        decls = [self.parse_type_declaration()]
        while self.accept("AND"):
            self.skip_attributes()
            decls.append(self.parse_type_declaration())
        return decls

    def parse_type_declaration(self):
        self.parse_type_params()
        tok = self.expect("LIDENT")
        decl = S.TypeDecl(tok.value, file=self.file)
        if self.accept("EQUAL") or self.accept("COLONEQUAL"):
            self.accept("PRIVATE")
            if not self.parse_type_representation(decl):
                # A type abbreviation, possibly followed by a representation:
                # type t = M.t = A | B
                decl.variant = self.parse_manifest()
                if self.accept("EQUAL"):
                    self.accept("PRIVATE")
                    if not self.parse_type_representation(decl):
                        self.error("expected a type representation")
        while self.accept("CONSTRAINT"):
            self.parse_core_type()
            self.expect("EQUAL")
            self.parse_core_type()
        while self.kind() == "LBRACKETATAT":
            if self.attribute_name() in ("unboxed", "ocaml.unboxed"):
                decl.unboxed = True
            self.skip_balanced()
        return decl

    def parse_manifest(self):
        """The type in `type t = <type>`. For `#t` patterns, returns what it
        tells about the tags of t: (tags, paths of included types) for a
        polymorphic variant type `[ `A | `B of int | u ]` or an
        abbreviation `[params] M.u`; otherwise None."""
        start = self.pos
        if self.kind() in ("LBRACKET", "LBRACKETGREATER", "LBRACKETLESS"):
            variant = self.parse_polymorphic_variant_type()
            if self.kind() not in ("LIDENT", "UIDENT", "STAR", "MINUSGREATER",
                                   "AS", "HASH"):
                return variant
            self.pos = start    # e.g. [`A] t: an application
        self.parse_core_type()
        # an abbreviation: [params] path
        path = type_name(self.tokens[start:self.pos])
        return None if path is None else ([], [path])

    def parse_polymorphic_variant_type(self):
        """`[ ... ]`, `[> ... ]`, `[< ... [> `A ...] ]`: returns (tags,
        paths of included types)."""
        self.advance()
        tags, includes = [], []
        while self.kind() not in ("RBRACKET", "EOF"):
            if self.accept("BAR") or self.accept("GREATER"):
                continue
            if self.kind() == "BACKQUOTE":
                tags.append(self.parse_variant_tag())
                if self.accept("OF"):
                    self.accept("AMPERSAND")
                    self.parse_core_type()
                    while self.accept("AMPERSAND"):
                        self.parse_core_type()
                self.skip_attributes()
            else:
                variant = self.parse_manifest()
                if variant is not None:
                    tags += variant[0]
                    includes += variant[1]
        self.expect("RBRACKET")
        return tags, includes

    def try_parse_type_extension(self):
        """After `type`: `[params] path += [private] C1 | ... | Cn`, if that
        is what follows; otherwise return None without consuming anything."""
        start = self.pos
        self.parse_type_params()
        if self.kind() in ("LIDENT", "UIDENT"):
            self.parse_type_path()
            if self.accept("PLUSEQ"):
                self.accept("PRIVATE")
                decls = self.parse_constructor_declarations()
                self.skip_item_attributes()
                return S.STypeExtension(decls)
        self.pos = start
        return None

    def parse_constructor_path(self):
        """`C` or `M.N.C`: return the name, with dots."""
        names = [self.expect("UIDENT").value]
        while self.kind() == "DOT" and self.kind(1) == "UIDENT":
            self.advance()
            names.append(self.advance().value)
        return ".".join(names)

    def parse_type_params(self):
        """`'a`, `_`, `+'a`, `('a, -'b)` or nothing."""
        def param():
            while self.kind() in VARIANCE_TOKENS:
                self.advance()
            if self.accept("UNDERSCORE"):
                return
            self.expect("QUOTE")
            self.advance()
        if self.kind() == "LPAREN":
            self.advance()
            param()
            while self.accept("COMMA"):
                param()
            self.expect("RPAREN")
        elif self.kind() in VARIANCE_TOKENS | {"QUOTE", "UNDERSCORE"}:
            param()

    def parse_type_representation(self, decl):
        """A variant, record or extensible (`..`) type, if there is one;
        fills `decl` and returns True. Otherwise returns False."""
        k = self.kind()
        if (k == "BAR" or k in ("TRUE", "FALSE")
                or k == "UIDENT" and self.kind(1) != "DOT"
                or k == "LBRACKET" and self.kind(1) == "RBRACKET"
                or k == "LPAREN" and self.kind(1) in ("COLONCOLON", "RPAREN")):
            decl.constructors = self.parse_constructor_declarations()
            return True
        if k == "LBRACE":
            decl.fields = self.parse_record_declaration()
            return True
        if k == "DOTDOT":
            self.advance()
            decl.constructors = []
            return True
        return False

    def parse_constructor_declarations(self):
        self.accept("BAR")
        decls = [self.parse_constructor_declaration()]
        while self.accept("BAR"):
            decls.append(self.parse_constructor_declaration())
        return decls

    def parse_constructor_declaration(self):
        """`C`, `C of t1 * ... * tn`, `C of { fields }`, `C : t1 * ... -> t`"""
        tok = self.advance()
        if tok.kind == "UIDENT":
            name = tok.value
        elif tok.kind in ("TRUE", "FALSE"):
            name = tok.kind.lower()
        elif tok.kind == "LBRACKET":
            self.expect("RBRACKET")
            name = "[]"
        elif tok.kind == "LPAREN" and self.accept("RPAREN"):
            name = "()"
        elif tok.kind == "LPAREN":
            self.expect("COLONCOLON")
            self.expect("RPAREN")
            name = "::"
        else:
            self.pos -= 1
            self.error("expected a constructor")
        self.skip_attributes()
        decl = S.ConstructorDecl(name, 0)
        if self.accept("OF"):
            self.parse_constructor_arguments(decl)
        elif self.accept("COLON"):
            # GADT syntax: C : [ 'a. ] args -> result, or C : result
            self.skip_type_binder()
            self.parse_constructor_arguments(decl)
            if self.accept("MINUSGREATER"):
                self.parse_core_type()
            else:
                decl.arity, decl.record = 0, None   # it was the result type
        self.skip_attributes()
        return decl

    def parse_constructor_arguments(self, decl):
        """`t1 * ... * tn` or `{ fields }`: sets decl.arity (and record)."""
        if self.kind() == "LBRACE":
            decl.record = self.parse_record_declaration()
            decl.arity = len(decl.record)
            return
        decl.arg_types = []
        while True:
            start = self.pos
            self.parse_app_type()
            decl.arg_types.append(type_name(self.tokens[start:self.pos]))
            if not self.accept("STAR"):
                break
        decl.arity = len(decl.arg_types)

    def parse_record_declaration(self):
        """`{ [mutable] f1 : t1; ... }`: return the list of FieldDecl."""
        self.expect("LBRACE")
        fields = []
        while self.kind() != "RBRACE":
            mutable = bool(self.accept("MUTABLE"))
            name = self.expect("LIDENT").value
            self.expect("COLON")
            start = self.pos
            self.parse_poly_type()
            tokens = self.tokens[start:self.pos]
            # (a record whose fields are all floats is a float array)
            written = "".join(t.value if t.kind in ("LIDENT", "UIDENT")
                              else "." if t.kind == "DOT" else " "
                              for t in tokens)
            is_float = written in ("float", "Float.t", "Stdlib.Float.t")
            self.skip_attributes()
            fields.append(S.FieldDecl(name, mutable, is_float,
                                      type_name(tokens)))
            if not self.accept("SEMI"):
                break
            self.skip_attributes()
        self.expect("RBRACE")
        return fields

    # -- module expressions ---------------------------------------------------

    def parse_module_binding_body(self, sep):
        """After `module M` (or `let module M`): `(X : S) ... [: mtype] =
        mexpr` (with `sep` = EQUAL). Functor parameters are sugar for
        `functor`."""
        params = self.parse_functor_params()
        mtype = self.parse_module_type() if self.accept("COLON") else None
        self.expect(sep)
        mexpr = self.parse_module_expr()
        if mtype is not None:
            mexpr = S.MConstraint(mexpr, mtype)
        return functor_expr(params, mexpr)

    def parse_functor_params(self):
        """`(X : S)`, `(_ : S)` or `()`, any number: list of (name, mtype);
        the name is None for `()`."""
        params = []
        while self.kind() == "LPAREN":
            self.advance()
            if self.accept("RPAREN"):
                params.append((None, None))
                continue
            name = "_" if self.accept("UNDERSCORE") else \
                self.expect("UIDENT").value
            self.expect("COLON")
            params.append((name, self.parse_module_type()))
            self.expect("RPAREN")
        return params

    def parse_module_expr(self):
        """`struct ... end`, `M.N`, `functor (X : S) -> mexpr`, `(mexpr)`,
        `(mexpr : mtype)`, `(val e)`, and applications `mexpr(mexpr)`."""
        tok = self.advance()
        k = tok.kind
        if k == "STRUCT":
            items = self.parse_structure("END")
            self.expect("END")
            mexpr = S.MStruct(items)
        elif k == "UIDENT":
            names = [tok.value]
            while self.kind() == "DOT" and self.kind(1) == "UIDENT":
                self.advance()
                names.append(self.advance().value)
            mexpr = S.MPath(tuple(names))
        elif k == "FUNCTOR":
            self.skip_attributes()
            params = self.parse_functor_params()
            self.expect("MINUSGREATER")
            return functor_expr(params, self.parse_module_expr())
        elif k == "LPAREN":
            if self.accept("VAL"):
                e = self.parse_expr()
                if self.accept("COLON"):
                    self.parse_package_type()
                if self.accept("COLONGREATER"):
                    self.parse_package_type()
                self.expect("RPAREN")
                mexpr = S.MUnpack(e)
            else:
                mexpr = self.parse_module_expr()
                if self.accept("COLON"):
                    mexpr = S.MConstraint(mexpr, self.parse_module_type())
                self.expect("RPAREN")
        else:
            self.pos -= 1
            self.error("expected a module expression")
        # functor applications: F(X)(Y), F()
        while self.kind() == "LPAREN":
            self.advance()
            if self.accept("RPAREN"):
                mexpr = S.MApply(mexpr, None)
                continue
            arg = self.parse_module_expr()
            if self.accept("COLON"):
                arg = S.MConstraint(arg, self.parse_module_type())
            self.expect("RPAREN")
            mexpr = S.MApply(mexpr, arg)
        self.skip_attributes()
        return mexpr

    def parse_package_type(self):
        """The type in `(module M : S)` / `(val e : S)`: a module type
        path, possibly `with type ...` constraints."""
        return self.parse_module_type()

    # -- module types and signatures ------------------------------------------

    def parse_module_type(self):
        """`functor (X : S) -> mt`, `(X : S) -> mt`, `mt -> mt`,
        `mt with ...`, `sig ... end`, `S`, `module type of mexpr`."""
        if self.accept("FUNCTOR"):
            params = self.parse_functor_params()
            self.expect("MINUSGREATER")
            return functor_type(params, self.parse_module_type())
        if self.kind() == "LPAREN" and (
                self.kind(1) == "RPAREN" or self.kind(1) in ("UIDENT",
                                                            "UNDERSCORE")
                and self.kind(2) == "COLON"):
            params = self.parse_functor_params()
            self.expect("MINUSGREATER")
            return functor_type(params, self.parse_module_type())
        mtype = self.parse_module_type_with()
        if self.accept("MINUSGREATER"):
            return S.MTFunctor(None, mtype, self.parse_module_type())
        return mtype

    def parse_module_type_with(self):
        """An atomic module type, followed by `with` constraints."""
        mtype = self.parse_module_type_atom()
        while self.accept("WITH"):
            modules = []
            while True:
                if self.accept("TYPE"):
                    self.parse_type_params()
                    self.parse_type_path()
                    if not self.accept("COLONEQUAL"):
                        self.expect("EQUAL")
                    self.accept("PRIVATE")
                    self.parse_core_type()
                    while self.accept("CONSTRAINT"):
                        self.parse_core_type()
                        self.expect("EQUAL")
                        self.parse_core_type()
                elif self.accept("MODULE"):
                    if self.accept("TYPE"):     # with module type S = mt
                        self.parse_mtype_path()
                        if not self.accept("COLONEQUAL"):
                            self.expect("EQUAL")
                        self.parse_module_type()
                    else:
                        path = self.parse_mtype_path()
                        destructive = bool(self.accept("COLONEQUAL"))
                        if not destructive:
                            self.expect("EQUAL")
                        self.parse_mtype_path()
                        modules.append((path, destructive))
                else:
                    self.error("expected a constraint")
                if not self.accept("AND"):
                    break
            mtype = S.MTWith(mtype, modules)
        self.skip_attributes()
        return mtype

    def parse_mtype_path(self):
        """`S`, `M.N.S` (possibly lowercase): the tuple of names."""
        names = [self.parse_ident()]
        while self.kind() == "DOT":
            self.advance()
            names.append(self.parse_ident())
        return tuple(names)

    def parse_module_type_atom(self):
        k = self.kind()
        if k == "SIG":
            self.advance()
            items = self.parse_signature("END")
            self.expect("END")
            return S.MTSig(items)
        if k == "MODULE" and self.kind(1) == "TYPE":
            self.advance()
            self.advance()
            self.expect("OF")
            return S.MTTypeOf(self.parse_module_expr())
        if k == "LPAREN":
            self.advance()
            mtype = self.parse_module_type()
            self.expect("RPAREN")
            return mtype
        if k in ("UIDENT", "LIDENT"):
            return S.MTPath(self.parse_mtype_path())
        self.error("expected a module type")

    def parse_signature(self, end="EOF"):
        """Signature items up to the token `end` (not consumed)."""
        items = []
        while True:
            while self.accept("SEMISEMI"):
                pass
            if self.kind() == end:
                return items
            items.extend(self.parse_signature_item())

    def parse_signature_item(self):
        """A signature item, as a list of items (several for `module rec`,
        none for substitutions and attributes)."""
        tok = self.advance()
        k = tok.kind
        self.skip_attributes()
        if k in ("VAL", "EXTERNAL"):
            if self.accept("LPAREN"):
                name = self.parse_operator_in_parens()
            else:
                name = self.expect("LIDENT").value
            self.expect("COLON")
            self.parse_poly_type()
            if k == "EXTERNAL":
                self.expect("EQUAL")
                while self.accept("STRING"):
                    pass
            self.skip_item_attributes()
            return [S.SigValue(name)]
        if k == "TYPE":
            extension = self.try_parse_type_extension()
            if extension is not None:
                return [S.SigTypeExtension(extension.decls)]
            return [S.SigType(self.parse_type_declarations())]
        if k == "EXCEPTION":
            decl = self.parse_constructor_declaration()
            self.skip_item_attributes()
            return [S.SigException(decl)]
        if k == "MODULE":
            if self.accept("TYPE"):
                name = self.parse_ident()
                mtype = None
                if self.accept("EQUAL") or self.accept("COLONEQUAL"):
                    mtype = self.parse_module_type()
                self.skip_item_attributes()
                return [S.SigModuleType(name, mtype)]
            self.accept("REC")
            items = []
            while True:
                name = self.expect("UIDENT").value
                if self.accept("COLONEQUAL"):       # module M := P
                    self.parse_mtype_path()
                    self.skip_item_attributes()
                    return []
                if self.accept("EQUAL"):            # module N = M
                    mtype = S.MTAlias(self.parse_mtype_path())
                else:
                    params = self.parse_functor_params()
                    self.expect("COLON")
                    mtype = functor_type(params, self.parse_module_type())
                self.skip_item_attributes()
                items.append(S.SigModule(name, mtype))
                if not self.accept("AND"):
                    break
            return items
        if k == "INCLUDE":
            mtype = self.parse_module_type()
            self.skip_item_attributes()
            return [S.SigInclude(mtype)]
        if k == "OPEN":
            self.accept("BANG")
            names = self.parse_mtype_path()
            self.skip_item_attributes()
            return [S.SigOpen(names)]
        if k == "LBRACKETATATAT":
            self.pos -= 1
            self.skip_balanced()
            return []
        self.pos -= 1
        self.error("unsupported signature item")


# -- Building the syntax tree -------------------------------------------------

def split_exception_cases(cases):
    """Separate the cases `| exception p -> e` of a match from the others;
    return (value cases, exception cases or None)."""
    values, exceptions = [], []
    for c in cases:
        # An or-pattern may mix both: `| exception E | () -> e`
        alternatives = or_alternatives(c.pat)
        exns = [p.pat for p in alternatives if type(p) is S.PException]
        vals = [p for p in alternatives if type(p) is not S.PException]
        if exns:
            exceptions.append(S.Case(or_pattern(exns), c.guard, c.body))
        if vals:
            values.append(S.Case(or_pattern(vals), c.guard, c.body)
                          if exns else c)
    return values, (exceptions or None)


def or_alternatives(p):
    if type(p) is S.POr:
        return or_alternatives(p.left) + or_alternatives(p.right)
    return [p]


def or_pattern(alternatives):
    p = alternatives[0]
    for q in alternatives[1:]:
        p = S.POr(p, q, p.loc)
    return p


def functor_expr(params, body):
    """`functor (X1 : S1) ... (Xn : Sn) -> body`, from the parameters."""
    for param, ptype in reversed(params):
        body = S.MFunctor(param, ptype, body)
    return body


def functor_type(params, result):
    """The module type `functor (X1 : S1) ... (Xn : Sn) -> result`."""
    for param, ptype in reversed(params):
        result = S.MTFunctor(param, ptype, result)
    return result


def list_expr(items):
    """[e1; ...; en] is e1 :: ... :: en :: []"""
    result = S.Construct("[]", None)
    for item in reversed(items):
        result = S.Construct("::", S.Tuple([item, result]))
    return result


def list_pattern(items, loc):
    """[p1; ...; pn] is p1 :: ... :: pn :: []"""
    result = S.PConstruct("[]", None, loc)
    for item in reversed(items):
        result = S.PConstruct("::", S.PTuple([item, result]), loc)
    return result


def make_fun(params, body):
    """`fun params -> body`; just `body` if there are no parameters (which
    happens with `fun (type a) -> body`)."""
    return S.Fun(params, body) if params else body


def is_index_getter(var):
    """Is the Var `var` the function `e1.(e2)` and the like stand for?
    (Array.get, String.get, or a user-defined indexing operator)"""
    if var.path in (("Array",), ("String",)) and var.name == "get":
        return True
    return (var.name.startswith(".")
            and var.name[-2:] in INDEX_BRACKETS.values())


def index_setter(var):
    """The setter for an indexing getter: `e1.(e2) <- e3` is
    `Array.set e1 e2 e3`, `e1.%(e2) <- e3` is `( .%()<- ) e1 e2 e3`."""
    if not var.name.startswith("."):
        return S.Var("set", var.path)
    return S.Var(var.name + "<-", var.path)


def operator_name(tok):
    name = OPERATOR_NAMES[tok.kind]
    return tok.value if name is None else name


def negate(value):
    """The numeric constant -value (int, float or boxed integer)."""
    if isinstance(value, BoxedInt):
        return type(value)(-value.value)
    return -value if type(value) is float else wrap(-value)


def unary_operator(kind, arg):
    """`-e`, `-.e`, `+e`, `+.e`. As in the compiler (mkuminus, mkuplus),
    the sign is folded into numeric constants."""
    if isinstance(arg, S.Const) and isinstance(arg.value, BoxedInt) and \
            kind == "MINUS":
        return S.Const(negate(arg.value))
    if isinstance(arg, S.Const) and type(arg.value) in (int, float):
        v = arg.value
        if kind == "MINUS" or kind == "MINUSDOT" and type(v) is float:
            return S.Const(negate(v))
        if kind == "PLUS" or kind == "PLUSDOT" and type(v) is float:
            return arg
    name = {"MINUS": "~-", "MINUSDOT": "~-.", "PLUS": "~+",
            "PLUSDOT": "~+."}[kind]
    return S.Apply(S.Var(name), [arg])


# -- Literals -----------------------------------------------------------------

def int_of_literal(lit):
    """The value of an integer literal, as the compiler computes it
    (Misc.Int_literal_converter.int): `max_int + 1` is accepted."""
    if lit.startswith("-"):
        return parse_intnat(lit)
    n = parse_intnat("-" + lit)
    return None if n is None else wrap(-n)


def float_of_literal(lit):
    s = lit.replace("_", "")
    if s[:2].lower() == "0x" or s[:3].lower() == "-0x":
        try:
            return float.fromhex(s)
        except OverflowError:
            # too large for a double: infinity, as in OCaml (and for
            # decimal literals, as float(s) does)
            return -math.inf if s.startswith("-") else math.inf
    return float(s)


BOXED_INT_MODIFIERS = {"l": Int32, "L": Int64, "n": Nativeint}


def boxed_int_of_literal(lit, cls):
    """The value of an int32/int64/nativeint literal (Misc.
    Int_literal_converter: -min_int is accepted), or None."""
    if lit.startswith("-"):
        n = parse_intnat(lit, cls.BITS)
    else:
        n = parse_intnat("-" + lit, cls.BITS)
        n = None if n is None else -n
    return None if n is None else cls(n)


# -- Hints for disambiguation -------------------------------------------------

def record_siblings(cases):
    """The constructors at the top of the cases of a match all have the
    type of the matched value (and those at the same position in tuples,
    the type of that component): record their names in each of them
    (PConstruct.siblings)."""
    positions = {}
    for c in cases:
        for position, p in positioned_constructors(c.pat, ()):
            positions.setdefault(position, []).append(p)
    for top in positions.values():
        siblings = frozenset(p.name.rpartition(".")[2] for p in top)
        for p in top:
            p.siblings = siblings


def positioned_constructors(pat, position):
    """The constructor patterns at the top of a pattern, or of the
    components of a tuple pattern (through `|` and `as`), with their
    position: () at the top, (i, ...) in the i-th component."""
    t = type(pat)
    if t is S.PTuple:
        return [x for i, p in enumerate(pat.items)
                for x in positioned_constructors(p, position + (i,))]
    if t is S.POr:
        return (positioned_constructors(pat.left, position)
                + positioned_constructors(pat.right, position))
    if t is S.PAlias:
        return positioned_constructors(pat.pat, position)
    return [(position, p) for p in top_constructors(pat)]


def top_constructors(pat):
    """The constructor patterns at the top of a pattern (through `|` and
    `as`)."""
    if type(pat) is S.PConstruct and pat.name not in ("::", "[]", "()",
                                                      "true", "false"):
        return [pat]
    if type(pat) is S.POr:
        return top_constructors(pat.left) + top_constructors(pat.right)
    if type(pat) is S.PAlias:
        return top_constructors(pat.pat)
    return []


def mark_exception_cases(cases):
    """The constructors at the top of the cases of an exception handler
    are exceptions (see S.EXCEPTION)."""
    for c in cases:
        for p in top_constructors(c.pat):
            p.siblings = S.EXCEPTION
    return cases


# The modules of the stdlib whose functions have labels only in their
# interface (e.g. BytesLabels.blit_string, OCaml 5.6's utf8_lexeme.ml):
# the implementation is `include Bytes`, compiled with -nolabels. The type
# checker orders the arguments as the labels of the interface, which we
# do not know: we take them in the order of the source. (Were they not in
# that order, the rebuilt compiler would differ: this cannot make a check
# succeed wrongly.)
LABELS_MODULES = {"ArrayLabels", "BytesLabels", "ListLabels", "StringLabels",
                  "FloatArrayLabels"}


def application_hints(head, args, labels):
    """For an application `head args` (with these labels): record, in the
    constructors among the arguments of `M.f`, that they may be of a type of
    M (Construct.applied_in). Returns the labels to use (see
    LABELS_MODULES)."""
    if type(head) is S.Var and head.path:
        for a in args:
            if type(a) is S.Construct:
                a.applied_in = head.path[0]
    if (type(head) is S.Var and head.path
            and head.path[0] in LABELS_MODULES
            and all(label[:1] in ("", "~") for label in labels)):
        return [""] * len(labels)
    return labels


def annotate(e, path):
    """Record the type of the expression e given by an annotation (the
    path of its head type constructor, or None): on the constructors it
    may evaluate to (they are then disambiguated by that type)."""
    if path is None:
        return
    t = type(e)
    if t is S.Construct:
        if e.annot is None:
            e.annot = path
    elif t is S.If:
        annotate(e.then_, path)
        if e.else_ is not None:
            annotate(e.else_, path)
    elif t is S.Match:
        for c in e.cases + (e.exn_cases or []):
            annotate(c.body, path)
    elif t is S.Try:
        annotate(e.body, path)
        for c in e.cases:
            annotate(c.body, path)
    elif t is S.Sequence:
        annotate(e.second, path)
    elif t in (S.Let, S.LetOpen, S.LetModule, S.LetException):
        annotate(e.body, path)


def annotate_pattern(p, path):
    """The same for a pattern."""
    if path is None:
        return
    t = type(p)
    if t is S.PConstruct or t is S.PVar:
        if p.annot is None:
            p.annot = path
    elif t is S.POr:
        annotate_pattern(p.left, path)
        annotate_pattern(p.right, path)
    elif t is S.PAlias:
        annotate_pattern(p.pat, path)


def type_name(tokens):
    """If the tokens of a type are `[params] M.N.t` (and nothing else),
    the path of the type constructor ("M", "N", "t"), else None."""
    if not tokens or tokens[-1].kind != "LIDENT" or any(
            t.kind in ("MINUSGREATER", "STAR", "AS") for t in tokens):
        return None
    names = [tokens[-1].value]
    i = len(tokens) - 2
    while i >= 1 and tokens[i].kind == "DOT" and \
            tokens[i - 1].kind == "UIDENT":
        names.insert(0, tokens[i - 1].value)
        i -= 2
    return tuple(names)


# -- Entry points -------------------------------------------------------------

def parse_implementation(text, file="_none_"):
    """Parse the contents of a .ml file."""
    return Parser(tokenize(text, file), file).parse_structure()


def parse_interface(text, file="_none_"):
    """Parse the contents of a .mli file: a list of signature items."""
    return Parser(tokenize(text, file), file).parse_signature()
