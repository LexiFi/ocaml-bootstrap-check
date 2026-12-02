"""OCaml lexer.

This follows the token rules of the OCaml 5.5 lexer (parsing/lexer.mll) as
closely as possible, including ocamllex's "longest match, earliest rule wins
ties" behaviour. Token kinds use the same names as the compiler's parser
(LIDENT, INFIXOP0, MINUSGREATER, ...), which makes the parser easy to compare
with parsing/parser.mly.

Source files are decoded as latin-1, so each Python character stands for
exactly one byte of the file; string literal values are byte strings in the
same sense. Comments and docstrings are skipped.

Simplifications with respect to lexer.mll:
  * non-ASCII (UTF-8) identifiers are accepted but not normalised or
    validated (only Latin-9 capitals are recognised, see `is_capitalized`);
  * warnings (e.g. illegal backslash in a string) are not reported.
"""

import re
import sys


class LexError(Exception):
    def __init__(self, message, file, line, col):
        Exception.__init__(self, "%s:%d:%d: %s" % (file, line, col, message))


class Token:
    """A token. `value` depends on `kind`:

    LIDENT, UIDENT, LABEL, OPTLABEL, operators   the name (a str)
    INT, FLOAT        (literal, modifier): modifier is a 1-char str or None
    CHAR              a 1-char str
    STRING            (contents, delimiter): delimiter is None for "..."
    QUOTED_STRING_EXPR, QUOTED_STRING_ITEM   (extension id, contents, delim)
    anything else     None
    """

    __slots__ = ("kind", "value", "file", "line", "col", "end_col")

    def __init__(self, kind, value, file, line, col, end_col=None):
        self.kind = kind
        self.value = value
        self.file = file
        self.line = line
        self.col = col
        self.end_col = end_col      # column after the token (same line)

    def __repr__(self):
        if self.value is None:
            return self.kind
        return "%s(%r)" % (self.kind, self.value)


KEYWORDS = {
    "and": "AND", "as": "AS", "assert": "ASSERT", "begin": "BEGIN",
    "class": "CLASS", "constraint": "CONSTRAINT", "do": "DO", "done": "DONE",
    "downto": "DOWNTO", "effect": "EFFECT", "else": "ELSE", "end": "END",
    "exception": "EXCEPTION", "external": "EXTERNAL", "false": "FALSE",
    "for": "FOR", "fun": "FUN", "function": "FUNCTION", "functor": "FUNCTOR",
    "if": "IF", "in": "IN", "include": "INCLUDE", "inherit": "INHERIT",
    "initializer": "INITIALIZER", "lazy": "LAZY", "let": "LET",
    "match": "MATCH", "method": "METHOD", "module": "MODULE",
    "mutable": "MUTABLE", "new": "NEW", "nonrec": "NONREC",
    "object": "OBJECT", "of": "OF", "open": "OPEN", "or": "OR",
    "private": "PRIVATE", "rec": "REC", "sig": "SIG", "struct": "STRUCT",
    "then": "THEN", "to": "TO", "true": "TRUE", "try": "TRY", "type": "TYPE",
    "val": "VAL", "virtual": "VIRTUAL", "when": "WHEN", "while": "WHILE",
    "with": "WITH",
}

# Keywords that are lexed as infix operators.
KEYWORD_OPERATORS = {
    "lor": "INFIXOP3", "lxor": "INFIXOP3", "mod": "INFIXOP3",
    "land": "INFIXOP3", "lsl": "INFIXOP4", "lsr": "INFIXOP4",
    "asr": "INFIXOP4",
}

# Character classes, as in lexer.mll.
NEWLINE = r"\r*\n"
LOWERCASE = r"[a-z_]"
IDENTSTART = r"[A-Za-z_]"
IDENTCHAR = r"[A-Za-z_'0-9]"
UTF8 = r"[\xc0-\xff][\x80-\xbf]*"
IDENTSTART_EXT = "(?:%s|%s)" % (IDENTSTART, UTF8)
IDENTCHAR_EXT = "(?:%s|%s)" % (IDENTCHAR, UTF8)
IDENT_EXT = IDENTSTART_EXT + IDENTCHAR_EXT + "*"
DELIM_EXT = "(?:[a-zA-Z_]|%s)*" % UTF8
EXTATTRIDENT = r"%s(?:\.%s)*" % (IDENT_EXT, IDENT_EXT)
SYMBOLCHAR = r"[!$%&*+\-./:<=>?@^|~]"
DOTSYMBOLCHAR = r"[!$%&*+\-/:=>?@^|]"
SYMBOLCHAR_OR_HASH = r"[!$%&*+\-./:<=>?@^|~#]"
KWDOPCHAR = r"[$&*+\-/<=>@^|]"
BLANK = r"[ \t\f]"

