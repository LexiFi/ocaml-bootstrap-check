//! The OCaml lexer.
//!
//! It follows the token rules of the OCaml lexer (parsing/lexer.mll) as
//! closely as possible, including ocamllex's "longest match, earliest rule
//! wins ties" behaviour. Token kinds use the same names as the compiler's
//! parser (LIDENT, INFIXOP0, MINUSGREATER...), which makes the parser easy
//! to compare with parsing/parser.mly. Positions are byte offsets in the
//! text; string literals are byte strings. Comments and docstrings are
//! skipped. Each regular expression of lexer.mll is a scanning function
//! here (`match_ident`...), which returns the end of the match, or None.
//!
//! Simplifications with respect to lexer.mll:
//!   * non-ASCII (UTF-8) identifiers are accepted but not normalised or
//!     validated (only Latin-9 capitals are recognised, see `is_capitalized`);
//!   * warnings (e.g. illegal backslash in a string) are not reported.
//!
//! The `lexdump` binary prints the tokens of a file, one per line.

use std::fmt;
use std::rc::Rc;

/// A name, a file name, a string: bytes (sources are not always UTF-8).
pub type Bytes = Rc<[u8]>;

macro_rules! token_kinds {
    ($($name:ident)*) => {
        /// The kinds of tokens, named as in parsing/parser.mly.
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
        #[allow(clippy::upper_case_acronyms, non_camel_case_types)]
        pub enum Kind { $($name),* }

        impl Kind {
            pub fn name(self) -> &'static str {
                match self { $(Kind::$name => stringify!($name)),* }
            }
        }
    };
}

token_kinds! {
    EOF LIDENT UIDENT INT FLOAT CHAR STRING
    QUOTED_STRING_EXPR QUOTED_STRING_ITEM LABEL OPTLABEL
    UNDERSCORE QUOTE LETOP ANDOP DOTOP PREFIXOP HASHOP
    INFIXOP0 INFIXOP1 INFIXOP2 INFIXOP3 INFIXOP4
    // keywords
    AND AS ASSERT BEGIN CLASS CONSTRAINT DO DONE
    DOWNTO EFFECT ELSE END EXCEPTION EXTERNAL FALSE
    FOR FUN FUNCTION FUNCTOR IF IN INCLUDE INHERIT
    INITIALIZER LAZY LET MATCH METHOD MODULE MUTABLE
    NEW NONREC OBJECT OF OPEN OR PRIVATE REC SIG
    STRUCT THEN TO TRUE TRY TYPE VAL VIRTUAL
    WHEN WHILE WITH
    // fixed symbols
    AMPERSAND AMPERAMPER BACKQUOTE LPAREN RPAREN STAR
    COMMA MINUSGREATER DOT DOTDOT COLON COLONCOLON
    COLONEQUAL COLONGREATER SEMI SEMISEMI LESS LESSMINUS
    EQUAL LBRACKET LBRACKETBAR LBRACKETLESS LBRACKETGREATER
    RBRACKET LBRACE LBRACELESS BAR BARBAR BARRBRACKET
    GREATER GREATERRBRACKET RBRACE GREATERRBRACE LBRACKETAT
    LBRACKETATAT LBRACKETATATAT LBRACKETPERCENT
    LBRACKETPERCENTPERCENT BANG PLUS PLUSDOT PLUSEQ MINUS
    MINUSDOT PERCENT TILDE QUESTION HASH
}

/// A token. Its value depends on its kind:
///
/// - LIDENT, UIDENT, LABEL, OPTLABEL, LETOP..., operators (INFIXOP0...):
///   `text`, the name;
/// - INT, FLOAT: `text`, the literal, and `modifier`, a character or 0;
/// - CHAR: `text`, the character (one byte);
/// - STRING: `text`, the contents, and `delim`: None for "...", the
///   delimiter for {id|...|id};
/// - QUOTED_STRING_EXPR, _ITEM: `ext`, the extension, `text`, the
///   contents, `delim`, the delimiter;
/// - anything else: `text` is None.
///
/// `file` is the file of the position: the one given, or that of a line
/// directive (# 42 "file.ml").
#[derive(Clone, Debug)]
pub struct Token {
    pub kind: Kind,
    pub text: Option<Bytes>,
    pub modifier: u8,
    pub delim: Option<Bytes>,
    pub ext: Option<Bytes>,
    pub file: Bytes,
    pub line: i64,
    pub col: i64,
    /// the column after the token (on its first line)
    pub end_col: i64,
}

impl Token {
    /// The text of a token that has one.
    pub fn text(&self) -> &[u8] {
        self.text.as_deref().unwrap_or(b"")
    }
}

/// A lexical error: its message, with the position.
#[derive(Clone, Debug, PartialEq)]
pub struct LexError(pub String);

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

type Res<T> = Result<T, LexError>;

// -- Keywords --

const KEYWORDS: &[(&str, Kind)] = &[
    ("and", Kind::AND),
    ("as", Kind::AS),
    ("assert", Kind::ASSERT),
    ("begin", Kind::BEGIN),
    ("class", Kind::CLASS),
    ("constraint", Kind::CONSTRAINT),
    ("do", Kind::DO),
    ("done", Kind::DONE),
    ("downto", Kind::DOWNTO),
    ("effect", Kind::EFFECT),
    ("else", Kind::ELSE),
    ("end", Kind::END),
    ("exception", Kind::EXCEPTION),
    ("external", Kind::EXTERNAL),
    ("false", Kind::FALSE),
    ("for", Kind::FOR),
    ("fun", Kind::FUN),
    ("function", Kind::FUNCTION),
    ("functor", Kind::FUNCTOR),
    ("if", Kind::IF),
    ("in", Kind::IN),
    ("include", Kind::INCLUDE),
    ("inherit", Kind::INHERIT),
    ("initializer", Kind::INITIALIZER),
    ("lazy", Kind::LAZY),
    ("let", Kind::LET),
    ("match", Kind::MATCH),
    ("method", Kind::METHOD),
    ("module", Kind::MODULE),
    ("mutable", Kind::MUTABLE),
    ("new", Kind::NEW),
    ("nonrec", Kind::NONREC),
    ("object", Kind::OBJECT),
    ("of", Kind::OF),
    ("open", Kind::OPEN),
    ("or", Kind::OR),
    ("private", Kind::PRIVATE),
    ("rec", Kind::REC),
    ("sig", Kind::SIG),
    ("struct", Kind::STRUCT),
    ("then", Kind::THEN),
    ("to", Kind::TO),
    ("true", Kind::TRUE),
    ("try", Kind::TRY),
    ("type", Kind::TYPE),
    ("val", Kind::VAL),
    ("virtual", Kind::VIRTUAL),
    ("when", Kind::WHEN),
    ("while", Kind::WHILE),
    ("with", Kind::WITH),
];