INT_LITERAL = (r"(?:0[xX][0-9A-Fa-f][0-9A-Fa-f_]*"
               r"|0[oO][0-7][0-7_]*"
               r"|0[bB][01][01_]*"
               r"|[0-9][0-9_]*)")
FLOAT_LITERAL = (r"(?:0[xX][0-9A-Fa-f][0-9A-Fa-f_]*"
                 r"(?:\.[0-9A-Fa-f_]*)?(?:[pP][+-]?[0-9][0-9_]*)?"
                 r"|[0-9][0-9_]*(?:\.[0-9_]*)?(?:[eE][+-]?[0-9][0-9_]*)?)")
LITERAL_MODIFIER = r"[G-Zg-z]"

RE_BLANKS = re.compile(BLANK + "+")
RE_NEWLINE = re.compile(NEWLINE)
RE_IDENT = re.compile(IDENT_EXT)
RE_IDENTCHAR = re.compile(IDENTCHAR)
RE_LETOP = re.compile(r"(?:let|and)%s%s*" % (KWDOPCHAR, DOTSYMBOLCHAR))
RE_RAW_IDENT = re.compile(r"\\#(%s)" % IDENT_EXT)
RE_INT = re.compile(INT_LITERAL + "(%s)?" % LITERAL_MODIFIER)
RE_FLOAT = re.compile(FLOAT_LITERAL + "(%s)?" % LITERAL_MODIFIER)
RE_QUOTED_START = re.compile(r"\{(%s)\|" % DELIM_EXT)
RE_QUOTED_EXT_START = re.compile(
    r"\{(%%%%?)(%s)(?:\||%s+(%s)\|)" % (EXTATTRIDENT, BLANK, DELIM_EXT))
RE_COMMENT_QUOTED_START = re.compile(
    r"\{(?:%%%%?%s%s*)?(%s)\|" % (EXTATTRIDENT, BLANK, DELIM_EXT))
RE_DIRECTIVE = re.compile(
    r'[ \t]*([0-9]+)[ \t]*"([^\n\r"]*)"[^\n\r]*')

# Character literals, tried at a quote; longest match wins.
RE_CHAR = re.compile(
    r"'(?:(%s)|([^\\'\n\r])|\\([\\'\"ntbr ])|\\([0-9]{3})|\\o([0-7]{3})"
    r"|\\x([0-9a-fA-F]{2}))'" % NEWLINE)
RE_BAD_CHAR_ESCAPE = re.compile(r"'(\\[^#])")

# Escapes inside string literals.
RE_STRING_ESCAPE = re.compile(
    r"\\(?:(%s)([ \t]*)|([\\'\"ntbr ])|([0-9]{3})|o([0-7]{3})"
    r"|x([0-9a-fA-F]{2})|u\{([0-9a-fA-F]+)\})" % NEWLINE)

# Fixed symbolic tokens. When one of these and a pattern of SYMBOL_PATTERNS
# match the same length, the fixed token wins (as in lexer.mll, where these
# rules come first).
FIXED_SYMBOLS = {
    "&": "AMPERSAND", "&&": "AMPERAMPER", "`": "BACKQUOTE",
    "(": "LPAREN", ")": "RPAREN", "*": "STAR", ",": "COMMA",
    "->": "MINUSGREATER", ".": "DOT", "..": "DOTDOT", ":": "COLON",
    "::": "COLONCOLON", ":=": "COLONEQUAL", ":>": "COLONGREATER",
    ";": "SEMI", ";;": "SEMISEMI", "<": "LESS", "<-": "LESSMINUS",
    "=": "EQUAL", "[": "LBRACKET", "[|": "LBRACKETBAR",
    "[<": "LBRACKETLESS", "[>": "LBRACKETGREATER", "]": "RBRACKET",
    "{": "LBRACE", "{<": "LBRACELESS", "|": "BAR", "||": "BARBAR",
    "|]": "BARRBRACKET", ">": "GREATER", ">]": "GREATERRBRACKET",
    "}": "RBRACE", ">}": "GREATERRBRACE", "[@": "LBRACKETAT",
    "[@@": "LBRACKETATAT", "[@@@": "LBRACKETATATAT",
    "[%": "LBRACKETPERCENT", "[%%": "LBRACKETPERCENTPERCENT", "!": "BANG",
    "!=": "INFIXOP0", "+": "PLUS", "+.": "PLUSDOT", "+=": "PLUSEQ",
    "-": "MINUS", "-.": "MINUSDOT", "%": "PERCENT", "~": "TILDE",
    "?": "QUESTION", "#": "HASH",
    "*)": "STAR",       # special: only the '*' is consumed
    ".~": None,         # special: reserved for MetaOCaml
}
MAX_FIXED_LENGTH = max(len(s) for s in FIXED_SYMBOLS)

# Symbolic token patterns, in the order of lexer.mll. Among these, the longest
# match wins, and the first one listed wins ties.
SYMBOL_PATTERNS = [
    (re.compile(r"~(%s%s*):" % (IDENTSTART, IDENTCHAR)), "LABEL"),
    (re.compile(r"~\\#(%s):" % IDENT_EXT), "LABEL"),
    (re.compile(r"\?(%s%s*):" % (LOWERCASE, IDENTCHAR)), "OPTLABEL"),
    (re.compile(r"\?\\#(%s):" % IDENT_EXT), "OPTLABEL"),
    (re.compile(r"\.(%s%s*)" % (DOTSYMBOLCHAR, SYMBOLCHAR)), "DOTOP"),
    (re.compile(r"!%s+" % SYMBOLCHAR_OR_HASH), "PREFIXOP"),
    (re.compile(r"[~?]%s+" % SYMBOLCHAR_OR_HASH), "PREFIXOP"),
    (re.compile(r"[=<>|&$]%s*" % SYMBOLCHAR), "INFIXOP0"),
    (re.compile(r"[@^]%s*" % SYMBOLCHAR), "INFIXOP1"),
    (re.compile(r"[+\-]%s*" % SYMBOLCHAR), "INFIXOP2"),
    (re.compile(r"\*\*%s*" % SYMBOLCHAR), "INFIXOP4"),
    (re.compile(r"[*/%%]%s*" % SYMBOLCHAR), "INFIXOP3"),
    (re.compile(r"#%s+" % SYMBOLCHAR_OR_HASH), "HASHOP"),
]

MAX_INT = 2**62 - 1     # max_int on 64-bit platforms

CHAR_FOR_BACKSLASH = {"n": "\n", "r": "\r", "b": "\b", "t": "\t"}


# Non-ASCII capital letters allowed in identifiers (Latin-9, as in the
# compiler's Misc.Utf8_lexeme).
LATIN9_CAPITALS = (set(range(0xC0, 0xDF)) - {0xD7}) | {
    0x160, 0x17D, 0x152, 0x178, 0x1E9E}


def is_capitalized(name):
    """Does the identifier `name` (UTF-8, as a latin-1 str) start with a
    capital letter?"""
    c = name[0]
    if c < "\x80":
        return "A" <= c <= "Z"
    try:
        first = name.encode("latin-1").decode("utf-8")[0]
    except UnicodeDecodeError:
        return False
    return ord(first) in LATIN9_CAPITALS


def normalize_newline(newline):
    """\r?\n becomes \n; any further carriage returns are kept."""
    return newline[1:] if len(newline) > 1 else newline


def utf8_encode(code_point):
    """UTF-8 bytes of a code point, as a latin-1 str."""
    return chr(code_point).encode("utf-8").decode("latin-1")



def valid_delim(delim):
    """The delimiter of a quoted string {delim|...|delim} is lowercase."""
    return not any("A" <= c <= "Z" for c in delim)