/// Keywords that are lexed as infix operators.
const KEYWORD_OPERATORS: &[(&str, Kind)] = &[
    ("lor", Kind::INFIXOP3),
    ("lxor", Kind::INFIXOP3),
    ("mod", Kind::INFIXOP3),
    ("land", Kind::INFIXOP3),
    ("lsl", Kind::INFIXOP4),
    ("lsr", Kind::INFIXOP4),
    ("asr", Kind::INFIXOP4),
];

pub fn keyword(name: &[u8]) -> Option<Kind> {
    KEYWORDS.iter().find(|(k, _)| k.as_bytes() == name).map(|&(_, kind)| kind)
}

fn keyword_operator(name: &[u8]) -> Option<Kind> {
    KEYWORD_OPERATORS.iter().find(|(k, _)| k.as_bytes() == name).map(|&(_, kind)| kind)
}

// -- Character classes, as in lexer.mll --

fn is_lowercase(c: u8) -> bool {
    c.is_ascii_lowercase() || c == b'_'
}
fn is_upper(c: u8) -> bool {
    c.is_ascii_uppercase()
}
fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}
fn is_identstart(c: u8) -> bool {
    is_lowercase(c) || is_upper(c)
}
fn is_identchar(c: u8) -> bool {
    is_identstart(c) || c == b'\'' || is_digit(c)
}
fn is_hex(c: u8) -> bool {
    c.is_ascii_hexdigit()
}
fn is_octal(c: u8) -> bool {
    (b'0'..=b'7').contains(&c)
}
fn is_binary(c: u8) -> bool {
    c == b'0' || c == b'1'
}
fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == 0x0c
}
fn is_symbolchar(c: u8) -> bool {
    c != 0 && b"!$%&*+-./:<=>?@^|~".contains(&c)
}
fn is_dotsymbolchar(c: u8) -> bool {
    c != 0 && b"!$%&*+-/:=>?@^|".contains(&c)
}
fn is_symbolchar_or_hash(c: u8) -> bool {
    c != 0 && b"!$%&*+-./:<=>?@^|~#".contains(&c)
}
fn is_kwdopchar(c: u8) -> bool {
    c != 0 && b"$&*+-/<=>@^|".contains(&c)
}
fn is_literal_modifier(c: u8) -> bool {
    (b'G'..=b'Z').contains(&c) || (b'g'..=b'z').contains(&c)
}

/// Bytes as the C prints them with %s: up to the first NUL.
pub fn show(s: &[u8]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..n]).into_owned()
}

// -- The lexer --

struct Lexer<'a> {
    text: &'a [u8],
    file: Bytes,
    pos: usize,
    line: i64,
    /// position of the beginning of the line
    bol: usize,
    /// In a comment, strings are read only to be skipped, and escapes out
    /// of range are not errors (see char_for_code).
    in_comment: bool,
}

impl<'a> Lexer<'a> {
    fn error_at<T>(&self, pos: usize, message: String) -> Res<T> {
        Err(LexError(format!(
            "{}:{}:{}: {}",
            show(&self.file),
            self.line,
            pos as i64 - self.bol as i64,
            message
        )))
    }

    /// The byte at `pos`, or 0 at the end of the text.
    fn at(&self, pos: usize) -> u8 {
        if pos < self.text.len() { self.text[pos] } else { 0 }
    }

    fn len(&self) -> usize {
        self.text.len()
    }

    fn starts_with(&self, pos: usize, s: &[u8]) -> bool {
        self.text.get(pos..).is_some_and(|t| t.starts_with(s))
    }

    /// Record that a newline ends just before position `end`.
    fn newline(&mut self, end: usize) {
        self.line += 1;
        self.bol = end;
    }

    // -- Scanning functions (the regular expressions of lexer.py) --

    /// NEWLINE: \r*\n
    fn match_newline(&self, mut pos: usize) -> Option<usize> {
        while self.at(pos) == b'\r' {
            pos += 1;
        }
        (self.at(pos) == b'\n').then_some(pos + 1)
    }

    /// The bytes of a UTF-8 sequence after its first: [\x80-\xbf]*
    fn skip_continuation(&self, mut pos: usize) -> usize {
        while pos < self.len() && (0x80..=0xbf).contains(&self.at(pos)) {
            pos += 1;
        }
        pos
    }

    /// One character of an extended identifier (an ASCII identifier
    /// character, or a UTF-8 sequence [\xc0-\xff][\x80-\xbf]*). `first`:
    /// the first character (no digit or quote).
    fn match_identchar_ext(&self, pos: usize, first: bool) -> Option<usize> {
        if pos >= self.len() {
            return None;
        }
        let c = self.at(pos);
        if if first { is_identstart(c) } else { is_identchar(c) } {
            return Some(pos + 1);
        }
        if c >= 0xc0 {
            return Some(self.skip_continuation(pos + 1));
        }
        None
    }

    /// IDENT_EXT
    fn match_ident(&self, pos: usize) -> Option<usize> {
        let mut end = self.match_identchar_ext(pos, true)?;
        while let Some(next) = self.match_identchar_ext(end, false) {
            end = next;
        }
        Some(end)
    }

    /// DELIM_EXT: ([a-zA-Z_] | UTF8)* (never fails)
    fn match_delim(&self, mut pos: usize) -> usize {
        loop {
            let c = self.at(pos);
            if pos < self.len() && is_identstart(c) {
                pos += 1;
            } else if pos < self.len() && c >= 0xc0 {
                pos = self.skip_continuation(pos + 1);
            } else {
                return pos;
            }
        }
    }

    /// EXTATTRIDENT: IDENT_EXT (\. IDENT_EXT)*
    fn match_extattrident(&self, pos: usize) -> Option<usize> {
        let mut end = self.match_ident(pos)?;
        while self.at(end) == b'.' {
            match self.match_ident(end + 1) {
                Some(next) => end = next,
                None => break,
            }
        }
        Some(end)
    }

    /// RE_LETOP: (let|and) KWDOPCHAR DOTSYMBOLCHAR*
    fn match_letop(&self, mut pos: usize) -> Option<usize> {
        if !self.starts_with(pos, b"let") && !self.starts_with(pos, b"and") {
            return None;
        }
        pos += 3;
        if !is_kwdopchar(self.at(pos)) {
            return None;
        }
        pos += 1;
        while is_dotsymbolchar(self.at(pos)) {
            pos += 1;
        }
        Some(pos)
    }

    /// Digits of a class, with underscores: d [d_]* (the first one is
    /// required).
    fn match_digits(&self, mut pos: usize, digit: fn(u8) -> bool) -> Option<usize> {
        if !digit(self.at(pos)) {
            return None;
        }
        pos += 1;
        while digit(self.at(pos)) || self.at(pos) == b'_' {
            pos += 1;
        }
        Some(pos)
    }

    /// INT_LITERAL (without modifier)
    fn match_int(&self, pos: usize) -> Option<usize> {
        let c1 = self.at(pos + 1);
        if self.at(pos) == b'0' {
            let end = match c1 {
                b'x' | b'X' => self.match_digits(pos + 2, is_hex),
                b'o' | b'O' => self.match_digits(pos + 2, is_octal),
                b'b' | b'B' => self.match_digits(pos + 2, is_binary),
                _ => None,
            };
            if end.is_some() {
                return end;
            }
        }
        self.match_digits(pos, is_digit)
    }

    /// An optional exponent: e [+-]? digits (p for hexadecimal floats).
    fn match_exponent(&self, pos: usize, letter: u8) -> usize {
        if self.at(pos) != letter && self.at(pos) != letter.to_ascii_uppercase() {
            return pos;
        }
        let mut p = pos + 1;
        if self.at(p) == b'+' || self.at(p) == b'-' {
            p += 1;
        }
        self.match_digits(p, is_digit).unwrap_or(pos)
    }

    /// FLOAT_LITERAL (without modifier). Hexadecimal digits after the
    /// point may start with an underscore ([0-9A-Fa-f_]*), as decimal ones.
    fn match_float(&self, pos: usize) -> Option<usize> {
        let c1 = self.at(pos + 1);
        if self.at(pos) == b'0'
            && (c1 == b'x' || c1 == b'X')
            && let Some(mut end) = self.match_digits(pos + 2, is_hex)
        {
            if self.at(end) == b'.' {
                end += 1;
                while is_hex(self.at(end)) || self.at(end) == b'_' {
                    end += 1;
                }
            }
            return Some(self.match_exponent(end, b'p'));
        }
        let mut end = self.match_digits(pos, is_digit)?;
        if self.at(end) == b'.' {
            end += 1;
            while is_digit(self.at(end)) || self.at(end) == b'_' {
                end += 1;
            }
        }
        Some(self.match_exponent(end, b'e'))
    }

    // -- Tokens --

    fn make_token(&self, kind: Kind, start: usize, line: i64, bol: usize) -> Token {
        Token {
            kind,
            text: None,
            modifier: 0,
            delim: None,
            ext: None,
            file: self.file.clone(),
            line,
            col: start as i64 - bol as i64,
            end_col: self.pos as i64 - bol as i64,
        }
    }

    /// A token whose value is the text from `start` to `end`.
    fn text_token(&mut self, kind: Kind, start: usize, end: usize, line: i64, bol: usize) -> Token {
        self.pos = end;
        let mut t = self.make_token(kind, start, line, bol);
        t.text = Some(self.text[start..end].into());
        t
    }

    // -- Numbers --

    fn lex_number(&mut self, start: usize, line: i64, bol: usize) -> Res<Token> {
        // (a number starts with a digit: INT_LITERAL always matches)
        let end_int = self.match_int(start).unwrap();
        let end_float = self.match_float(start).unwrap();
        let has_int_modifier = is_literal_modifier(self.at(end_int));
        let has_float_modifier = is_literal_modifier(self.at(end_float));
        let mi = end_int + has_int_modifier as usize;
        let mf = end_float + has_float_modifier as usize;
        // The longest match; INT wins ties.
        let (kind, end, has_modifier) =
            if mf > mi { (Kind::FLOAT, mf, has_float_modifier) } else { (Kind::INT, mi, has_int_modifier) };
        if end < self.len() && is_identchar(self.at(end)) {
            let end2 = self.match_ident(end).unwrap_or(end + 1);
            return self.error_at(self.pos, format!("invalid literal {}", show(&self.text[start..end2])));
        }
        let lit_end = if has_modifier { end - 1 } else { end };
        let mut t = self.text_token(kind, start, lit_end, line, bol);
        self.pos = end;
        t.end_col = end as i64 - bol as i64;
        t.modifier = if has_modifier { self.text[end - 1] } else { 0 };
        Ok(t)
    }

    // -- Symbols --