class Lexer:
    def __init__(self, text, file="_none_"):
        self.text = text
        self.file = file
        self.pos = 0
        self.line = 1
        self.bol = 0            # position of the beginning of the line
        # In a comment, strings are read only to be skipped, and escapes
        # out of range are not errors (see char_for_code)
        self.in_comment = False

    # -- helpers --------------------------------------------------------------

    def error(self, message, pos=None):
        if pos is None:
            pos = self.pos
        raise LexError(message, self.file, self.line, pos - self.bol)

    def newline(self, end):
        """Record that a newline ends just before position `end`."""
        self.line += 1
        self.bol = end

    def token(self, kind, value, start, line, bol):
        return Token(kind, value, self.file, line, start - bol,
                     self.pos - bol)

    # -- main entry point -----------------------------------------------------

    def next_token(self):
        """Return the next token, skipping blanks and comments."""
        text = self.text
        while True:
            pos = self.pos
            if pos >= len(text):
                return self.token("EOF", None, pos, self.line, self.bol)
            c = text[pos]
            if c in " \t\f":
                self.pos = RE_BLANKS.match(text, pos).end()
            elif c == "\n" or c == "\r":
                m = RE_NEWLINE.match(text, pos)
                if m is None:
                    self.error("illegal character %r" % c)
                self.pos = m.end()
                self.newline(self.pos)
            elif text.startswith("(*", pos):
                self.skip_comment()
            elif c == "#" and pos == self.bol and self.try_directive():
                pass
            else:
                return self.lex_token()

    def lex_token(self):
        text = self.text
        start, line, bol = self.pos, self.line, self.bol
        c = text[start]

        def make(kind, value, end):
            self.pos = end
            return self.token(kind, value, start, line, bol)

        if c.isalpha() and c.isascii() or c == "_" or c >= "\xc0":
            m = RE_LETOP.match(text, start)
            if m:
                kind = "LETOP" if c == "l" else "ANDOP"
                # The identifier rule could only match "let"/"and" here,
                # which is shorter, so the operator wins.
                return make(kind, m.group(), m.end())
            m = RE_IDENT.match(text, start)
            if m is None:
                self.error("illegal character %r" % c)
            name = m.group()
            if name == "_":
                return make("UNDERSCORE", None, m.end())
            if is_capitalized(name):
                return make("UIDENT", name, m.end())
            if name in KEYWORDS:
                return make(KEYWORDS[name], None, m.end())
            if name in KEYWORD_OPERATORS:
                return make(KEYWORD_OPERATORS[name], name, m.end())
            return make("LIDENT", name, m.end())

        if c == "\\":
            m = RE_RAW_IDENT.match(text, start)
            if m is None:
                self.error("illegal character %r" % c)
            name = m.group(1)
            if is_capitalized(name):
                self.error("%s cannot be used as a raw identifier" % name)
            return make("LIDENT", name, m.end())

        if "0" <= c <= "9":
            return self.lex_number(make, start)

        if c == '"':
            self.pos = start + 1
            s = self.read_string()
            return self.token("STRING", (s, None), start, line, bol)

        if c == "'":
            m = RE_CHAR.match(text, start)
            if m:
                if m.group(1) is not None:
                    self.newline(start + 1 + len(m.group(1)))
                return make("CHAR", self.char_value(m), m.end())
            m = RE_BAD_CHAR_ESCAPE.match(text, start)
            if m:
                self.error("illegal backslash escape in string or character "
                           "(%s)" % m.group(1))
            if text.startswith("''", start):
                self.error("illegal empty character literal ''")
            return make("QUOTE", None, start + 1)

        if c == "{":
            m = RE_QUOTED_EXT_START.match(text, start)
            if m:
                kind = ("QUOTED_STRING_EXPR" if m.group(1) == "%"
                        else "QUOTED_STRING_ITEM")
                ext, delim = m.group(2), m.group(3) or ""
                self.check_delim(delim)
                self.pos = m.end()
                s = self.read_quoted_string(delim)
                return self.token(kind, (ext, s, delim), start, line, bol)
            m = RE_QUOTED_START.match(text, start)
            if m:
                delim = m.group(1)
                self.check_delim(delim)
                self.pos = m.end()
                s = self.read_quoted_string(delim)
                return self.token("STRING", (s, delim), start, line, bol)

        return self.lex_symbol(make, start)

    # -- numbers --------------------------------------------------------------

    def lex_number(self, make, start):
        text = self.text
        mi = RE_INT.match(text, start)
        mf = RE_FLOAT.match(text, start)
        # Longest match; INT wins ties.
        m, kind = (mf, "FLOAT") if mf.end() > mi.end() else (mi, "INT")
        end = m.end()
        if end < len(text) and RE_IDENTCHAR.match(text, end):
            m2 = RE_IDENT.match(text, end)
            end2 = m2.end() if m2 else end + 1
            self.error("invalid literal %s" % text[start:end2])
        lit = m.group()
        modifier = m.group(1)
        if modifier is not None:
            lit = lit[:-1]
        return make(kind, (lit, modifier), end)

    # -- symbols --------------------------------------------------------------

    def lex_symbol(self, make, start):
        text = self.text
        fixed_kind, fixed_len = None, 0
        for n in range(min(MAX_FIXED_LENGTH, len(text) - start), 0, -1):
            s = text[start:start + n]
            if s in FIXED_SYMBOLS:
                fixed_kind, fixed_len = FIXED_SYMBOLS[s], n
                break
        best, best_len = None, 0
        for regexp, kind in SYMBOL_PATTERNS:
            m = regexp.match(text, start)
            if m and m.end() - start > best_len:
                best, best_len = (m, kind), m.end() - start
        if fixed_len == 0 and best is None:
            self.error("illegal character %r" % text[start])
        if fixed_len >= best_len:
            s = text[start:start + fixed_len]
            if s == ".~":
                self.error('".~" is reserved for use in MetaOCaml')
            if s == "*)":
                # "*)" outside a comment: a warning, then lexed as STAR
                return make("STAR", None, start + 1)
            value = s if fixed_kind == "INFIXOP0" else None
            return make(fixed_kind, value, start + fixed_len)
        m, kind = best
        if kind in ("LABEL", "OPTLABEL"):
            name = m.group(1)
            if "A" <= name[0] <= "Z":
                self.error("%s cannot be used as label name, "
                           "it must start with a lowercase letter" % name)
            if name in KEYWORDS and "\\#" not in m.group():
                self.error("%s is a keyword, it cannot be used as label "
                           "name" % name)
            value = name
        elif kind == "DOTOP":
            value = m.group(1)
        else:
            value = m.group()
        return make(kind, value, m.end())

    # -- line directives ------------------------------------------------------

    def try_directive(self):
        """At a '#' at the beginning of a line: handle a line directive
        `# 42 "file.ml"` if there is one. Returns True if one was found."""
        m = RE_DIRECTIVE.match(self.text, self.pos + 1)
        if m is None:
            return False
        if int(m.group(1)) > MAX_INT:
            self.error("line number out of range in directive")
        self.pos = m.end()
        self.file = m.group(2)
        # The newline ending the directive will increment the line.
        self.line = int(m.group(1)) - 1
        return True

    # -- characters and strings -----------------------------------------------

    def char_value(self, m):
        nl, plain, backslash, dec, octal, hexa = m.groups()
        if nl is not None:
            return "\n"
        if plain is not None:
            return plain
        if backslash is not None:
            return CHAR_FOR_BACKSLASH.get(backslash, backslash)
        if dec is not None:
            return self.char_for_code(int(dec), dec)
        if octal is not None:
            return self.char_for_code(int(octal, 8), "o" + octal)
        return chr(int(hexa, 16))

    def char_for_code(self, code, escape):
        if code > 255:
            if self.in_comment:
                return "x"
            self.error("illegal backslash escape in string or character "
                       "(\\%s): out of range" % escape)
        return chr(code)

    def read_string(self):
        """Read a "..." string literal; self.pos is just after the opening
        quote. Returns its contents."""
        text = self.text
        start = self.pos - 1
        buf = []
        while True:
            pos = self.pos
            if pos >= len(text):
                self.error("this string literal is not terminated", start)
            c = text[pos]
            if c == '"':
                self.pos = pos + 1
                return "".join(buf)
            if c == "\\":
                m = RE_STRING_ESCAPE.match(text, pos)
                if m is None:
                    # Illegal escape: a warning, the backslash is kept.
                    buf.append(text[pos:pos + 2])
                    self.pos = pos + 2
                    continue
                self.pos = m.end()
                nl, _, backslash, dec, octal, hexa, uchar = m.groups()
                if nl is not None:
                    self.newline(pos + 1 + len(nl))
                elif backslash is not None:
                    buf.append(CHAR_FOR_BACKSLASH.get(backslash, backslash))
                elif dec is not None:
                    buf.append(self.char_for_code(int(dec), dec))
                elif octal is not None:
                    buf.append(self.char_for_code(int(octal, 8), "o" + octal))
                elif hexa is not None:
                    buf.append(chr(int(hexa, 16)))
                else:
                    cp = int(uchar, 16)
                    if len(uchar) > 6 or cp > 0x10FFFF or \
                            0xD800 <= cp <= 0xDFFF:
                        self.error("illegal \\u{%s} escape" % uchar, pos)
                    buf.append(utf8_encode(cp))
            elif c == "\n" or c == "\r":
                m = RE_NEWLINE.match(text, pos)
                if m is None:
                    buf.append(c)
                    self.pos = pos + 1
                else:
                    buf.append(normalize_newline(m.group()))
                    self.pos = m.end()
                    self.newline(self.pos)
            else:
                buf.append(c)
                self.pos = pos + 1

    def check_delim(self, delim):
        if not valid_delim(delim):
            self.error("%s is not a valid delimiter, it must be lowercase"
                       % delim)

    def read_quoted_string(self, delim):
        """Read a {delim|...|delim} string; self.pos is just after the
        opening '|'. Returns its contents."""
        text = self.text
        start = self.pos
        close = "|" + delim + "}"
        end = text.find(close, start)
        if end < 0:
            self.error("this string literal is not terminated", start)
        contents = text[start:end]
        for m in RE_NEWLINE.finditer(contents):
            self.newline(start + m.end())
        self.pos = end + len(close)
        return RE_NEWLINE.sub(lambda m: normalize_newline(m.group()),
                              contents)

    # -- comments -------------------------------------------------------------

    def skip_comment(self):
        """Skip a (possibly nested) comment starting at self.pos."""
        text = self.text
        start = self.pos
        depth = 0
        self.in_comment = True
        while True:
            pos = self.pos
            if pos >= len(text):
                self.in_comment = False
                self.error("this comment is not terminated", start)
            c = text[pos]
            if text.startswith("(*", pos):
                depth += 1
                self.pos = pos + 2
            elif text.startswith("*)", pos):
                depth -= 1
                self.pos = pos + 2
                if depth == 0:
                    self.in_comment = False
                    return
            elif c == '"':
                self.pos = pos + 1
                self.read_string()
            elif c == "{" and (m := RE_COMMENT_QUOTED_START.match(text, pos)):
                self.pos = m.end()
                if valid_delim(m.group(1)):  # (otherwise not a string)
                    self.read_quoted_string(m.group(1))
            elif c == "'":
                if text.startswith("''", pos):
                    self.pos = pos + 2
                else:
                    m = RE_CHAR.match(text, pos)
                    if m:
                        if m.group(1) is not None:
                            self.newline(pos + 1 + len(m.group(1)))
                        self.pos = m.end()
                    else:
                        self.pos = pos + 1
            elif c == "\n" or c == "\r":
                m = RE_NEWLINE.match(text, pos)
                self.pos = m.end() if m else pos + 1
                if m:
                    self.newline(self.pos)
            elif c.isalpha() and c.isascii() or c == "_" or c >= "\xc0":
                # Identifiers may contain quotes: "don't" is one identifier.
                self.pos = RE_IDENT.match(text, pos).end()
            else:
                self.pos = pos + 1