    /// The longest fixed symbol at pos.
    fn match_fixed(&self, pos: usize) -> Option<&'static (&'static str, Fixed)> {
        let mut best: Option<&(&str, Fixed)> = None;
        for f in FIXED_SYMBOLS {
            if best.is_none_or(|b| f.0.len() > b.0.len()) && self.starts_with(pos, f.0.as_bytes()) {
                best = Some(f);
            }
        }
        best
    }

    /// ~(IDENTSTART IDENTCHAR*):  and  ?(LOWERCASE IDENTCHAR*):  -- the
    /// end, and the value (start, end).
    fn match_label(&self, pos: usize, prefix: u8, start: fn(u8) -> bool) -> Option<(usize, usize, usize)> {
        if self.at(pos) != prefix || !start(self.at(pos + 1)) {
            return None;
        }
        let mut end = pos + 2;
        while is_identchar(self.at(end)) {
            end += 1;
        }
        (self.at(end) == b':').then_some((end + 1, pos + 1, end))
    }

    /// ~\#(IDENT_EXT):  and  ?\#(IDENT_EXT):
    fn match_raw_label(&self, pos: usize, prefix: u8) -> Option<(usize, usize, usize)> {
        if self.at(pos) != prefix || self.at(pos + 1) != b'\\' || self.at(pos + 2) != b'#' {
            return None;
        }
        let end = self.match_ident(pos + 3)?;
        (self.at(end) == b':').then_some((end + 1, pos + 3, end))
    }

    /// A first character among `first`, then `min` or more characters of
    /// class `rest`.
    fn match_operator(&self, pos: usize, first: &[u8], rest: fn(u8) -> bool, min: usize) -> Option<usize> {
        if self.at(pos) == 0 || !first.contains(&self.at(pos)) {
            return None;
        }
        let mut end = pos + 1;
        while rest(self.at(end)) {
            end += 1;
        }
        (end - (pos + 1) >= min).then_some(end)
    }

    /// \.(DOTSYMBOLCHAR SYMBOLCHAR*): DOTOP
    fn match_dotop(&self, pos: usize) -> Option<usize> {
        if self.at(pos) != b'.' || !is_dotsymbolchar(self.at(pos + 1)) {
            return None;
        }
        let mut end = pos + 2;
        while is_symbolchar(self.at(end)) {
            end += 1;
        }
        Some(end)
    }

    /// \*\* SYMBOLCHAR*: INFIXOP4
    fn match_starstar(&self, pos: usize) -> Option<usize> {
        if !self.starts_with(pos, b"**") {
            return None;
        }
        let mut end = pos + 2;
        while is_symbolchar(self.at(end)) {
            end += 1;
        }
        Some(end)
    }

    fn lex_symbol(&mut self, start: usize, line: i64, bol: usize) -> Res<Token> {
        // The symbol patterns of lexer.py (SYMBOL_PATTERNS), in the order
        // of lexer.mll; the longest match wins, the first one listed wins
        // ties: (end, kind, value start, value end, raw label)
        let mut best: Option<(usize, Kind, usize, usize, bool)> = None;
        let mut consider = |m: Option<(usize, usize, usize)>, kind: Kind, raw: bool| {
            if let Some((end, vs, ve)) = m
                && best.is_none_or(|b| end > b.0)
            {
                best = Some((end, kind, vs, ve, raw));
            }
        };
        let whole = |end: Option<usize>| end.map(|e| (e, start, e));
        consider(self.match_label(start, b'~', is_identstart), Kind::LABEL, false);
        consider(self.match_raw_label(start, b'~'), Kind::LABEL, true);
        consider(self.match_label(start, b'?', is_lowercase), Kind::OPTLABEL, false);
        consider(self.match_raw_label(start, b'?'), Kind::OPTLABEL, true);
        consider(self.match_dotop(start).map(|e| (e, start + 1, e)), Kind::DOTOP, false);
        consider(whole(self.match_operator(start, b"!", is_symbolchar_or_hash, 1)), Kind::PREFIXOP, false);
        consider(whole(self.match_operator(start, b"~?", is_symbolchar_or_hash, 1)), Kind::PREFIXOP, false);
        consider(whole(self.match_operator(start, b"=<>|&$", is_symbolchar, 0)), Kind::INFIXOP0, false);
        consider(whole(self.match_operator(start, b"@^", is_symbolchar, 0)), Kind::INFIXOP1, false);
        consider(whole(self.match_operator(start, b"+-", is_symbolchar, 0)), Kind::INFIXOP2, false);
        consider(whole(self.match_starstar(start)), Kind::INFIXOP4, false);
        consider(whole(self.match_operator(start, b"*/%", is_symbolchar, 0)), Kind::INFIXOP3, false);
        consider(whole(self.match_operator(start, b"#", is_symbolchar_or_hash, 1)), Kind::HASHOP, false);

        let fixed = self.match_fixed(start);
        let fixed_end = fixed.map(|f| start + f.0.len());
        if fixed.is_none() && best.is_none() {
            return self.error_at(start, format!("illegal character '{}'", show(&[self.at(start)])));
        }
        if let Some(&(_, kind)) = fixed
            && fixed_end >= best.map(|b| b.0)
        {
            let fixed_end = fixed_end.unwrap();
            return match kind {
                Fixed::MetaOCaml => self.error_at(self.pos, "\".~\" is reserved for use in MetaOCaml".into()),
                Fixed::StarRParen => {
                    // "*)" outside a comment: a warning, then lexed as STAR
                    self.pos = start + 1;
                    Ok(self.make_token(Kind::STAR, start, line, bol))
                }
                // "!="
                Fixed::Token(Kind::INFIXOP0) => Ok(self.text_token(Kind::INFIXOP0, start, fixed_end, line, bol)),
                Fixed::Token(kind) => {
                    self.pos = fixed_end;
                    Ok(self.make_token(kind, start, line, bol))
                }
            };
        }
        let (best_end, kind, vs, ve, raw) = best.unwrap();
        if kind == Kind::LABEL || kind == Kind::OPTLABEL {
            let name = &self.text[vs..ve];
            if is_upper(name[0]) {
                return self.error_at(
                    self.pos,
                    format!("{} cannot be used as label name, it must start with a lowercase letter", show(name)),
                );
            }
            if keyword(name).is_some() && !raw {
                return self
                    .error_at(self.pos, format!("{} is a keyword, it cannot be used as label name", show(name)));
            }
        }
        let mut t = self.text_token(kind, vs, ve, line, bol);
        self.pos = best_end;
        t.col = start as i64 - bol as i64;
        t.end_col = best_end as i64 - bol as i64;
        Ok(t)
    }

    // -- Characters and strings --

    fn char_for_code(&self, code: u32, escape: &[u8]) -> Res<u8> {
        if code > 255 {
            if self.in_comment {
                return Ok(b'x');
            }
            return self.error_at(
                self.pos,
                format!("illegal backslash escape in string or character (\\{}): out of range", show(escape)),
            );
        }
        Ok(code as u8)
    }

    /// The value of `count` digits of base `base` at pos (they are known to
    /// be digits of that base).
    fn digits_value(&self, pos: usize, count: usize, base: u32) -> u32 {
        (0..count).fold(0, |v, i| v * base + (self.at(pos + i) as char).to_digit(16).unwrap())
    }

    fn all_of(&self, pos: usize, count: usize, class: fn(u8) -> bool) -> bool {
        (0..count).all(|i| class(self.at(pos + i)))
    }

    /// The bytes of the text from pos, at most n of them (an escape, in a
    /// message).
    fn excerpt(&self, pos: usize, n: usize) -> &[u8] {
        &self.text[pos.min(self.len())..(pos + n).min(self.len())]
    }

    /// RE_CHAR: a character literal at pos (a quote): its end and its
    /// value. (The value of a literal that is not one may be anything.)
    fn match_char(&mut self, pos: usize) -> Res<Option<(usize, u8)>> {
        let p = pos + 1;
        let d = self.at(p);
        if d == b'\r' || d == b'\n' {
            if let Some(nl) = self.match_newline(p)
                && self.at(nl) == b'\''
            {
                self.newline(nl);
                return Ok(Some((nl + 1, b'\n')));
            }
            return Ok(None);
        }
        let mut c = 0;
        let mut end = None;
        if p < self.len() && d != b'\\' && d != b'\'' {
            c = d;
            end = Some(p + 1);
        } else if d == b'\\' {
            let e = self.at(p + 1);
            if e != 0 && b"\\'\"ntbr ".contains(&e) {
                c = char_for_backslash(e);
                end = Some(p + 2);
            } else if self.all_of(p + 1, 3, is_digit) {
                if self.at(p + 4) == b'\'' {
                    c = self.char_for_code(self.digits_value(p + 1, 3, 10), self.excerpt(p + 1, 3))?;
                }
                end = Some(p + 4);
            } else if e == b'o' && self.all_of(p + 2, 3, is_octal) {
                if self.at(p + 5) == b'\'' {
                    let escape = [b"o", self.excerpt(p + 2, 3)].concat();
                    c = self.char_for_code(self.digits_value(p + 2, 3, 8), &escape)?;
                }
                end = Some(p + 5);
            } else if e == b'x' && self.all_of(p + 2, 2, is_hex) {
                c = self.digits_value(p + 2, 2, 16) as u8;
                end = Some(p + 4);
            }
        }
        match end {
            Some(end) if self.at(end) == b'\'' => Ok(Some((end + 1, c))),
            _ => Ok(None),
        }
    }

    /// \r?\n becomes \n; any further carriage returns are kept.
    fn add_newline(&self, b: &mut Vec<u8>, mut start: usize, end: usize) {
        if end - start > 1 {
            start += 1;
        }
        b.extend_from_slice(&self.text[start..end]);
    }

    /// Read a "..." string literal; self.pos is just after the opening
    /// quote. Returns its contents.
    fn read_string(&mut self) -> Res<Vec<u8>> {
        let start = self.pos - 1;
        let mut b = vec![];
        loop {
            let pos = self.pos;
            if pos >= self.len() {
                return self.error_at(start, "this string literal is not terminated".into());
            }
            let c = self.at(pos);
            if c == b'"' {
                self.pos = pos + 1;
                return Ok(b);
            }
            if c == b'\\' {
                let e = self.at(pos + 1);
                let nl = if e == b'\r' || e == b'\n' { self.match_newline(pos + 1) } else { None };
                if let Some(nl) = nl {
                    // \ newline blanks: nothing
                    self.newline(nl);
                    self.pos = nl;
                    while self.at(self.pos) == b' ' || self.at(self.pos) == b'\t' {
                        self.pos += 1;
                    }
                } else if e != 0 && b"\\'\"ntbr ".contains(&e) {
                    b.push(char_for_backslash(e));
                    self.pos = pos + 2;
                } else if self.all_of(pos + 1, 3, is_digit) {
                    self.pos = pos + 4;
                    let escape = self.excerpt(pos + 1, 3).to_vec();
                    b.push(self.char_for_code(self.digits_value(pos + 1, 3, 10), &escape)?);
                } else if e == b'o' && self.all_of(pos + 2, 3, is_octal) {
                    self.pos = pos + 5;
                    let escape = [b"o", self.excerpt(pos + 2, 3)].concat();
                    b.push(self.char_for_code(self.digits_value(pos + 2, 3, 8), &escape)?);
                } else if e == b'x' && self.all_of(pos + 2, 2, is_hex) {
                    self.pos = pos + 4;
                    b.push(self.digits_value(pos + 2, 2, 16) as u8);
                } else if e == b'u' && self.at(pos + 2) == b'{' && is_hex(self.at(pos + 3)) {
                    let mut end = pos + 3;
                    while is_hex(self.at(end)) {
                        end += 1;
                    }
                    if self.at(end) == b'}' {
                        let n = end - (pos + 3);
                        self.pos = end + 1;
                        let cp = if n > 6 { None } else { char::from_u32(self.digits_value(pos + 3, n, 16)) };
                        match cp {
                            Some(cp) => b.extend_from_slice(cp.encode_utf8(&mut [0; 4]).as_bytes()),
                            None => {
                                return self.error_at(
                                    pos,
                                    format!("illegal \\u{{{}}} escape", show(&self.text[pos + 3..end])),
                                );
                            }
                        }
                    } else {
                        // not an escape: a warning, the backslash is kept
                        b.extend_from_slice(&self.text[pos..pos + 2]);
                        self.pos = pos + 2;
                    }
                } else {
                    // Illegal escape: a warning, the backslash is kept.
                    b.extend_from_slice(self.excerpt(pos, 2));
                    self.pos = pos + 2;
                }
            } else if c == b'\n' || c == b'\r' {
                match self.match_newline(pos) {
                    None => {
                        b.push(c);
                        self.pos = pos + 1;
                    }
                    Some(nl) => {
                        self.add_newline(&mut b, pos, nl);
                        self.pos = nl;
                        self.newline(nl);
                    }
                }
            } else {
                b.push(c);
                self.pos = pos + 1;
            }
        }
    }

    fn check_delim(&self, delim: &[u8]) -> Res<()> {
        if !valid_delim(delim) {
            return self.error_at(self.pos, format!("{} is not a valid delimiter, it must be lowercase", show(delim)));
        }
        Ok(())
    }

    /// Read a {delim|...|delim} string; self.pos is just after the opening
    /// '|'. Returns its contents.
    fn read_quoted_string(&mut self, delim: &[u8]) -> Res<Vec<u8>> {
        let start = self.pos;
        let close = [b"|", delim, b"}"].concat();
        let mut end = start;
        while end + close.len() <= self.len() && self.text[end..end + close.len()] != close[..] {
            end += 1;
        }
        if end + close.len() > self.len() {
            return self.error_at(start, "this string literal is not terminated".into());
        }
        let mut b = vec![];
        let mut pos = start;
        while pos < end {
            let nl = if self.at(pos) == b'\r' || self.at(pos) == b'\n' { self.match_newline(pos) } else { None };
            match nl {
                Some(nl) if nl <= end => {
                    self.add_newline(&mut b, pos, nl);
                    self.newline(nl);
                    pos = nl;
                }
                _ => {
                    b.push(self.at(pos));
                    pos += 1;
                }
            }
        }
        self.pos = end + close.len();
        Ok(b)
    }

    /// RE_QUOTED_EXT_START: \{(%%?)(EXTATTRIDENT)(\| | BLANK+ DELIM_EXT \|),
    /// at pos: the kind (QUOTED_STRING_EXPR for {%, ITEM for {%%), the
    /// extension, the delimiter and the end.
    fn match_quoted_ext_start(&self, pos: usize) -> Option<(Kind, &'a [u8], &'a [u8], usize)> {
        let text = self.text;
        if self.at(pos) != b'{' || self.at(pos + 1) != b'%' {
            return None;
        }
        let mut p = pos + 2;
        let mut kind = Kind::QUOTED_STRING_EXPR;
        if self.at(p) == b'%' {
            p += 1;
            kind = Kind::QUOTED_STRING_ITEM;
        }
        let ext_end = self.match_extattrident(p)?;
        let ext = &text[p..ext_end];
        if self.at(ext_end) == b'|' {
            return Some((kind, ext, b"", ext_end + 1));
        }
        let mut q = ext_end;
        if !is_blank(self.at(q)) {
            return None;
        }
        while is_blank(self.at(q)) {
            q += 1;
        }
        let delim_end = self.match_delim(q);
        if self.at(delim_end) != b'|' {
            return None;
        }
        Some((kind, ext, &text[q..delim_end], delim_end + 1))
    }

    /// RE_QUOTED_START: \{(DELIM_EXT)\| -- the delimiter and the end.
    fn match_quoted_start(&self, pos: usize) -> Option<(&'a [u8], usize)> {
        if self.at(pos) != b'{' {
            return None;
        }
        let end = self.match_delim(pos + 1);
        if self.at(end) != b'|' {
            return None;
        }
        Some((&self.text[pos + 1..end], end + 1))
    }

    /// RE_COMMENT_QUOTED_START: \{(%%?EXTATTRIDENT BLANK*)?(DELIM_EXT)\|
    fn match_comment_quoted_start(&self, pos: usize) -> Option<(&'a [u8], usize)> {
        if self.at(pos) != b'{' {
            return None;
        }
        let p = pos + 1;
        if self.at(p) == b'%' {
            let mut q = p + 1;
            if self.at(q) == b'%' {
                q += 1;
            }
            if let Some(ext_end) = self.match_extattrident(q) {
                let mut r = ext_end;
                while is_blank(self.at(r)) {
                    r += 1;
                }
                let delim_end = self.match_delim(r);
                if self.at(delim_end) == b'|' {
                    return Some((&self.text[r..delim_end], delim_end + 1));
                }
            }
        }
        self.match_quoted_start(pos)
    }

    // -- Comments --

    /// Skip a (possibly nested) comment starting at self.pos.
    fn skip_comment(&mut self) -> Res<()> {
        let start = self.pos;
        let mut depth = 0;
        self.in_comment = true;
        loop {
            let pos = self.pos;
            if pos >= self.len() {
                self.in_comment = false;
                return self.error_at(start, "this comment is not terminated".into());
            }
            let c = self.at(pos);
            if self.starts_with(pos, b"(*") {
                depth += 1;
                self.pos = pos + 2;
            } else if self.starts_with(pos, b"*)") {
                depth -= 1;
                self.pos = pos + 2;
                if depth == 0 {
                    self.in_comment = false;
                    return Ok(());
                }
            } else if c == b'"' {
                self.pos = pos + 1;
                self.read_string()?;
            } else if let Some((delim, end)) = if c == b'{' { self.match_comment_quoted_start(pos) } else { None } {
                self.pos = end;
                // (otherwise not a string)
                if valid_delim(delim) {
                    self.read_quoted_string(delim)?;
                }
            } else if c == b'\'' {
                if self.starts_with(pos, b"''") {
                    self.pos = pos + 2;
                } else {
                    self.pos = match self.match_char(pos)? {
                        Some((end, _)) => end,
                        None => pos + 1,
                    };
                }
            } else if c == b'\n' || c == b'\r' {
                match self.match_newline(pos) {
                    Some(end) => {
                        self.pos = end;
                        self.newline(end);
                    }
                    None => self.pos = pos + 1,
                }
            } else if starts_identifier(c) {
                // Identifiers may contain quotes: "don't" is one identifier.
                self.pos = self.match_ident(pos).unwrap();
            } else {
                self.pos = pos + 1;
            }
        }
    }

    // -- Line directives --

    /// At a '#' at the beginning of a line: a line directive
    /// # 42 "file.ml", RE_DIRECTIVE:
    /// [ \t]*([0-9]+)[ \t]*"([^\n\r"]*)"[^\n\r]*. Returns whether there is
    /// one (and handles it).
    fn try_directive(&mut self) -> Res<bool> {
        let mut p = self.pos + 1;
        while self.at(p) == b' ' || self.at(p) == b'\t' {
            p += 1;
        }
        let digits = p;
        while is_digit(self.at(p)) {
            p += 1;
        }
        if p == digits {
            return Ok(false);
        }
        let digits_end = p;
        while self.at(p) == b' ' || self.at(p) == b'\t' {
            p += 1;
        }
        if self.at(p) != b'"' {
            return Ok(false);
        }
        let name = p + 1;
        p = name;
        while p < self.len() && !b"\n\r\"".contains(&self.at(p)) {
            p += 1;
        }
        if self.at(p) != b'"' {
            return Ok(false);
        }
        let name_end = p;
        p += 1;
        while p < self.len() && self.at(p) != b'\n' && self.at(p) != b'\r' {
            p += 1;
        }
        // The line number: at most max_int (2^62 - 1).
        const MAX_INT: i64 = (1 << 62) - 1;
        let mut n: i64 = 0;
        for i in digits..digits_end {
            let d = (self.at(i) - b'0') as i64;
            if n > (MAX_INT - d) / 10 {
                return self.error_at(self.pos, "line number out of range in directive".into());
            }
            n = n * 10 + d;
        }
        self.pos = p;
        self.file = self.text[name..name_end].into();
        // The newline ending the directive will increment the line.
        self.line = n - 1;
        Ok(true)
    }

    // -- Tokens --

    fn lex_token(&mut self) -> Res<Token> {
        let start = self.pos;
        let line = self.line;
        let bol = self.bol;
        let c = self.at(start);

        if starts_identifier(c) {
            if let Some(end) = self.match_letop(start) {
                // The identifier rule could only match "let"/"and" here,
                // which is shorter, so the operator wins.
                let kind = if c == b'l' { Kind::LETOP } else { Kind::ANDOP };
                return Ok(self.text_token(kind, start, end, line, bol));
            }
            let end = self.match_ident(start).unwrap();
            let name = &self.text[start..end];
            if name == b"_" {
                self.pos = end;
                return Ok(self.make_token(Kind::UNDERSCORE, start, line, bol));
            }
            if is_capitalized(name) {
                return Ok(self.text_token(Kind::UIDENT, start, end, line, bol));
            }
            if let Some(k) = keyword(name) {
                self.pos = end;
                return Ok(self.make_token(k, start, line, bol));
            }
            let kind = keyword_operator(name).unwrap_or(Kind::LIDENT);
            return Ok(self.text_token(kind, start, end, line, bol));
        }

        if c == b'\\' {
            // RE_RAW_IDENT: \#IDENT_EXT
            let end = if self.at(start + 1) == b'#' { self.match_ident(start + 2) } else { None };
            let Some(end) = end else {
                return self.error_at(self.pos, "illegal character '\\\\'".into());
            };
            if is_capitalized(&self.text[start + 2..end]) {
                return self.error_at(
                    self.pos,
                    format!("{} cannot be used as a raw identifier", show(&self.text[start + 2..end])),
                );
            }
            let mut t = self.text_token(Kind::LIDENT, start + 2, end, line, bol);
            t.col = start as i64 - bol as i64;
            return Ok(t);
        }

        if is_digit(c) {
            return self.lex_number(start, line, bol);
        }

        if c == b'"' {
            self.pos = start + 1;
            let s = self.read_string()?;
            let mut t = self.make_token(Kind::STRING, start, line, bol);
            t.text = Some(s.into());
            return Ok(t);
        }

        if c == b'\'' {
            if let Some((end, ch)) = self.match_char(start)? {
                self.pos = end;
                let mut t = self.make_token(Kind::CHAR, start, line, bol);
                t.text = Some([ch].into());
                return Ok(t);
            }
            // RE_BAD_CHAR_ESCAPE: '(\\[^#])
            if self.at(start + 1) == b'\\' && start + 2 < self.len() && self.at(start + 2) != b'#' {
                return self.error_at(
                    self.pos,
                    format!("illegal backslash escape in string or character (\\{})", show(&[self.at(start + 2)])),
                );
            }
            if self.starts_with(start, b"''") {
                return self.error_at(self.pos, "illegal empty character literal ''".into());
            }
            self.pos = start + 1;
            return Ok(self.make_token(Kind::QUOTE, start, line, bol));
        }

        if c == b'{' {
            if let Some((kind, ext, delim, end)) = self.match_quoted_ext_start(start) {
                self.check_delim(delim)?;
                self.pos = end;
                let s = self.read_quoted_string(delim)?;
                let mut t = self.make_token(kind, start, line, bol);
                t.ext = Some(ext.into());
                t.text = Some(s.into());
                t.delim = Some(delim.into());
                return Ok(t);
            }
            if let Some((delim, end)) = self.match_quoted_start(start) {
                self.check_delim(delim)?;
                self.pos = end;
                let s = self.read_quoted_string(delim)?;
                let mut t = self.make_token(Kind::STRING, start, line, bol);
                t.text = Some(s.into());
                t.delim = Some(delim.into());
                return Ok(t);
            }
        }

        self.lex_symbol(start, line, bol)
    }

    /// The next token, skipping blanks and comments.
    fn next_token(&mut self) -> Res<Token> {
        loop {
            let pos = self.pos;
            if pos >= self.len() {
                return Ok(self.make_token(Kind::EOF, pos, self.line, self.bol));
            }
            let c = self.at(pos);
            if is_blank(c) {
                while is_blank(self.at(self.pos)) {
                    self.pos += 1;
                }
            } else if c == b'\n' || c == b'\r' {
                let Some(end) = self.match_newline(pos) else {
                    return self.error_at(self.pos, "illegal character '\\r'".into());
                };
                self.pos = end;
                self.newline(end);
            } else if self.starts_with(pos, b"(*") {
                self.skip_comment()?;
            } else if c == b'#' && pos == self.bol && self.try_directive()? {
                // (handled)
            } else {
                return self.lex_token();
            }
        }
    }
}

/// Fixed symbolic tokens. When one of these and a pattern (lex_symbol)
/// match the same length, the fixed token wins (as in lexer.mll, where
/// these rules come first).
#[derive(Clone, Copy)]
enum Fixed {
    Token(Kind),
    /// "*)": only the '*' is consumed (a STAR)
    StarRParen,
    /// ".~": reserved for MetaOCaml
    MetaOCaml,
}

const FIXED_SYMBOLS: &[(&str, Fixed)] = {
    use Fixed::Token as T;
    use Kind::*;
    &[
        ("&", T(AMPERSAND)),
        ("&&", T(AMPERAMPER)),
        ("`", T(BACKQUOTE)),
        ("(", T(LPAREN)),
        (")", T(RPAREN)),
        ("*", T(STAR)),
        (",", T(COMMA)),
        ("->", T(MINUSGREATER)),
        (".", T(DOT)),
        ("..", T(DOTDOT)),
        (":", T(COLON)),
        ("::", T(COLONCOLON)),
        (":=", T(COLONEQUAL)),
        (":>", T(COLONGREATER)),
        (";", T(SEMI)),
        (";;", T(SEMISEMI)),
        ("<", T(LESS)),
        ("<-", T(LESSMINUS)),
        ("=", T(EQUAL)),
        ("[", T(LBRACKET)),
        ("[|", T(LBRACKETBAR)),
        ("[<", T(LBRACKETLESS)),
        ("[>", T(LBRACKETGREATER)),
        ("]", T(RBRACKET)),
        ("{", T(LBRACE)),
        ("{<", T(LBRACELESS)),
        ("|", T(BAR)),
        ("||", T(BARBAR)),
        ("|]", T(BARRBRACKET)),
        (">", T(GREATER)),
        (">]", T(GREATERRBRACKET)),
        ("}", T(RBRACE)),
        (">}", T(GREATERRBRACE)),
        ("[@", T(LBRACKETAT)),
        ("[@@", T(LBRACKETATAT)),
        ("[@@@", T(LBRACKETATATAT)),
        ("[%", T(LBRACKETPERCENT)),
        ("[%%", T(LBRACKETPERCENTPERCENT)),
        ("!", T(BANG)),
        ("!=", T(INFIXOP0)),
        ("+", T(PLUS)),
        ("+.", T(PLUSDOT)),
        ("+=", T(PLUSEQ)),
        ("-", T(MINUS)),
        ("-.", T(MINUSDOT)),
        ("%", T(PERCENT)),
        ("~", T(TILDE)),
        ("?", T(QUESTION)),
        ("#", T(HASH)),
        ("*)", Fixed::StarRParen),
        (".~", Fixed::MetaOCaml),
    ]
};