def tokenize(text, file="_none_"):
    """Return the list of tokens of `text`, ending with EOF."""
    lexer = Lexer(text, file)
    tokens = []
    while True:
        tok = lexer.next_token()
        tokens.append(tok)
        if tok.kind == "EOF":
            return tokens


def tokenize_file(path):
    with open(path, "rb") as f:
        return tokenize(f.read().decode("latin-1"), path)


def escape(s):
    """Escape a str so that it is printable and contains no spaces."""
    return "".join(c if "!" <= c <= "~" and c != "\\" else "\\%02x" % ord(c)
                   for c in s)


def describe(tok):
    """A canonical one-line description of a token: `line:col KIND args`.
    tools/dump_tokens.ml prints the same format using the real OCaml lexer,
    so that the two can be compared."""
    v = tok.value
    if v is None:
        args = []
    elif tok.kind in ("INT", "FLOAT"):
        args = [v[0], v[1] or "-"]
    elif tok.kind == "STRING":
        args = [escape(v[0]), "-" if v[1] is None else "|" + v[1] + "|"]
    elif tok.kind in ("QUOTED_STRING_EXPR", "QUOTED_STRING_ITEM"):
        args = [v[0], escape(v[1]), "|" + v[2] + "|"]
    else:
        args = [escape(v)]
    return " ".join(["%d:%d" % (tok.line, tok.col), tok.kind] + args)


def main(argv):
    """python3 -m camlpyrun.lexer FILE...: print the tokens of each file,
    one per line (see `describe`)."""
    for path in argv[1:]:
        try:
            for tok in tokenize_file(path):
                print(describe(tok))
        except LexError as e:
            print(e, file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