fn char_for_backslash(c: u8) -> u8 {
    match c {
        b'n' => b'\n',
        b'r' => b'\r',
        b'b' => 0x08,
        b't' => b'\t',
        c => c,
    }
}

/// The delimiter of a quoted string {delim|...|delim} is lowercase.
fn valid_delim(delim: &[u8]) -> bool {
    !delim.iter().any(|&c| is_upper(c))
}

fn starts_identifier(c: u8) -> bool {
    is_identstart(c) || c >= 0xc0
}

/// Is the UTF-8 sequence valid, as Python's decoder says? Its first code
/// point.
fn valid_utf8_first(s: &[u8]) -> Option<u32> {
    std::str::from_utf8(s).ok().and_then(|s| s.chars().next()).map(|c| c as u32)
}

/// Does the identifier start with a capital letter? (Non-ASCII ones: the
/// Latin-9 capitals, as in the compiler's Misc.Utf8_lexeme.)
fn is_capitalized(name: &[u8]) -> bool {
    let c = name[0];
    if c < 0x80 {
        return is_upper(c);
    }
    match valid_utf8_first(name) {
        None => false,
        Some(cp) => {
            ((0xc0..=0xde).contains(&cp) && cp != 0xd7) || [0x160, 0x17d, 0x152, 0x178, 0x1e9e].contains(&cp)
        }
    }
}

/// The tokens of `text`, ending with EOF. `file` is the name used in
/// locations.
pub fn tokenize(text: &[u8], file: &Bytes) -> Result<Vec<Token>, LexError> {
    let mut lx = Lexer { text, file: file.clone(), pos: 0, line: 1, bol: 0, in_comment: false };
    let mut tokens = vec![];
    loop {
        let t = lx.next_token()?;
        let eof = t.kind == Kind::EOF;
        tokens.push(t);
        if eof {
            return Ok(tokens);
        }
    }
}
