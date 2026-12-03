//! The OCaml parser: recursive descent, with precedence climbing for infix
//! operators.
//!
//! The grammar follows parsing/parser.mly; precedences and associativities
//! are those of the tables in the OCaml manual. For expressions, from
//! loosest to tightest:
//!
//! ```text
//! let match fun function try      (extend as far to the right as possible)
//! ;                               right
//! if
//! <- :=                           right
//! ,
//! || or                           right
//! && &                            right
//! =... <... >... |... &... $... !=  left
//! @... ^...                       right
//! ::                              right
//! +... -...                       left
//! *... /... %... mod land lor lxor  left
//! **... lsl lsr asr               right
//! - -. (prefix)
//! application, constructor application  left
//! !... ~... (prefix)
//! ```
//!
//! Expressions starting with a keyword (let, fun, if...) may appear wherever
//! an operand is expected, e.g. `x + let y = 1 in y` or `f @@ fun x -> x`;
//! they then extend as far to the right as possible.
//!
//! For patterns, from loosest to tightest:
//!
//! ```text
//! as
//! |                               left
//! ,
//! ::                              right
//! constructor application
//! ```
//!
//! Type expressions are parsed (to know where they end) and then dropped.
//! Attributes ([@...], [@@...], [@@@...]) are skipped.
//!
//! Besides building the syntax tree, the parser records what it can see of
//! types, for the disambiguation of constructors and record fields (there is
//! no type checker, see disambiguate.rs): the other constructors of the
//! cases of a match (record_siblings), exception cases
//! (mark_exception_cases), type annotations (annotate), the module M of
//! `M.f C` (application_hints), and the type constructors of the arguments
//! of constructors and of the fields of records (type_name). See "Hints for
//! disambiguation" at the end.
//!
//! The entry points are parse_implementation and parse_interface.

use std::fmt;

use crate::ast::*;
use crate::runtime::floats;
use crate::lexer::{Kind, LexError, Token, tokenize};

/// A syntax error (or a lexical one): its message, with the position.
#[derive(Clone, Debug, PartialEq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<LexError> for ParseError {
    fn from(e: LexError) -> ParseError {
        ParseError(e.0)
    }
}

type Res<T> = Result<T, ParseError>;

// -- Token classes --

/// Infix operators: their precedence (higher binds tighter) and whether
/// they are right associative.
fn binary_operator(k: Kind) -> Option<(i32, bool)> {
    use Kind::*;
    Some(match k {
        OR | BARBAR => (1, true),
        AMPERSAND | AMPERAMPER => (2, true),
        INFIXOP0 | EQUAL | LESS | GREATER => (3, false),
        INFIXOP1 => (4, true),
        COLONCOLON => (5, true),
        INFIXOP2 | PLUS | MINUS | PLUSDOT | MINUSDOT | PLUSEQ => (6, false),
        INFIXOP3 | STAR | PERCENT => (7, false),
        INFIXOP4 => (8, true),
        _ => return None,
    })
}

/// Tokens that are operators (OPERATOR_NAMES in parser.py): Some with the
/// name of the identifier they stand for, or None for those whose value is
/// their name (INFIXOP0...); and not an operator at all: Err.
fn operator_token_name(k: Kind) -> Result<Option<&'static str>, ()> {
    use Kind::*;
    Ok(Some(match k {
        OR => "or",
        BARBAR => "||",
        AMPERSAND => "&",
        AMPERAMPER => "&&",
        EQUAL => "=",
        LESS => "<",
        GREATER => ">",
        PLUS => "+",
        MINUS => "-",
        PLUSDOT => "+.",
        MINUSDOT => "-.",
        PLUSEQ => "+=",
        STAR => "*",
        PERCENT => "%",
        COLONEQUAL => ":=",
        BANG => "!",
        INFIXOP0 | INFIXOP1 | INFIXOP2 | INFIXOP3 | INFIXOP4 | PREFIXOP | HASHOP | LETOP | ANDOP => return Ok(None),
        _ => return Err(()),
    }))
}

fn is_operator(k: Kind) -> bool {
    operator_token_name(k).is_ok()
}

/// Tokens that can start an argument of an application (a "simple" expr).
fn is_simple_expr_start(k: Kind) -> bool {
    use Kind::*;
    matches!(
        k,
        INT | FLOAT
            | CHAR
            | STRING
            | TRUE
            | FALSE
            | LIDENT
            | UIDENT
            | LPAREN
            | BEGIN
            | LBRACKET
            | LBRACE
            | BACKQUOTE
            | PREFIXOP
            | BANG
            | LBRACKETBAR
            | WHILE
            | FOR
            | LBRACKETPERCENT
            | OBJECT
    )
}

/// Tokens starting a labelled argument or parameter.
fn is_label_start(k: Kind) -> bool {
    matches!(k, Kind::LABEL | Kind::OPTLABEL | Kind::TILDE | Kind::QUESTION)
}

/// Prefix keywords of applications (they cannot start an argument).
fn is_application_keyword(k: Kind) -> bool {
    k == Kind::ASSERT || k == Kind::LAZY
}

/// Keywords starting an expression that extends as far right as possible.
fn is_keyword_expr_start(k: Kind) -> bool {
    use Kind::*;
    matches!(k, LET | FUN | FUNCTION | MATCH | TRY | IF | LETOP)
}

/// Tokens that can start a simple pattern (e.g. a function parameter).
fn is_simple_pattern_start(k: Kind) -> bool {
    use Kind::*;
    matches!(
        k,
        UNDERSCORE
            | LIDENT
            | UIDENT
            | LPAREN
            | LBRACKET
            | LBRACE
            | BACKQUOTE
            | INT
            | FLOAT
            | CHAR
            | STRING
            | TRUE
            | FALSE
            | MINUS
            | PLUS
            | LBRACKETBAR
            | HASH
    )
}

/// Brackets, for skipping balanced token sequences (attributes, and some
/// type expressions).
fn is_opening_bracket(k: Kind) -> bool {
    use Kind::*;
    matches!(
        k,
        LBRACKET
            | LBRACKETBAR
            | LBRACKETLESS
            | LBRACKETGREATER
            | LBRACKETAT
            | LBRACKETATAT
            | LBRACKETATATAT
            | LBRACKETPERCENT
            | LBRACKETPERCENTPERCENT
            | LPAREN
            | LBRACE
            | LBRACELESS
            | BEGIN
            | STRUCT
            | SIG
            | OBJECT
    )
}

fn is_closing_bracket(k: Kind) -> bool {
    use Kind::*;
    matches!(k, RBRACKET | BARRBRACKET | GREATERRBRACKET | RPAREN | RBRACE | GREATERRBRACE | END)
}

/// Tokens that can appear before a type parameter: variance and
/// injectivity annotations (+ - ! +! -! !+ !-).
fn is_variance_token(k: Kind) -> bool {
    use Kind::*;
    matches!(k, PLUS | MINUS | BANG | PREFIXOP | INFIXOP2)
}

/// Indexing: brackets after a DOTOP, the suffix of the operator's name,
/// and the closing bracket.
fn is_index_bracket(k: Kind) -> bool {
    matches!(k, Kind::LPAREN | Kind::LBRACKET | Kind::LBRACE)
}

fn index_suffix(k: Kind) -> &'static [u8] {
    match k {
        Kind::LPAREN => b"()",
        Kind::LBRACKET => b"[]",
        _ => b"{}",
    }
}

fn index_closing(k: Kind) -> Kind {
    match k {
        Kind::LPAREN => Kind::RPAREN,
        Kind::LBRACKET => Kind::RBRACKET,
        _ => Kind::RBRACE,
    }
}

/// Name of the parameter introduced by `function`; it cannot clash with a
/// real identifier since it contains a space.
const FUNCTION_PARAM: &[u8] = b"function arg";

// -- Names and nodes --

fn name(s: &[u8]) -> Name {
    s.into()
}

fn concat(parts: &[&[u8]]) -> Name {
    parts.concat().into()
}

/// "M.N.C" from the names M, N, C
fn dotted(names: &[Name]) -> Name {
    let mut s = names[0].to_vec();
    for n in &names[1..] {
        s.push(b'.');
        s.extend_from_slice(n);
    }
    s.into()
}

/// The part after the last dot of a dotted name.
fn last_component(name: &Name) -> Name {
    match name.iter().rposition(|&c| c == b'.') {
        Some(i) => name[i + 1..].into(),
        None => name.clone(),
    }
}

fn path(names: Vec<Name>) -> Path {
    names.into()
}

fn path1(module: &[u8]) -> Path {
    path(vec![name(module)])
}

/// The value of a token: its name, for identifiers.
fn value(tok: &Token) -> Name {
    tok.text.clone().expect("a token with a value")
}

fn location(tok: &Token) -> Option<Loc> {
    Some(Loc { file: tok.file.clone(), line: tok.line, col: tok.col, end_col: 0 })
}

/// The location of an identifier: also its end column.
fn var_location(tok: &Token) -> Option<Loc> {
    Some(Loc { file: tok.file.clone(), line: tok.line, col: tok.col, end_col: tok.end_col })
}

fn make_var(name: Name, path: Option<Path>, loc: Option<Loc>) -> Expr {
    Expr::Var { name, path, loc }
}

fn var(s: &[u8]) -> Expr {
    make_var(name(s), None, None)
}

fn make_construct(name: Name, arg: Option<Expr>, where_: Option<Loc>) -> Expr {
    Expr::Construct { name, arg: arg.map(Box::new), where_, annot: None, applied_in: None }
}

fn make_apply(func: Expr, args: Vec<Expr>) -> Expr {
    Expr::Apply { func: Box::new(func), args, labels: None }
}

fn make_apply2(func: Expr, a: Expr, b: Option<Expr>) -> Expr {
    let mut args = vec![a];
    args.extend(b);
    make_apply(func, args)
}

fn make_param(label: Name, optional: bool, pat: Pat, default: Option<Expr>) -> Param {
    Param { label, optional, pat, default }
}

fn pat(desc: PatDesc, loc: Option<Loc>) -> Pat {
    Pat { desc, loc }
}

fn make_pvar(name: Name, loc: Option<Loc>) -> Pat {
    pat(PatDesc::PVar { name, annot: None }, loc)
}

/// (syntax.py: PConstruct.where is its loc when it is made)
fn make_pconstruct(name: Name, arg: Option<Pat>, loc: Option<Loc>) -> Pat {
    let desc =
        PatDesc::PConstruct { name, arg: arg.map(Box::new), siblings: Siblings::None, annot: None, where_: loc.clone() };
    pat(desc, loc)
}

fn make_ptuple2(a: Pat, b: Pat, loc: Option<Loc>) -> Pat {
    pat(PatDesc::PTuple(vec![a, b]), loc)
}

fn make_por(left: Pat, right: Pat, loc: Option<Loc>) -> Pat {
    pat(PatDesc::POr(Box::new(left), Box::new(right)), loc)
}

fn make_let(rec_: bool, bindings: Vec<Binding>, body: Expr, loc: Option<Loc>) -> Expr {
    Expr::Let { rec_, bindings, body: Box::new(body), loc }
}

fn make_unit() -> Expr {
    make_construct(name(b"()"), None, None)
}

/// The parameters of a type, as given by its arrows (for `external`): a
/// list of (label, optional).
type TypeParams = Vec<(Name, bool)>;

/// The parameters of a functor: (name, mtype); None for `()`.
type FunctorParams = Vec<(Option<Name>, Option<ModType>)>;

// -- The parser --

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    /// The file parsed. (The tokens have the file given by line
    /// directives, if any: that is the file of locations, while type
    /// declarations need the real one, see TypeDecl.)
    file: Bytes,
    /// see parse_annotation
    type_head: Option<Path>,
}

fn error_at<T>(tok: &Token, message: &str) -> Res<T> {
    Err(ParseError(format!("{}:{}:{}: {}", crate::lexer::show(&tok.file), tok.line, tok.col, message)))
}

impl Parser {
    fn peek(&self, offset: usize) -> &Token {
        let i = self.pos + offset;
        &self.tokens[i.min(self.tokens.len() - 1)]
    }

    fn kind(&self, offset: usize) -> Kind {
        self.peek(offset).kind
    }

    fn advance(&mut self) -> Token {
        let tok = self.tokens[self.pos].clone();
        if tok.kind != Kind::EOF {
            self.pos += 1;
        }
        tok
    }

    /// Consume the next token if it has the given kind.
    fn accept(&mut self, k: Kind) -> Option<Token> {
        if self.kind(0) == k { Some(self.advance()) } else { None }
    }

    fn accepts(&mut self, k: Kind) -> bool {
        self.accept(k).is_some()
    }

    fn error<T>(&self, message: Option<&str>) -> Res<T> {
        let tok = self.peek(0);
        error_at(tok, &format!("{} (at {})", message.unwrap_or("syntax error"), tok.kind.name()))
    }

    fn expect(&mut self, k: Kind) -> Res<Token> {
        if self.kind(0) != k {
            return self.error(Some(&format!("expected {}", k.name())));
        }
        Ok(self.advance())
    }

    // -- Token helpers --

    /// Give an expression in parentheses (or begin ... end) the location
    /// of the parentheses, from `opening` to the closing one, the token
    /// just read (see syntax.py): for an identifier, its start and end
    /// columns (__LOC__ and the like), otherwise its start.
    fn relocate(&self, mut e: Expr, opening: &Token) -> Expr {
        let closing = &self.tokens[self.pos - 1];
        match &mut e {
            Expr::Var { loc, .. } => {
                *loc = Some(Loc {
                    file: opening.file.clone(),
                    line: opening.line,
                    col: opening.col,
                    end_col: closing.end_col,
                })
            }
            Expr::Let { loc, .. } | Expr::Match { loc, .. } => *loc = location(opening),
            _ => {}
        }
        e
    }

    /// The same for a pattern.
    fn relocate_pattern(&self, mut p: Pat, opening: &Token) -> Pat {
        p.loc = location(opening);
        p
    }

    /// `item; ...; item [;]` up to the token `closing` (read): the items.
    fn parse_semi_list<T>(&mut self, parse_item: fn(&mut Parser) -> Res<T>, closing: Kind) -> Res<Vec<T>> {
        let mut items = vec![];
        while self.kind(0) != closing {
            items.push(parse_item(self)?);
            if !self.accepts(Kind::SEMI) {
                break;
            }
        }
        self.expect(closing)?;
        Ok(items)
    }

    /// Skip an opening bracket and everything up to the matching closing
    /// bracket.
    fn skip_balanced(&mut self) -> Res<()> {
        let mut depth = 0;
        loop {
            let tok = self.advance();
            if is_opening_bracket(tok.kind) {
                depth += 1;
            } else if is_closing_bracket(tok.kind) {
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
            } else if tok.kind == Kind::EOF {
                return self.error(Some("unbalanced brackets"));
            }
        }
    }

    /// Skip attributes `[@...]` (of an expression, a pattern, a type...).
    fn skip_attributes(&mut self) -> Res<()> {
        while self.kind(0) == Kind::LBRACKETAT {
            self.skip_balanced()?;
        }
        Ok(())
    }

    /// At `[@...` or `[@@...`: the (dotted) name of the attribute.
    fn attribute_name(&self) -> Vec<u8> {
        let mut name: Vec<u8> = vec![];
        let mut i = 1;
        while self.kind(i) == Kind::LIDENT || self.kind(i) == Kind::UIDENT {
            if !name.is_empty() {
                name.push(b'.');
            }
            name.extend_from_slice(self.peek(i).text());
            if self.kind(i + 1) != Kind::DOT {
                break;
            }
            i += 2;
        }
        name
    }

    /// Skip attributes `[@@...]` (of an item of a structure or signature).
    fn skip_item_attributes(&mut self) -> Res<()> {
        while self.kind(0) == Kind::LBRACKETATAT {
            self.skip_balanced()?;
        }
        Ok(())
    }

    fn parse_ident(&mut self) -> Res<Name> {
        let tok = self.advance();
        if tok.kind != Kind::UIDENT && tok.kind != Kind::LIDENT {
            self.pos -= 1;
            return self.error(Some("expected an identifier"));
        }
        Ok(value(&tok))
    }

    /// Are we at `op )`, after a `(`? (as in `( + )` or `( .%() )`)
    fn at_operator_in_parens(&self) -> bool {
        if self.kind(0) == Kind::DOTOP && is_index_bracket(self.kind(1)) {
            return true;
        }
        is_operator(self.kind(0)) && self.kind(1) == Kind::RPAREN
    }

    /// `op )` after a `(`: the name of the operator.
    fn parse_operator_in_parens(&mut self) -> Res<Name> {
        let tok = self.advance();
        if tok.kind == Kind::DOTOP {
            // ( .%() ), ( .%[]<- )...
            let mut name = [b".", value(&tok).as_ref(), index_suffix(self.kind(0))].concat();
            let opening = self.advance().kind;
            self.expect(index_closing(opening))?;
            if self.accepts(Kind::LESSMINUS) {
                name.extend_from_slice(b"<-");
            }
            self.expect(Kind::RPAREN)?;
            return Ok(name.into());
        }
        self.expect(Kind::RPAREN)?;
        Ok(operator_name(&tok))
    }

    // -- Structures --

    /// Structure items, up to the token `end` (not consumed): a whole
    /// implementation file, or the contents of `struct ... end`.
    fn parse_structure(&mut self, end: Kind) -> Res<Vec<StrItem>> {
        let mut items = vec![];
        loop {
            while self.accepts(Kind::SEMISEMI) {}
            if self.kind(0) == end {
                return Ok(items);
            }
            items.push(self.parse_structure_item()?);
        }
    }

    fn parse_structure_item(&mut self) -> Res<StrItem> {
        let k = self.kind(0);
        if k == Kind::LBRACKETATATAT {
            // A floating attribute: an item that does nothing.
            self.skip_balanced()?;
            return Ok(StrItem::SEval(make_unit()));
        }
        if k == Kind::TYPE {
            self.advance();
            if let Some(decls) = self.try_parse_type_extension()? {
                return Ok(StrItem::STypeExtension(decls));
            }
            return Ok(StrItem::SType(self.parse_type_declarations()?));
        }
        if k == Kind::EXTERNAL {
            self.advance();
            self.skip_attributes()?;
            let name =
                if self.accepts(Kind::LPAREN) { self.parse_operator_in_parens()? } else { value(&self.expect(Kind::LIDENT)?) };
            self.expect(Kind::COLON)?;
            let params = self.parse_poly_type()?;
            self.expect(Kind::EQUAL)?;
            // (the bytecode one)
            let prim = value(&self.expect(Kind::STRING)?);
            while self.accepts(Kind::STRING) {}
            self.skip_item_attributes()?;
            return Ok(StrItem::SExternal { name, params, prim });
        }
        if k == Kind::EXCEPTION {
            self.advance();
            self.skip_attributes()?;
            let decl = self.parse_constructor_declaration()?;
            let alias = if self.accepts(Kind::EQUAL) { Some(self.parse_constructor_path()?) } else { None };
            self.skip_item_attributes()?;
            return Ok(StrItem::SException { decl, alias });
        }
        if k == Kind::MODULE && self.kind(1) == Kind::TYPE {
            self.advance();
            self.advance();
            let name = self.parse_ident()?;
            let mtype = if self.accepts(Kind::EQUAL) { Some(self.parse_module_type()?) } else { None };
            self.skip_item_attributes()?;
            return Ok(StrItem::SModuleType { name, mtype });
        }
        if k == Kind::MODULE && self.kind(1) == Kind::REC {
            self.advance();
            self.advance();
            let mut bindings = vec![];
            loop {
                let name = value(&self.expect(Kind::UIDENT)?);
                self.expect(Kind::COLON)?;
                let mtype = self.parse_module_type()?;
                self.expect(Kind::EQUAL)?;
                let mexpr = self.parse_module_expr()?;
                self.skip_item_attributes()?;
                bindings.push((name, mtype, mexpr));
                if !self.accepts(Kind::AND) {
                    return Ok(StrItem::SRecModules(bindings));
                }
            }
        }
        if k == Kind::MODULE && (self.kind(1) == Kind::UIDENT || self.kind(1) == Kind::UNDERSCORE) {
            // (module _ = M: evaluated for its effects, bound to no name)
            self.advance();
            let tok = self.advance();
            let name = tok.text.clone().unwrap_or_else(|| name(b"_"));
            let mexpr = self.parse_module_binding_body(Kind::EQUAL)?;
            self.skip_item_attributes()?;
            return Ok(StrItem::SModule { name, mexpr });
        }
        if k == Kind::OPEN || k == Kind::INCLUDE {
            self.advance();
            // open! M
            self.accept(Kind::BANG);
            self.skip_attributes()?;
            let mexpr = self.parse_module_expr()?;
            self.skip_item_attributes()?;
            return Ok(if k == Kind::OPEN { StrItem::SOpen(mexpr) } else { StrItem::SInclude(mexpr) });
        }
        if k == Kind::LET && !matches!(self.kind(1), Kind::EXCEPTION | Kind::MODULE | Kind::OPEN) {
            let let_ = self.advance();
            self.skip_attributes()?;
            let rec_ = self.accepts(Kind::REC);
            let bindings = self.parse_let_bindings()?;
            if self.accepts(Kind::IN) {
                // Not a definition after all: a `let ... in ...` expression.
                let body = self.parse_seq_expr()?;
                return Ok(StrItem::SEval(make_let(rec_, bindings, body, location(&let_))));
            }
            return Ok(StrItem::SLet { rec_, bindings });
        }
        Ok(StrItem::SEval(self.parse_seq_expr()?))
    }

    // -- Expressions --

    fn starts_expr(&self) -> bool {
        let k = self.kind(0);
        is_simple_expr_start(k)
            || is_keyword_expr_start(k)
            || is_application_keyword(k)
            || matches!(k, Kind::MINUS | Kind::MINUSDOT | Kind::PLUS | Kind::PLUSDOT)
    }

    /// `e1; e2; ...` (a trailing `;` is allowed).
    fn parse_seq_expr(&mut self) -> Res<Expr> {
        let e = self.parse_expr()?;
        if self.accepts(Kind::SEMI) && self.starts_expr() {
            let second = self.parse_seq_expr()?;
            return Ok(Expr::Sequence(Box::new(e), Box::new(second)));
        }
        Ok(e)
    }

    /// `e1, ..., en` (or just e1).
    fn parse_tuple(&mut self) -> Res<Expr> {
        let mut items = vec![self.parse_tuple_component()?];
        while self.accepts(Kind::COMMA) {
            items.push(self.parse_tuple_component()?);
        }
        if items.len() == 1 {
            return Ok(items.pop().unwrap());
        }
        Ok(Expr::Tuple(items))
    }

    /// An expression without `;` at the top: `:=`, `<-` and below.
    fn parse_expr(&mut self) -> Res<Expr> {
        let lhs = self.parse_tuple()?;
        if self.kind(0) == Kind::COLONEQUAL {
            self.advance();
            let rhs = self.parse_expr()?;
            return Ok(make_apply2(var(b":="), lhs, Some(rhs)));
        }
        if self.kind(0) == Kind::LESSMINUS {
            let tok = self.advance();
            let rhs = self.parse_expr()?;
            return match lhs {
                Expr::Field { expr, name, .. } => Ok(Expr::SetField { expr, name, value: Box::new(rhs) }),
                Expr::Apply { func, mut args, .. } if is_index_getter(&func) => {
                    args.push(rhs);
                    Ok(make_apply(index_setter(&func), args))
                }
                _ => error_at(&tok, "invalid left-hand side for <-"),
            };
        }
        Ok(lhs)
    }

    /// A component of a tuple. Components of labelled tuples (`~x`,
    /// `~x:e`) are ordinary components at run time: labels are dropped
    /// (the compiler sources write them in the order of the type).
    fn parse_tuple_component(&mut self) -> Res<Expr> {
        let k = self.kind(0);
        if k == Kind::LABEL {
            self.advance();
            return self.parse_binary(0);
        }
        if k == Kind::TILDE && (self.kind(1) == Kind::LIDENT || self.kind(1) == Kind::LPAREN) {
            return Ok(self.parse_labelled_arg()?.1);
        }
        self.parse_binary(0)
    }

    /// Precedence climbing over the binary operators.
    fn parse_binary(&mut self, min_prec: i32) -> Res<Expr> {
        let mut lhs = self.parse_unary()?;
        loop {
            // `expr [@attr]`
            self.skip_attributes()?;
            let tok = self.peek(0).clone();
            let Some((prec, right)) = binary_operator(tok.kind) else {
                return Ok(lhs);
            };
            if prec < min_prec {
                return Ok(lhs);
            }
            self.advance();
            let rhs = self.parse_binary(if right { prec } else { prec + 1 })?;
            lhs = if tok.kind == Kind::COLONCOLON {
                make_construct(name(b"::"), Some(Expr::Tuple(vec![lhs, rhs])), None)
            } else {
                make_apply2(make_var(operator_name(&tok), None, None), lhs, Some(rhs))
            };
        }
    }

    fn parse_unary(&mut self) -> Res<Expr> {
        let k = self.kind(0);
        if is_keyword_expr_start(k) {
            return self.parse_keyword_expr();
        }
        if matches!(k, Kind::MINUS | Kind::MINUSDOT | Kind::PLUS | Kind::PLUSDOT) {
            self.advance();
            let arg = self.parse_unary()?;
            return Ok(unary_operator(k, arg));
        }
        self.parse_application()
    }

    fn parse_application(&mut self) -> Res<Expr> {
        let k = self.kind(0);
        let mut head;
        if k == Kind::UIDENT {
            head = self.parse_uident_expr()?;
            if let Expr::Construct { arg, .. } = &mut head {
                // Constructor application: `C arg` takes one simple
                // expression.
                if is_simple_expr_start(self.kind(0)) {
                    *arg = Some(Box::new(self.parse_simple_expr()?));
                }
            } else {
                head = self.parse_postfix(head)?;
            }
        } else if is_application_keyword(k) {
            let tok = self.advance();
            let arg = Box::new(self.parse_simple_expr()?);
            return Ok(if k == Kind::ASSERT {
                Expr::Assert { cond: arg, keyword_loc: location(&tok) }
            } else {
                Expr::Lazy(arg)
            });
        } else if self.kind(0) == Kind::BACKQUOTE {
            head = self.parse_variant_tag_expr()?;
        } else {
            head = self.parse_simple_expr()?;
        }
        let mut args = vec![];
        let mut labels = vec![];
        loop {
            let k = self.kind(0);
            if is_simple_expr_start(k) {
                labels.push(name(b""));
                args.push(self.parse_simple_expr()?);
            } else if is_label_start(k) {
                let (label, arg) = self.parse_labelled_arg()?;
                labels.push(label);
                args.push(arg);
            } else {
                break;
            }
        }
        if !args.is_empty() {
            let final_labels = application_hints(&head, &mut args, labels);
            let all_unlabelled = final_labels.iter().all(|l| l.is_empty());
            return Ok(Expr::Apply {
                func: Box::new(head),
                args,
                labels: if all_unlabelled { None } else { Some(final_labels) },
            });
        }
        Ok(head)
    }

    /// `` `A `` or `` `A e `` at the head of an application.
    fn parse_variant_tag_expr(&mut self) -> Res<Expr> {
        let tag = self.parse_variant_tag()?;
        let arg = if is_simple_expr_start(self.kind(0)) { Some(Box::new(self.parse_simple_expr()?)) } else { None };
        Ok(Expr::Variant { tag, arg })
    }

    /// `~l`, `~l:e`, `~(l : t)`, `?l`, `?l:e`, `?(l : t)`: the label ("~l"
    /// or "?l") and the expression.
    fn parse_labelled_arg(&mut self) -> Res<(Name, Expr)> {
        let tok = self.advance();
        let prefix: &[u8] = if tok.kind == Kind::LABEL || tok.kind == Kind::TILDE { b"~" } else { b"?" };
        if tok.kind == Kind::LABEL || tok.kind == Kind::OPTLABEL {
            let label = concat(&[prefix, &value(&tok)]);
            return Ok((label, self.parse_simple_expr()?));
        }
        let name = self.parse_punned_label()?;
        Ok((concat(&[prefix, &name]), make_var(name, None, None)))
    }

    /// After `~` or `?`: `x` or `(x : t)`; returns x.
    fn parse_punned_label(&mut self) -> Res<Name> {
        if !self.accepts(Kind::LPAREN) {
            return Ok(value(&self.expect(Kind::LIDENT)?));
        }
        let name = value(&self.expect(Kind::LIDENT)?);
        if self.accepts(Kind::COLON) {
            self.parse_core_type()?;
        }
        self.expect(Kind::RPAREN)?;
        Ok(name)
    }

    /// `` `Name ``: the name.
    fn parse_variant_tag(&mut self) -> Res<Name> {
        self.expect(Kind::BACKQUOTE)?;
        let tok = self.advance();
        if tok.kind != Kind::UIDENT && tok.kind != Kind::LIDENT {
            self.pos -= 1;
            return self.error(Some("expected a polymorphic variant tag"));
        }
        Ok(value(&tok))
    }

    /// A simple expression, followed by any number of field accesses
    /// `e.f` and indexing operations `e.(i)`, `e.[i]`, `e.%(i)`.
    fn parse_simple_expr(&mut self) -> Res<Expr> {
        let e = self.parse_simple_expr_base()?;
        self.parse_postfix(e)
    }

    /// `(e)`, `[e]` or `{e}` after a dot.
    fn parse_index(&mut self) -> Res<Expr> {
        let close = index_closing(self.advance().kind);
        let e = self.parse_seq_expr()?;
        self.expect(close)?;
        Ok(e)
    }

    /// Field accesses and indexing operations after `e`.
    fn parse_postfix(&mut self, mut e: Expr) -> Res<Expr> {
        loop {
            let (k, k1) = (self.kind(0), self.kind(1));
            if k == Kind::DOT && (k1 == Kind::LIDENT || k1 == Kind::UIDENT) && self.at_field_label(1) {
                self.advance();
                let where_ = location(self.peek(0));
                let name = self.parse_field_label()?;
                e = Expr::Field { expr: Box::new(e), name, where_ };
            } else if k == Kind::DOT && (k1 == Kind::LPAREN || k1 == Kind::LBRACKET) {
                self.advance();
                let module: &[u8] = if k1 == Kind::LPAREN { b"Array" } else { b"String" };
                let get = make_var(name(b"get"), Some(path1(module)), None);
                let index = self.parse_index()?;
                e = make_apply2(get, e, Some(index));
            } else if k == Kind::DOTOP && is_index_bracket(k1) {
                // user-defined indexing operator, e.g. .%() or .%{}
                let op = value(&self.advance());
                let name = concat(&[b".", &op, index_suffix(k1)]);
                let index = self.parse_index()?;
                e = make_apply2(make_var(name, None, None), e, Some(index));
            } else if k == Kind::DOT && self.at_qualified_index_operator() {
                // the same, from a module: e.M.%(i), e.M.N.%[i]
                self.advance();
                let mut names = vec![value(&self.advance())];
                while self.kind(0) == Kind::DOT {
                    self.advance();
                    names.push(value(&self.advance()));
                }
                let op = value(&self.advance());
                let name = concat(&[b".", &op, index_suffix(self.kind(0))]);
                let index = self.parse_index()?;
                e = make_apply2(make_var(name, Some(path(names)), None), e, Some(index));
            } else {
                return Ok(e);
            }
        }
    }

    /// At `.M.N.%(`? (`.M` is lexed DOT UIDENT, `.%` DOTOP)
    fn at_qualified_index_operator(&self) -> bool {
        let mut i = 1;
        while self.kind(i) == Kind::UIDENT {
            if self.kind(i + 1) == Kind::DOTOP {
                return is_index_bracket(self.kind(i + 2));
            }
            if self.kind(i + 1) != Kind::DOT {
                return false;
            }
            i += 2;
        }
        false
    }

    /// Is there a field label `f` or `M.N.f` at offset i?
    fn at_field_label(&self, mut i: usize) -> bool {
        while self.kind(i) == Kind::UIDENT && self.kind(i + 1) == Kind::DOT {
            i += 2;
        }
        self.kind(i) == Kind::LIDENT
    }

    /// `f` or `M.N.f`: the (dotted) name.
    fn parse_field_label(&mut self) -> Res<Name> {
        let mut names = vec![];
        while self.kind(0) == Kind::UIDENT {
            names.push(value(&self.advance()));
            self.expect(Kind::DOT)?;
        }
        names.push(value(&self.expect(Kind::LIDENT)?));
        Ok(dotted(&names))
    }

    /// At an uppercase identifier: a constructor `M.C` (returned as a
    /// Construct without argument), a value `M.x` or `M.( + )`, or a local
    /// open `M.(e)`, `M.[e]`, `M.{e}`, `M.[|e|]`.
    fn parse_uident_expr(&mut self) -> Res<Expr> {
        let first = self.expect(Kind::UIDENT)?;
        let mut names = vec![value(&first)];
        while self.kind(0) == Kind::DOT {
            let k1 = self.kind(1);
            if k1 == Kind::UIDENT {
                self.advance();
                names.push(value(&self.advance()));
            } else if k1 == Kind::LIDENT {
                self.advance();
                let tok = self.advance();
                return Ok(make_var(value(&tok), Some(path(names)), var_location(&tok)));
            } else if k1 == Kind::LPAREN {
                self.advance();
                let lparen = self.advance();
                if self.at_operator_in_parens() {
                    return Ok(make_var(self.parse_operator_in_parens()?, Some(path(names)), None));
                }
                let body = if self.accepts(Kind::RPAREN) {
                    make_unit()
                } else {
                    let body = self.parse_seq_expr()?;
                    if self.accepts(Kind::COLON) {
                        self.parse_core_type()?;
                    }
                    self.expect(Kind::RPAREN)?;
                    body
                };
                let body = self.relocate(body, &lparen);
                return Ok(Expr::LetOpen { mexpr: Box::new(ModExpr::MPath(path(names))), body: Box::new(body) });
            } else if k1 == Kind::LBRACKET || k1 == Kind::LBRACE || k1 == Kind::LBRACKETBAR {
                self.advance();
                let body = self.parse_simple_expr_base()?;
                return Ok(Expr::LetOpen { mexpr: Box::new(ModExpr::MPath(path(names))), body: Box::new(body) });
            } else {
                break;
            }
        }
        Ok(make_construct(dotted(&names), None, location(&first)))
    }

    fn parse_simple_expr_base(&mut self) -> Res<Expr> {
        let tok = self.advance();
        let k = tok.kind;
        match k {
            Kind::INT | Kind::FLOAT | Kind::CHAR | Kind::STRING => return Ok(Expr::Const(constant(&tok)?)),
            Kind::TRUE => return Ok(make_construct(name(b"true"), None, None)),
            Kind::FALSE => return Ok(make_construct(name(b"false"), None, None)),
            Kind::LIDENT => return Ok(make_var(value(&tok), None, var_location(&tok))),
            Kind::UIDENT => {
                self.pos -= 1;
                return self.parse_uident_expr();
            }
            Kind::BACKQUOTE => {
                self.pos -= 1;
                return Ok(Expr::Variant { tag: self.parse_variant_tag()?, arg: None });
            }
            Kind::OBJECT => {
                let mut vals = vec![];
                while !self.accepts(Kind::END) {
                    if !self.accepts(Kind::VAL) {
                        return self.error(Some("only objects with instance variables and no methods are supported"));
                    }
                    self.accept(Kind::MUTABLE);
                    self.expect(Kind::LIDENT)?;
                    self.expect(Kind::EQUAL)?;
                    vals.push(self.parse_seq_expr()?);
                }
                return Ok(Expr::Object(vals));
            }
            Kind::LBRACKETPERCENT => {
                let name = self.parse_mtype_path()?;
                if name.len() == 1 && &*name[0] == b"extension_constructor" {
                    let constructor = self.parse_constructor_path()?;
                    self.expect(Kind::RBRACKET)?;
                    return Ok(Expr::ExtensionConstructor(constructor));
                }
                if !(name.len() == 2 && &*name[0] == b"atomic" && &*name[1] == b"loc") {
                    return error_at(&tok, &format!("unsupported extension {}", crate::lexer::show(&dotted(&name))));
                }
                let e = self.parse_seq_expr()?;
                self.expect(Kind::RBRACKET)?;
                let Expr::Field { expr, name, .. } = e else {
                    return error_at(&tok, "[%atomic.loc] expects a field");
                };
                return Ok(Expr::AtomicLoc { expr, field: name });
            }
            Kind::LBRACKETBAR => return Ok(Expr::Array(self.parse_semi_list(Parser::parse_expr, Kind::BARRBRACKET)?)),
            Kind::WHILE => {
                let cond = Box::new(self.parse_seq_expr()?);
                self.expect(Kind::DO)?;
                let body = Box::new(self.parse_seq_expr()?);
                self.expect(Kind::DONE)?;
                return Ok(Expr::While { cond, body });
            }
            Kind::FOR => {
                let var = if self.accepts(Kind::UNDERSCORE) { None } else { Some(value(&self.expect(Kind::LIDENT)?)) };
                self.expect(Kind::EQUAL)?;
                let start = Box::new(self.parse_seq_expr()?);
                let upward = self.advance();
                if upward.kind != Kind::TO && upward.kind != Kind::DOWNTO {
                    return error_at(&upward, "expected to or downto");
                }
                let stop = Box::new(self.parse_seq_expr()?);
                self.expect(Kind::DO)?;
                let body = Box::new(self.parse_seq_expr()?);
                self.expect(Kind::DONE)?;
                return Ok(Expr::For { var, start, stop, upward: upward.kind == Kind::TO, body });
            }
            Kind::PREFIXOP | Kind::BANG => {
                // binds tighter than field access and indexing: !r.f is
                // (!r).f
                let arg = self.parse_simple_expr_base()?;
                return Ok(make_apply2(make_var(operator_name(&tok), None, None), arg, None));
            }
            Kind::BEGIN => {
                if self.accepts(Kind::END) {
                    return Ok(make_unit());
                }
                let e = self.parse_seq_expr()?;
                self.expect(Kind::END)?;
                return Ok(self.relocate(e, &tok));
            }
            Kind::LPAREN => {
                if self.accepts(Kind::RPAREN) {
                    return Ok(make_unit());
                }
                if self.at_operator_in_parens() {
                    return Ok(make_var(self.parse_operator_in_parens()?, None, None));
                }
                if self.accepts(Kind::MODULE) {
                    // (module M), (module M : S): a first-class module
                    let mut mexpr = self.parse_module_expr()?;
                    if self.accepts(Kind::COLON) {
                        let mtype = self.parse_package_type()?;
                        mexpr = ModExpr::MConstraint { mexpr: Box::new(mexpr), mtype: Box::new(mtype) };
                    }
                    self.expect(Kind::RPAREN)?;
                    return Ok(Expr::Pack(Box::new(mexpr)));
                }
                let mut e = self.parse_seq_expr()?;
                // Type constraints and coercions: (e : t), (e :> t),
                // (e : t :> u)
                if self.accepts(Kind::COLON) {
                    let path = self.parse_annotation()?;
                    annotate(&mut e, &path);
                }
                if self.accepts(Kind::COLONGREATER) {
                    self.parse_core_type()?;
                }
                self.expect(Kind::RPAREN)?;
                return Ok(self.relocate(e, &tok));
            }
            Kind::LBRACE => return self.parse_record_expr(),
            Kind::LBRACKET => return Ok(list_expr(self.parse_semi_list(Parser::parse_expr, Kind::RBRACKET)?)),
            _ => {}
        }
        self.pos -= 1;
        self.error(None)
    }

    /// After `{`: `f1 = e1; ...}` or `e with f1 = e1; ...}`. A field
    /// without `= e` stands for `f = f` (punning).
    fn parse_record_expr(&mut self) -> Res<Expr> {
        let mut i = 0;
        while self.kind(i) == Kind::UIDENT && self.kind(i + 1) == Kind::DOT {
            i += 2;
        }
        let after = self.kind(i + 1);
        let mut base = None;
        if !(self.kind(i) == Kind::LIDENT && matches!(after, Kind::EQUAL | Kind::SEMI | Kind::RBRACE | Kind::COLON)) {
            base = Some(Box::new(self.parse_simple_expr()?));
            self.expect(Kind::WITH)?;
        }
        let mut fields = vec![];
        while self.kind(0) != Kind::RBRACE {
            let name = self.parse_field_label()?;
            if self.accepts(Kind::COLON) {
                self.parse_core_type()?;
            }
            let e = if self.accepts(Kind::EQUAL) {
                self.parse_expr()?
            } else {
                make_var(last_component(&name), None, None)
            };
            fields.push((name, e));
            if !self.accepts(Kind::SEMI) {
                break;
            }
        }
        self.expect(Kind::RBRACE)?;
        if fields.is_empty() {
            return self.error(Some("expected a record field"));
        }
        Ok(Expr::Record { fields, base })
    }

    fn parse_keyword_expr(&mut self) -> Res<Expr> {
        let tok = self.advance();
        let k = tok.kind;
        // e.g. let[@inline] ...
        self.skip_attributes()?;
        if k == Kind::LET {
            if self.accepts(Kind::MODULE) {
                let name = if self.accepts(Kind::UNDERSCORE) { name(b"_") } else { value(&self.expect(Kind::UIDENT)?) };
                let mexpr = Box::new(self.parse_module_binding_body(Kind::EQUAL)?);
                self.expect(Kind::IN)?;
                let body = Box::new(self.parse_seq_expr()?);
                return Ok(Expr::LetModule { name, mexpr, body });
            }
            if self.accepts(Kind::OPEN) {
                self.accept(Kind::BANG);
                let mexpr = Box::new(self.parse_module_expr()?);
                self.expect(Kind::IN)?;
                let body = Box::new(self.parse_seq_expr()?);
                return Ok(Expr::LetOpen { mexpr, body });
            }
            if self.accepts(Kind::EXCEPTION) {
                let decl = self.parse_constructor_declaration()?;
                self.expect(Kind::IN)?;
                let body = Box::new(self.parse_seq_expr()?);
                return Ok(Expr::LetException { decl, body });
            }
            let rec_ = self.accepts(Kind::REC);
            let bindings = self.parse_let_bindings()?;
            self.expect(Kind::IN)?;
            let body = self.parse_seq_expr()?;
            return Ok(make_let(rec_, bindings, body, location(&tok)));
        }
        if k == Kind::LETOP {
            // let* p1 = e1 and* p2 = e2 in body is
            // ( let* ) (( and* ) e1 e2) (fun (p1, p2) -> body), except
            // that, as in ocamlc (Translcore.transl_letop), e1 is evaluated
            // before e2:
            // let left = e1 in let right = e2 in ( and* ) left right
            let (mut pat, mut e) = self.parse_letop_binding()?;
            while self.kind(0) == Kind::ANDOP {
                let op = value(&self.advance());
                let (pat2, e2) = self.parse_letop_binding()?;
                let loc = pat.loc.clone();
                pat = make_ptuple2(pat, pat2, loc);
                // (no clash)
                let (left, right): (&[u8], &[u8]) = (b"letop left", b"letop right");
                let inner = make_let(
                    false,
                    vec![Binding { pat: make_pvar(name(right), None), expr: e2 }],
                    make_apply2(make_var(op, None, None), var(left), Some(var(right))),
                    None,
                );
                e = make_let(false, vec![Binding { pat: make_pvar(name(left), None), expr: e }], inner, None);
            }
            self.expect(Kind::IN)?;
            let body = self.parse_seq_expr()?;
            let fun = Expr::Fun { params: vec![make_param(name(b""), false, pat, None)], body: Box::new(body) };
            return Ok(make_apply2(make_var(value(&tok), None, None), e, Some(fun)));
        }
        if k == Kind::FUN {
            let start = self.pos;
            let params = self.parse_params()?;
            if self.pos == start {
                return self.error(Some("expected a parameter"));
            }
            // fun x : t -> e
            if self.accepts(Kind::COLON) {
                self.parse_app_type()?;
            }
            self.expect(Kind::MINUSGREATER)?;
            let body = self.parse_seq_expr()?;
            return Ok(make_fun(params, body));
        }
        if k == Kind::FUNCTION {
            let cases = self.parse_cases()?;
            let match_ = Expr::Match {
                scrutinee: Box::new(var(FUNCTION_PARAM)),
                cases,
                loc: location(&tok),
                exn_cases: None,
            };
            let param = make_param(name(b""), false, make_pvar(name(FUNCTION_PARAM), None), None);
            return Ok(Expr::Fun { params: vec![param], body: Box::new(match_) });
        }
        if k == Kind::MATCH {
            let scrutinee = Box::new(self.parse_seq_expr()?);
            self.expect(Kind::WITH)?;
            let (cases, mut exn_cases) = split_exception_cases(self.parse_cases()?);
            if let Some(exn_cases) = &mut exn_cases {
                mark_exception_cases(exn_cases);
            }
            return Ok(Expr::Match { scrutinee, cases, loc: location(&tok), exn_cases });
        }
        if k == Kind::TRY {
            let body = Box::new(self.parse_seq_expr()?);
            self.expect(Kind::WITH)?;
            let mut cases = self.parse_cases()?;
            mark_exception_cases(&mut cases);
            return Ok(Expr::Try { body, cases });
        }
        if k == Kind::IF {
            let cond = Box::new(self.parse_seq_expr()?);
            self.expect(Kind::THEN)?;
            let then_ = Box::new(self.parse_expr()?);
            let else_ = if self.accepts(Kind::ELSE) { Some(Box::new(self.parse_expr()?)) } else { None };
            return Ok(Expr::If { cond, then_, else_ });
        }
        self.pos -= 1;
        self.error(None)
    }

    // -- Let bindings, match cases, function parameters --

    /// `p [: t] = e`, or `x` (for `x = x`), after let* or and*: the pattern
    /// and the expression.
    fn parse_letop_binding(&mut self) -> Res<(Pat, Expr)> {
        let pat = self.parse_pattern()?;
        self.parse_optional_type_annotation()?;
        if !self.accepts(Kind::EQUAL) {
            let PatDesc::PVar { name, .. } = &pat.desc else {
                return self.error(Some("expected ="));
            };
            let e = make_var(name.clone(), None, None);
            return Ok((pat, e));
        }
        let e = self.parse_seq_expr()?;
        Ok((pat, e))
    }

    /// `[|] p1 [when g1] -> e1 | ... | pn [when gn] -> en`
    fn parse_cases(&mut self) -> Res<Vec<Case>> {
        self.accept(Kind::BAR);
        let mut cases = vec![self.parse_case()?];
        while self.accepts(Kind::BAR) {
            cases.push(self.parse_case()?);
        }
        record_siblings(&mut cases);
        Ok(cases)
    }

    fn parse_case(&mut self) -> Res<Case> {
        let pat = self.parse_pattern()?;
        let guard = if self.accepts(Kind::WHEN) { Some(self.parse_seq_expr()?) } else { None };
        let arrow = self.expect(Kind::MINUSGREATER)?;
        if self.kind(0) == Kind::DOT {
            // A refutation case `p -> .`: the type checker proved that no
            // value matches p; it is never reached.
            self.advance();
            let body = Expr::Assert {
                cond: Box::new(make_construct(name(b"false"), None, None)),
                keyword_loc: location(&arrow),
            };
            return Ok(Case { pat, guard, body });
        }
        let body = self.parse_seq_expr()?;
        Ok(Case { pat, guard, body })
    }

    /// `b1 and b2 and ...` after `let [rec]`.
    fn parse_let_bindings(&mut self) -> Res<Vec<Binding>> {
        let mut bindings = vec![self.parse_let_binding()?];
        while self.accepts(Kind::AND) {
            // and[@attr] ...
            self.skip_attributes()?;
            bindings.push(self.parse_let_binding()?);
        }
        Ok(bindings)
    }

    /// `pat [: t] = e` or `f p1 ... pn [: t] = e` (sugar for
    /// `f = fun p1 ... pn -> e`).
    fn parse_let_binding(&mut self) -> Res<Binding> {
        let pat = self.parse_pattern()?;
        
        let binding = if matches!(pat.desc, PatDesc::PVar { .. }) && self.kind(0) != Kind::EQUAL && self.kind(0) != Kind::COLON {
            let params = self.parse_params()?;
            let typ = self.parse_optional_type_annotation()?;
            self.expect(Kind::EQUAL)?;
            let mut body = self.parse_seq_expr()?;
            annotate(&mut body, &typ);
            Binding { pat, expr: make_fun(params, body) }
        } else {
            let typ = self.parse_optional_type_annotation()?;
            self.expect(Kind::EQUAL)?;
            let mut expr = self.parse_seq_expr()?;
            annotate(&mut expr, &typ);
            Binding { pat, expr }
        };
        self.skip_item_attributes()?;
        Ok(binding)
    }

    /// `: t`, `: 'a. t`, `: type a. t`, `:> t` or `: t :> u`, if present;
    /// returns the head of t (see parse_annotation).
    fn parse_optional_type_annotation(&mut self) -> Res<Option<Path>> {
        let mut head = None;
        if self.accepts(Kind::COLON) {
            if self.accepts(Kind::TYPE) {
                while self.accepts(Kind::LIDENT) {}
                self.expect(Kind::DOT)?;
                self.parse_core_type()?;
            } else {
                self.parse_poly_type()?;
            }
            head = self.type_head.clone();
        }
        if self.accepts(Kind::COLONGREATER) {
            self.parse_core_type()?;
        }
        Ok(head)
    }

    /// Function parameters, as many as there are. Locally abstract types
    /// `(type a b)` are skipped.
    fn parse_params(&mut self) -> Res<Vec<Param>> {
        let mut params = vec![];
        loop {
            let k = self.kind(0);
            if k == Kind::LPAREN && self.kind(1) == Kind::TYPE {
                self.skip_balanced()?;
            } else if is_simple_pattern_start(k) {
                let pat = self.parse_simple_pattern()?;
                params.push(make_param(name(b""), false, pat, None));
            } else if is_label_start(k) {
                params.push(self.parse_labelled_param()?);
            } else {
                return Ok(params);
            }
        }
    }

    /// `~l`, `~l:p`, `~(l : t)`, `?l`, `?l:p`, `?(l [: t] [= e])`,
    /// `?l:(p [: t] [= e])`.
    fn parse_labelled_param(&mut self) -> Res<Param> {
        let tok = self.advance();
        let optional = tok.kind == Kind::OPTLABEL || tok.kind == Kind::QUESTION;
        if tok.kind == Kind::LABEL || tok.kind == Kind::OPTLABEL {
            let label = value(&tok);
            if optional && self.kind(0) == Kind::LPAREN {
                // ?l:(p = e) : the parentheses may hold a default
                let lparen = self.advance();
                let pat = self.parse_pattern()?;
                if self.accepts(Kind::COLON) {
                    self.parse_core_type()?;
                }
                let default = if self.accepts(Kind::EQUAL) { Some(self.parse_expr()?) } else { None };
                self.expect(Kind::RPAREN)?;
                return Ok(make_param(label, true, self.relocate_pattern(pat, &lparen), default));
            }
            return Ok(make_param(label, optional, self.parse_simple_pattern()?, None));
        }
        if self.kind(0) == Kind::LPAREN {
            // ~(x : t), ?(x : t = e)
            let lparen = self.advance();
            let name_tok = self.expect(Kind::LIDENT)?;
            if self.accepts(Kind::COLON) {
                self.parse_core_type()?;
            }
            let mut default = None;
            if optional && self.accepts(Kind::EQUAL) {
                default = Some(self.parse_expr()?);
            }
            self.expect(Kind::RPAREN)?;
            let pat = make_pvar(value(&name_tok), location(&lparen));
            return Ok(make_param(value(&name_tok), optional, pat, default));
        }
        let name_tok = self.expect(Kind::LIDENT)?;
        Ok(make_param(value(&name_tok), optional, make_pvar(value(&name_tok), location(&name_tok)), None))
    }

    // -- Patterns --

    /// A full pattern: `as` and below.
    fn parse_pattern(&mut self) -> Res<Pat> {
        let start = self.peek(0).clone();
        let mut pat = self.parse_or_pattern()?;
        while self.accepts(Kind::AS) {
            let alias = value(&self.expect(Kind::LIDENT)?);
            pat = Pat { desc: PatDesc::PAlias { pat: Box::new(pat), name: alias }, loc: location(&start) };
            // The alias may be the left operand of a looser operator:
            // `p as x :: l`, `p as x, q`, `p as x | q`.
            loop {
                if self.accepts(Kind::COLONCOLON) {
                    let tail = self.parse_cons_pattern()?;
                    pat = make_pconstruct(name(b"::"), Some(make_ptuple2(pat, tail, None)), location(&start));
                } else if self.accepts(Kind::COMMA) {
                    let mut items = vec![pat];
                    items.extend(self.parse_tuple_pattern_items()?);
                    pat = Pat { desc: PatDesc::PTuple(items), loc: location(&start) };
                } else if self.accepts(Kind::BAR) {
                    let right = self.parse_tuple_pattern()?;
                    pat = make_por(pat, right, location(&start));
                } else {
                    break;
                }
            }
        }
        Ok(pat)
    }

    fn parse_or_pattern(&mut self) -> Res<Pat> {
        let start = self.peek(0).clone();
        let mut pat = self.parse_tuple_pattern()?;
        while self.accepts(Kind::BAR) {
            let right = self.parse_tuple_pattern()?;
            pat = make_por(pat, right, location(&start));
        }
        Ok(pat)
    }

    fn parse_tuple_pattern(&mut self) -> Res<Pat> {
        let start = self.peek(0).clone();
        let pat = self.parse_tuple_pattern_component()?;
        if self.accepts(Kind::COMMA) {
            let mut items = vec![pat];
            items.extend(self.parse_tuple_pattern_items()?);
            return Ok(Pat { desc: PatDesc::PTuple(items), loc: location(&start) });
        }
        Ok(pat)
    }

    /// The patterns after the first comma of a tuple pattern.
    fn parse_tuple_pattern_items(&mut self) -> Res<Vec<Pat>> {
        let mut items = vec![self.parse_tuple_pattern_component()?];
        while self.accepts(Kind::COMMA) {
            items.push(self.parse_tuple_pattern_component()?);
        }
        Ok(items)
    }

    /// A component of a tuple pattern; labels of labelled tuples (`~x`,
    /// `~x:p`, `~(x : t)`) are dropped, see parse_tuple_component.
    fn parse_tuple_pattern_component(&mut self) -> Res<Pat> {
        let k = self.kind(0);
        if k == Kind::LABEL {
            self.advance();
            return self.parse_cons_pattern();
        }
        if k == Kind::TILDE {
            let tok = self.advance();
            return Ok(make_pvar(self.parse_punned_label()?, location(&tok)));
        }
        if k == Kind::DOTDOT {
            return self.error(Some("open labelled tuple patterns are not supported"));
        }
        self.parse_cons_pattern()
    }

    fn parse_cons_pattern(&mut self) -> Res<Pat> {
        let start = self.peek(0).clone();
        let pat = self.parse_constructor_pattern()?;
        if self.accepts(Kind::COLONCOLON) {
            let tail = self.parse_cons_pattern()?;
            return Ok(make_pconstruct(name(b"::"), Some(make_ptuple2(pat, tail, None)), location(&start)));
        }
        Ok(pat)
    }

    fn at_constructor_argument(&self) -> bool {
        is_simple_pattern_start(self.kind(0)) || self.kind(0) == Kind::LAZY
    }

    /// Constructor applications. As in OCaml, the argument of a
    /// constructor may itself be a constructor application: `Some Right x`
    /// is `Some (Right x)`.
    fn parse_constructor_pattern(&mut self) -> Res<Pat> {
        if self.kind(0) == Kind::EXCEPTION {
            let tok = self.advance();
            let p = self.parse_constructor_pattern()?;
            return Ok(pat(PatDesc::PException(Box::new(p)), location(&tok)));
        }
        if self.kind(0) == Kind::LAZY {
            let tok = self.advance();
            let p = self.parse_simple_pattern()?;
            return Ok(pat(PatDesc::PLazy(Box::new(p)), location(&tok)));
        }
        if self.kind(0) == Kind::UIDENT && !self.at_pattern_local_open() {
            let tok = self.peek(0).clone();
            let name = self.parse_constructor_path()?;
            let arg = if self.at_constructor_argument() { Some(self.parse_constructor_pattern()?) } else { None };
            return Ok(make_pconstruct(name, arg, location(&tok)));
        }
        if self.kind(0) == Kind::BACKQUOTE {
            let tok = self.peek(0).clone();
            let tag = self.parse_variant_tag()?;
            let arg =
                if self.at_constructor_argument() { Some(Box::new(self.parse_constructor_pattern()?)) } else { None };
            return Ok(pat(PatDesc::PVariant { tag, arg }, location(&tok)));
        }
        self.parse_simple_pattern()
    }

    /// Are we at `M.N.(`, `M.N.{`, `M.N.[` or `M.N.[|` in a pattern?
    fn at_pattern_local_open(&self) -> bool {
        let mut i = 0;
        while self.kind(i) == Kind::UIDENT && self.kind(i + 1) == Kind::DOT {
            if matches!(self.kind(i + 2), Kind::LPAREN | Kind::LBRACE | Kind::LBRACKET | Kind::LBRACKETBAR) {
                return true;
            }
            i += 2;
        }
        false
    }

    fn parse_simple_pattern(&mut self) -> Res<Pat> {
        let tok = self.advance();
        let k = tok.kind;
        let loc = location(&tok);
        match k {
            Kind::UNDERSCORE => return Ok(pat(PatDesc::PAny, loc)),
            Kind::LIDENT => return Ok(make_pvar(value(&tok), loc)),
            Kind::UIDENT => {
                self.pos -= 1;
                if self.at_pattern_local_open() {
                    let mut names = vec![];
                    while self.kind(0) == Kind::UIDENT {
                        names.push(value(&self.advance()));
                        self.expect(Kind::DOT)?;
                    }
                    let p = self.parse_simple_pattern()?;
                    let desc = PatDesc::PLocalOpen { mexpr: Box::new(ModExpr::MPath(path(names))), pat: Box::new(p) };
                    return Ok(pat(desc, loc));
                }
                return Ok(make_pconstruct(self.parse_constructor_path()?, None, loc));
            }
            Kind::HASH => {
                let mut names = vec![self.parse_ident()?];
                while self.accepts(Kind::DOT) {
                    names.push(self.parse_ident()?);
                }
                return Ok(pat(PatDesc::PType(path(names)), loc));
            }
            Kind::BACKQUOTE => {
                self.pos -= 1;
                let tag = self.parse_variant_tag()?;
                return Ok(pat(PatDesc::PVariant { tag, arg: None }, loc));
            }
            Kind::LBRACKETBAR => {
                let items = self.parse_semi_list(Parser::parse_pattern, Kind::BARRBRACKET)?;
                return Ok(pat(PatDesc::PArray(items), loc));
            }
            Kind::LBRACE => return self.parse_record_pattern(loc),
            Kind::TRUE => return Ok(make_pconstruct(name(b"true"), None, loc)),
            Kind::FALSE => return Ok(make_pconstruct(name(b"false"), None, loc)),
            Kind::INT | Kind::FLOAT | Kind::CHAR | Kind::STRING => {
                let c = constant(&tok)?;
                if k == Kind::CHAR && self.accepts(Kind::DOTDOT) {
                    let high = self.expect(Kind::CHAR)?;
                    let Constant::Int(low) = c else { unreachable!() };
                    return Ok(pat(PatDesc::PRange { low, high: high.text()[0] as i64 }, loc));
                }
                return Ok(pat(PatDesc::PConst(c), loc));
            }
            Kind::MINUS | Kind::PLUS if matches!(self.kind(0), Kind::INT | Kind::FLOAT) => {
                let c = constant(&self.advance())?;
                return Ok(pat(PatDesc::PConst(if k == Kind::MINUS { negate(c) } else { c }), loc));
            }
            Kind::LPAREN => {
                if self.accepts(Kind::RPAREN) {
                    return Ok(make_pconstruct(name(b"()"), None, loc));
                }
                if self.at_operator_in_parens() {
                    return Ok(make_pvar(self.parse_operator_in_parens()?, loc));
                }
                if self.accepts(Kind::MODULE) {
                    // (module M), (module M : S)
                    let name = if self.accepts(Kind::UNDERSCORE) { None } else { Some(value(&self.expect(Kind::UIDENT)?)) };
                    if self.accepts(Kind::COLON) {
                        self.parse_package_type()?;
                    }
                    self.expect(Kind::RPAREN)?;
                    return Ok(pat(PatDesc::PUnpack(name), loc));
                }
                let mut p = self.parse_pattern()?;
                if self.accepts(Kind::COLON) {
                    let path = self.parse_annotation()?;
                    annotate_pattern(&mut p, &path);
                }
                self.expect(Kind::RPAREN)?;
                return Ok(self.relocate_pattern(p, &tok));
            }
            Kind::LBRACKET => {
                let items = self.parse_semi_list(Parser::parse_pattern, Kind::RBRACKET)?;
                return Ok(list_pattern(items, loc));
            }
            _ => {}
        }
        self.pos -= 1;
        self.error(Some("expected a pattern"))
    }

    /// After `{`: `f1 = p1; ...; fn [= pn] [; _] }`.
    fn parse_record_pattern(&mut self, loc: Option<Loc>) -> Res<Pat> {
        let mut fields = vec![];
        while self.kind(0) != Kind::RBRACE {
            if self.accepts(Kind::UNDERSCORE) {
                // (the rest of the fields)
            } else {
                let tok = self.peek(0).clone();
                let name = self.parse_field_label()?;
                if self.accepts(Kind::COLON) {
                    self.parse_core_type()?;
                }
                let p = if self.accepts(Kind::EQUAL) {
                    self.parse_pattern()?
                } else {
                    make_pvar(last_component(&name), location(&tok))
                };
                fields.push((name, p));
            }
            if !self.accepts(Kind::SEMI) {
                break;
            }
        }
        self.expect(Kind::RBRACE)?;
        Ok(pat(PatDesc::PRecord(fields), loc))
    }

    // -- Type expressions (parsed and dropped) --
    //
    // The functions parsing types return the parameters of the type, as
    // given by its arrows (for `external`): a list of (label, optional).
    // They also leave in type_head the path of the type constructor of the
    // type parsed, if any (for annotations: see parse_annotation).

    /// A type, possibly with explicit polymorphism: `'a 'b. t`.
    fn parse_poly_type(&mut self) -> Res<TypeParams> {
        self.skip_type_binder();
        self.parse_core_type()
    }

    /// Skip `'a 'b.` (explicit polymorphism), if there.
    fn skip_type_binder(&mut self) {
        let mut i = 0;
        while self.kind(i) == Kind::QUOTE && (self.kind(i + 1) == Kind::LIDENT || self.kind(i + 1) == Kind::UIDENT) {
            i += 2;
        }
        if i > 0 && self.kind(i) == Kind::DOT {
            self.pos += i + 1;
        }
    }

    /// `t as 'a` and below.
    fn parse_core_type(&mut self) -> Res<TypeParams> {
        let params = self.parse_arrow_type()?;
        while self.accepts(Kind::AS) {
            self.expect(Kind::QUOTE)?;
            self.advance();
        }
        Ok(params)
    }

    /// A type in an annotation (`e : t`): the path of its head type
    /// constructor if it is a type constructor (applied), e.g. ("M", "t")
    /// for `int M.t`, else None (see annotate).
    fn parse_annotation(&mut self) -> Res<Option<Path>> {
        self.parse_core_type()?;
        Ok(self.type_head.clone())
    }

    /// `[label:] t1 -> t2` (right associative) and below.
    fn parse_arrow_type(&mut self) -> Res<TypeParams> {
        let mut label = name(b"");
        let mut optional = false;
        if self.kind(0) == Kind::LIDENT && self.kind(1) == Kind::COLON {
            label = value(&self.advance());
            self.advance();
        } else if self.kind(0) == Kind::OPTLABEL {
            label = value(&self.advance());
            optional = true;
        } else if self.kind(0) == Kind::QUESTION && self.kind(1) == Kind::LIDENT && self.kind(2) == Kind::COLON {
            self.advance();
            label = value(&self.advance());
            optional = true;
            self.advance();
        }
        let params = self.parse_tuple_type()?;
        if self.accepts(Kind::MINUSGREATER) {
            let mut params = vec![(label, optional)];
            params.extend(self.parse_arrow_type()?);
            self.type_head = None;
            return Ok(params);
        }
        if optional {
            return self.error(Some("expected ->"));
        }
        // (`l:t1 * t2` without arrow: a labelled tuple type)
        Ok(params)
    }

    /// `t1 * ... * tn`
    fn parse_tuple_type(&mut self) -> Res<TypeParams> {
        let mut params = self.parse_app_type()?;
        while self.accepts(Kind::STAR) {
            if self.kind(0) == Kind::LIDENT && self.kind(1) == Kind::COLON {
                // a label of a labelled tuple type
                self.advance();
                self.advance();
            }
            self.parse_app_type()?;
            params = vec![];
            self.type_head = None;
        }
        Ok(params)
    }

    /// An atomic type followed by type constructors: `int list option`.
    fn parse_app_type(&mut self) -> Res<TypeParams> {
        let mut params = self.parse_atom_type()?;
        loop {
            self.skip_attributes()?;
            if self.kind(0) == Kind::LIDENT || self.kind(0) == Kind::UIDENT {
                self.type_head = self.parse_type_path()?;
            } else if self.kind(0) == Kind::HASH {
                self.advance();
                self.parse_type_path()?;
                self.type_head = None;
            } else {
                return Ok(params);
            }
            params = vec![];
        }
    }

    /// `t`, `M.t`, `M.N.t`, `M(N).t`: the path as a tuple of names (None
    /// for a path with a functor application).
    fn parse_type_path(&mut self) -> Res<Option<Path>> {
        let mut names = vec![];
        let mut applied = false;
        while self.kind(0) == Kind::UIDENT {
            names.push(value(&self.advance()));
            if self.kind(0) == Kind::LPAREN {
                // functor application
                self.skip_balanced()?;
                applied = true;
            }
            self.expect(Kind::DOT)?;
        }
        names.push(value(&self.expect(Kind::LIDENT)?));
        Ok(if applied { None } else { Some(path(names)) })
    }

    /// A type variable, `_`, a type constructor, `(t)`, a polymorphic
    /// variant or object type...
    fn parse_atom_type(&mut self) -> Res<TypeParams> {
        let k = self.kind(0);
        self.type_head = None;
        match k {
            Kind::QUOTE => {
                self.advance();
                self.advance();
            }
            Kind::UNDERSCORE => {
                self.advance();
            }
            Kind::LPAREN => {
                if self.kind(1) == Kind::MODULE {
                    // (module S with type ...)
                    self.skip_balanced()?;
                    return Ok(vec![]);
                }
                self.advance();
                // `(a -> b)`: the parentheses don't count, `t -> (a -> b)`
                // has arity 2
                let mut params = self.parse_poly_type()?;
                while self.accepts(Kind::COMMA) {
                    self.parse_core_type()?;
                    params = vec![];
                    self.type_head = None;
                }
                self.expect(Kind::RPAREN)?;
                return Ok(params);
            }
            Kind::LIDENT | Kind::UIDENT => self.type_head = self.parse_type_path()?,
            Kind::HASH => {
                self.advance();
                self.parse_type_path()?;
            }
            // polymorphic variant types
            Kind::LBRACKET | Kind::LBRACKETGREATER | Kind::LBRACKETLESS | Kind::LBRACKETPERCENT => {
                self.skip_balanced()?
            }
            Kind::LESS => self.skip_object_type()?,
            _ => return self.error(Some("expected a type")),
        }
        Ok(vec![])
    }

    /// `< m1 : t1; ...; .. >`
    fn skip_object_type(&mut self) -> Res<()> {
        self.expect(Kind::LESS)?;
        let mut depth = 1;
        while depth > 0 {
            let tok = self.advance();
            match tok.kind {
                Kind::LESS => depth += 1,
                Kind::GREATER => depth -= 1,
                Kind::EOF => return self.error(Some("unterminated object type")),
                _ => {}
            }
        }
        Ok(())
    }

    // -- Type declarations --

    /// After `type`: `[nonrec] decl and ... and decl`.
    fn parse_type_declarations(&mut self) -> Res<Vec<TypeDecl>> {
        self.skip_attributes()?;
        self.accept(Kind::NONREC);
        let mut decls = vec![self.parse_type_declaration()?];
        while self.accepts(Kind::AND) {
            self.skip_attributes()?;
            decls.push(self.parse_type_declaration()?);
        }
        Ok(decls)
    }

    fn parse_type_declaration(&mut self) -> Res<TypeDecl> {
        self.parse_type_params()?;
        let tok = self.expect(Kind::LIDENT)?;
        let mut decl = TypeDecl {
            name: value(&tok),
            constructors: None,
            fields: None,
            variant: None,
            unboxed: false,
            file: self.file.clone(),
        };
        if self.accepts(Kind::EQUAL) || self.accepts(Kind::COLONEQUAL) {
            self.accept(Kind::PRIVATE);
            if !self.parse_type_representation(&mut decl)? {
                // A type abbreviation, possibly followed by a
                // representation: type t = M.t = A | B
                decl.variant = self.parse_manifest()?;
                if self.accepts(Kind::EQUAL) {
                    self.accept(Kind::PRIVATE);
                    if !self.parse_type_representation(&mut decl)? {
                        return self.error(Some("expected a type representation"));
                    }
                }
            }
        }
        while self.accepts(Kind::CONSTRAINT) {
            self.parse_core_type()?;
            self.expect(Kind::EQUAL)?;
            self.parse_core_type()?;
        }
        while self.kind(0) == Kind::LBRACKETATAT {
            let name = self.attribute_name();
            if name == b"unboxed" || name == b"ocaml.unboxed" {
                decl.unboxed = true;
            }
            self.skip_balanced()?;
        }
        Ok(decl)
    }

    /// The type in `type t = <type>`. For `#t` patterns, what it tells
    /// about the tags of t: (tags, paths of included types) for a
    /// polymorphic variant type `[ `A | `B of int | u ]` or an
    /// abbreviation `[params] M.u`; otherwise None.
    fn parse_manifest(&mut self) -> Res<Option<(Vec<Name>, Vec<Path>)>> {
        let start = self.pos;
        let k = self.kind(0);
        if k == Kind::LBRACKET || k == Kind::LBRACKETGREATER || k == Kind::LBRACKETLESS {
            let variant = self.parse_polymorphic_variant_type()?;
            let k = self.kind(0);
            if !matches!(k, Kind::LIDENT | Kind::UIDENT | Kind::STAR | Kind::MINUSGREATER | Kind::AS | Kind::HASH) {
                return Ok(Some(variant));
            }
            // e.g. [`A] t: an application
            self.pos = start;
        }
        self.parse_core_type()?;
        // an abbreviation: [params] path
        Ok(type_name(&self.tokens[start..self.pos]).map(|path| (vec![], vec![path])))
    }

    /// `[ ... ]`, `[> ... ]`, `[< ... [> `A ...] ]`: (tags, paths of
    /// included types).
    fn parse_polymorphic_variant_type(&mut self) -> Res<(Vec<Name>, Vec<Path>)> {
        self.advance();
        let (mut tags, mut includes) = (vec![], vec![]);
        while self.kind(0) != Kind::RBRACKET && self.kind(0) != Kind::EOF {
            if self.accepts(Kind::BAR) || self.accepts(Kind::GREATER) {
                continue;
            }
            if self.kind(0) == Kind::BACKQUOTE {
                tags.push(self.parse_variant_tag()?);
                if self.accepts(Kind::OF) {
                    self.accept(Kind::AMPERSAND);
                    self.parse_core_type()?;
                    while self.accepts(Kind::AMPERSAND) {
                        self.parse_core_type()?;
                    }
                }
                self.skip_attributes()?;
            } else if let Some((t, i)) = self.parse_manifest()? {
                tags.extend(t);
                includes.extend(i);
            }
        }
        self.expect(Kind::RBRACKET)?;
        Ok((tags, includes))
    }

    /// After `type`: `[params] path += [private] C1 | ... | Cn`, if that
    /// is what follows; otherwise None, without consuming anything.
    fn try_parse_type_extension(&mut self) -> Res<Option<Vec<ConstructorDecl>>> {
        let start = self.pos;
        self.parse_type_params()?;
        if self.kind(0) == Kind::LIDENT || self.kind(0) == Kind::UIDENT {
            self.parse_type_path()?;
            if self.accepts(Kind::PLUSEQ) {
                self.accept(Kind::PRIVATE);
                let decls = self.parse_constructor_declarations()?;
                self.skip_item_attributes()?;
                return Ok(Some(decls));
            }
        }
        self.pos = start;
        Ok(None)
    }

    /// `C` or `M.N.C`: the name, with dots.
    fn parse_constructor_path(&mut self) -> Res<Name> {
        let mut names = vec![value(&self.expect(Kind::UIDENT)?)];
        while self.kind(0) == Kind::DOT && self.kind(1) == Kind::UIDENT {
            self.advance();
            names.push(value(&self.advance()));
        }
        Ok(dotted(&names))
    }

    /// One type parameter: variance, then `'a` or `_`.
    fn parse_type_param(&mut self) -> Res<()> {
        while is_variance_token(self.kind(0)) {
            self.advance();
        }
        if self.accepts(Kind::UNDERSCORE) {
            return Ok(());
        }
        self.expect(Kind::QUOTE)?;
        self.advance();
        Ok(())
    }

    /// `'a`, `_`, `+'a`, `('a, -'b)` or nothing.
    fn parse_type_params(&mut self) -> Res<()> {
        let k = self.kind(0);
        if k == Kind::LPAREN {
            self.advance();
            self.parse_type_param()?;
            while self.accepts(Kind::COMMA) {
                self.parse_type_param()?;
            }
            self.expect(Kind::RPAREN)?;
        } else if is_variance_token(k) || k == Kind::QUOTE || k == Kind::UNDERSCORE {
            self.parse_type_param()?;
        }
        Ok(())
    }

    /// A variant, record or extensible (`..`) type, if there is one: fills
    /// `decl` and returns true.
    fn parse_type_representation(&mut self, decl: &mut TypeDecl) -> Res<bool> {
        let (k, k1) = (self.kind(0), self.kind(1));
        if k == Kind::BAR
            || k == Kind::TRUE
            || k == Kind::FALSE
            || (k == Kind::UIDENT && k1 != Kind::DOT)
            || (k == Kind::LBRACKET && k1 == Kind::RBRACKET)
            || (k == Kind::LPAREN && (k1 == Kind::COLONCOLON || k1 == Kind::RPAREN))
        {
            decl.constructors = Some(self.parse_constructor_declarations()?);
            return Ok(true);
        }
        if k == Kind::LBRACE {
            decl.fields = Some(self.parse_record_declaration()?);
            return Ok(true);
        }
        if k == Kind::DOTDOT {
            self.advance();
            decl.constructors = Some(vec![]);
            return Ok(true);
        }
        Ok(false)
    }

    fn parse_constructor_declarations(&mut self) -> Res<Vec<ConstructorDecl>> {
        self.accept(Kind::BAR);
        let mut decls = vec![self.parse_constructor_declaration()?];
        while self.accepts(Kind::BAR) {
            decls.push(self.parse_constructor_declaration()?);
        }
        Ok(decls)
    }

    /// `C`, `C of t1 * ... * tn`, `C of { fields }`, `C : t1 * ... -> t`
    fn parse_constructor_declaration(&mut self) -> Res<ConstructorDecl> {
        let tok = self.advance();
        let name = match tok.kind {
            Kind::UIDENT => value(&tok),
            Kind::TRUE => name(b"true"),
            Kind::FALSE => name(b"false"),
            Kind::LBRACKET => {
                self.expect(Kind::RBRACKET)?;
                name(b"[]")
            }
            Kind::LPAREN if self.accepts(Kind::RPAREN) => name(b"()"),
            Kind::LPAREN => {
                self.expect(Kind::COLONCOLON)?;
                self.expect(Kind::RPAREN)?;
                name(b"::")
            }
            _ => {
                self.pos -= 1;
                return self.error(Some("expected a constructor"));
            }
        };
        self.skip_attributes()?;
        let mut decl = ConstructorDecl { name, arity: 0, record: None, arg_types: None };
        if self.accepts(Kind::OF) {
            self.parse_constructor_arguments(&mut decl)?;
        } else if self.accepts(Kind::COLON) {
            // GADT syntax: C : [ 'a. ] args -> result, or C : result
            self.skip_type_binder();
            self.parse_constructor_arguments(&mut decl)?;
            if self.accepts(Kind::MINUSGREATER) {
                self.parse_core_type()?;
            } else {
                // it was the result type
                decl.arity = 0;
                decl.record = None;
            }
        }
        self.skip_attributes()?;
        Ok(decl)
    }

    /// `t1 * ... * tn` or `{ fields }`: sets the arity (and record) of
    /// decl.
    fn parse_constructor_arguments(&mut self, decl: &mut ConstructorDecl) -> Res<()> {
        if self.kind(0) == Kind::LBRACE {
            let record = self.parse_record_declaration()?;
            decl.arity = record.len() as i64;
            decl.record = Some(record);
            return Ok(());
        }
        let mut arg_types = vec![];
        loop {
            let start = self.pos;
            self.parse_app_type()?;
            arg_types.push(type_name(&self.tokens[start..self.pos]));
            if !self.accepts(Kind::STAR) {
                break;
            }
        }
        decl.arity = arg_types.len() as i64;
        decl.arg_types = Some(arg_types);
        Ok(())
    }

    /// `{ [mutable] f1 : t1; ... }`: the fields.
    fn parse_record_declaration(&mut self) -> Res<Vec<FieldDecl>> {
        self.expect(Kind::LBRACE)?;
        let mut fields = vec![];
        while self.kind(0) != Kind::RBRACE {
            let mutable = self.accepts(Kind::MUTABLE);
            let name = value(&self.expect(Kind::LIDENT)?);
            self.expect(Kind::COLON)?;
            let start = self.pos;
            self.parse_poly_type()?;
            // (a record whose fields are all floats is a float array)
            let mut written = vec![];
            for t in &self.tokens[start..self.pos] {
                match t.kind {
                    Kind::LIDENT | Kind::UIDENT => written.extend_from_slice(t.text()),
                    Kind::DOT => written.push(b'.'),
                    _ => written.push(b' '),
                }
            }
            let is_float = written == b"float" || written == b"Float.t" || written == b"Stdlib.Float.t";
            self.skip_attributes()?;
            let type_path = type_name(&self.tokens[start..self.pos]);
            fields.push(FieldDecl { name, mutable, is_float, type_path });
            if !self.accepts(Kind::SEMI) {
                break;
            }
            self.skip_attributes()?;
        }
        self.expect(Kind::RBRACE)?;
        Ok(fields)
    }

    // -- Module expressions --

    /// After `module M` (or `let module M`): `(X : S) ... [: mtype] =
    /// mexpr` (with `sep` = EQUAL). Functor parameters are sugar for
    /// `functor`.
    fn parse_module_binding_body(&mut self, sep: Kind) -> Res<ModExpr> {
        let params = self.parse_functor_params()?;
        let mtype = if self.accepts(Kind::COLON) { Some(self.parse_module_type()?) } else { None };
        self.expect(sep)?;
        let mut mexpr = self.parse_module_expr()?;
        if let Some(mtype) = mtype {
            mexpr = ModExpr::MConstraint { mexpr: Box::new(mexpr), mtype: Box::new(mtype) };
        }
        Ok(functor_expr(params, mexpr))
    }

    /// `(X : S)`, `(_ : S)` or `()`, any number: (name, mtype) for each;
    /// None for `()`.
    fn parse_functor_params(&mut self) -> Res<FunctorParams> {
        let mut params = vec![];
        while self.kind(0) == Kind::LPAREN {
            self.advance();
            if self.accepts(Kind::RPAREN) {
                params.push((None, None));
                continue;
            }
            let name = if self.accepts(Kind::UNDERSCORE) { name(b"_") } else { value(&self.expect(Kind::UIDENT)?) };
            self.expect(Kind::COLON)?;
            let mtype = self.parse_module_type()?;
            params.push((Some(name), Some(mtype)));
            self.expect(Kind::RPAREN)?;
        }
        Ok(params)
    }

    /// `struct ... end`, `M.N`, `functor (X : S) -> mexpr`, `(mexpr)`,
    /// `(mexpr : mtype)`, `(val e)`, and applications `mexpr(mexpr)`.
    fn parse_module_expr(&mut self) -> Res<ModExpr> {
        let tok = self.advance();
        let mut mexpr = match tok.kind {
            Kind::STRUCT => {
                let items = self.parse_structure(Kind::END)?;
                self.expect(Kind::END)?;
                ModExpr::MStruct(items)
            }
            Kind::UIDENT => {
                let mut names = vec![value(&tok)];
                while self.kind(0) == Kind::DOT && self.kind(1) == Kind::UIDENT {
                    self.advance();
                    names.push(value(&self.advance()));
                }
                ModExpr::MPath(path(names))
            }
            Kind::FUNCTOR => {
                self.skip_attributes()?;
                let params = self.parse_functor_params()?;
                self.expect(Kind::MINUSGREATER)?;
                let body = self.parse_module_expr()?;
                return Ok(functor_expr(params, body));
            }
            Kind::LPAREN => {
                if self.accepts(Kind::VAL) {
                    let e = self.parse_expr()?;
                    if self.accepts(Kind::COLON) {
                        self.parse_package_type()?;
                    }
                    if self.accepts(Kind::COLONGREATER) {
                        self.parse_package_type()?;
                    }
                    self.expect(Kind::RPAREN)?;
                    ModExpr::MUnpack(Box::new(e))
                } else {
                    let mut mexpr = self.parse_module_expr()?;
                    if self.accepts(Kind::COLON) {
                        let mtype = self.parse_module_type()?;
                        mexpr = ModExpr::MConstraint { mexpr: Box::new(mexpr), mtype: Box::new(mtype) };
                    }
                    self.expect(Kind::RPAREN)?;
                    mexpr
                }
            }
            _ => {
                self.pos -= 1;
                return self.error(Some("expected a module expression"));
            }
        };
        // functor applications: F(X)(Y), F()
        while self.kind(0) == Kind::LPAREN {
            self.advance();
            let mut arg = None;
            if !self.accepts(Kind::RPAREN) {
                let mut a = self.parse_module_expr()?;
                if self.accepts(Kind::COLON) {
                    let mtype = self.parse_module_type()?;
                    a = ModExpr::MConstraint { mexpr: Box::new(a), mtype: Box::new(mtype) };
                }
                self.expect(Kind::RPAREN)?;
                arg = Some(Box::new(a));
            }
            mexpr = ModExpr::MApply { func: Box::new(mexpr), arg };
        }
        self.skip_attributes()?;
        Ok(mexpr)
    }

    /// The type in `(module M : S)` / `(val e : S)`: a module type path,
    /// possibly `with type ...` constraints.
    fn parse_package_type(&mut self) -> Res<ModType> {
        self.parse_module_type()
    }

    // -- Module types and signatures --

    /// `functor (X : S) -> mt`, `(X : S) -> mt`, `mt -> mt`, `mt with ...`,
    /// `sig ... end`, `S`, `module type of mexpr`.
    fn parse_module_type(&mut self) -> Res<ModType> {
        if self.accepts(Kind::FUNCTOR) {
            let params = self.parse_functor_params()?;
            self.expect(Kind::MINUSGREATER)?;
            let result = self.parse_module_type()?;
            return Ok(functor_type(params, result));
        }
        if self.kind(0) == Kind::LPAREN
            && (self.kind(1) == Kind::RPAREN
                || ((self.kind(1) == Kind::UIDENT || self.kind(1) == Kind::UNDERSCORE) && self.kind(2) == Kind::COLON))
        {
            let params = self.parse_functor_params()?;
            self.expect(Kind::MINUSGREATER)?;
            let result = self.parse_module_type()?;
            return Ok(functor_type(params, result));
        }
        let mtype = self.parse_module_type_with()?;
        if self.accepts(Kind::MINUSGREATER) {
            let result = self.parse_module_type()?;
            return Ok(ModType::MTFunctor { param: None, param_type: Some(Box::new(mtype)), result: Box::new(result) });
        }
        Ok(mtype)
    }

    /// An atomic module type, followed by `with` constraints.
    fn parse_module_type_with(&mut self) -> Res<ModType> {
        let mut mtype = self.parse_module_type_atom()?;
        while self.accepts(Kind::WITH) {
            let mut modules = vec![];
            loop {
                if self.accepts(Kind::TYPE) {
                    self.parse_type_params()?;
                    self.parse_type_path()?;
                    if !self.accepts(Kind::COLONEQUAL) {
                        self.expect(Kind::EQUAL)?;
                    }
                    self.accept(Kind::PRIVATE);
                    self.parse_core_type()?;
                    while self.accepts(Kind::CONSTRAINT) {
                        self.parse_core_type()?;
                        self.expect(Kind::EQUAL)?;
                        self.parse_core_type()?;
                    }
                } else if self.accepts(Kind::MODULE) {
                    if self.accepts(Kind::TYPE) {
                        // with module type S = mt
                        self.parse_mtype_path()?;
                        if !self.accepts(Kind::COLONEQUAL) {
                            self.expect(Kind::EQUAL)?;
                        }
                        self.parse_module_type()?;
                    } else {
                        let path = self.parse_mtype_path()?;
                        let destructive = self.accepts(Kind::COLONEQUAL);
                        if !destructive {
                            self.expect(Kind::EQUAL)?;
                        }
                        self.parse_mtype_path()?;
                        modules.push((path, destructive));
                    }
                } else {
                    return self.error(Some("expected a constraint"));
                }
                if !self.accepts(Kind::AND) {
                    break;
                }
            }
            mtype = ModType::MTWith { mtype: Box::new(mtype), modules };
        }
        self.skip_attributes()?;
        Ok(mtype)
    }

    /// `S`, `M.N.S` (possibly lowercase): the tuple of names.
    fn parse_mtype_path(&mut self) -> Res<Path> {
        let mut names = vec![self.parse_ident()?];
        while self.kind(0) == Kind::DOT {
            self.advance();
            names.push(self.parse_ident()?);
        }
        Ok(path(names))
    }

    fn parse_module_type_atom(&mut self) -> Res<ModType> {
        let k = self.kind(0);
        if k == Kind::SIG {
            self.advance();
            let items = self.parse_signature(Kind::END)?;
            self.expect(Kind::END)?;
            return Ok(ModType::MTSig(items));
        }
        if k == Kind::MODULE && self.kind(1) == Kind::TYPE {
            self.advance();
            self.advance();
            self.expect(Kind::OF)?;
            return Ok(ModType::MTTypeOf(Box::new(self.parse_module_expr()?)));
        }
        if k == Kind::LPAREN {
            self.advance();
            let mtype = self.parse_module_type()?;
            self.expect(Kind::RPAREN)?;
            return Ok(mtype);
        }
        if k == Kind::UIDENT || k == Kind::LIDENT {
            return Ok(ModType::MTPath(self.parse_mtype_path()?));
        }
        self.error(Some("expected a module type"))
    }

    /// Signature items up to the token `end` (not consumed).
    fn parse_signature(&mut self, end: Kind) -> Res<Vec<SigItem>> {
        let mut items = vec![];
        loop {
            while self.accepts(Kind::SEMISEMI) {}
            if self.kind(0) == end {
                return Ok(items);
            }
            self.parse_signature_item(&mut items)?;
        }
    }

    /// A signature item, added to `items` (several for `module rec`, none
    /// for substitutions and attributes).
    fn parse_signature_item(&mut self, items: &mut Vec<SigItem>) -> Res<()> {
        let tok = self.advance();
        let k = tok.kind;
        self.skip_attributes()?;
        if k == Kind::VAL || k == Kind::EXTERNAL {
            let name =
                if self.accepts(Kind::LPAREN) { self.parse_operator_in_parens()? } else { value(&self.expect(Kind::LIDENT)?) };
            self.expect(Kind::COLON)?;
            self.parse_poly_type()?;
            if k == Kind::EXTERNAL {
                self.expect(Kind::EQUAL)?;
                while self.accepts(Kind::STRING) {}
            }
            self.skip_item_attributes()?;
            items.push(SigItem::SigValue(name));
            return Ok(());
        }
        if k == Kind::TYPE {
            if let Some(decls) = self.try_parse_type_extension()? {
                items.push(SigItem::SigTypeExtension(decls));
                return Ok(());
            }
            items.push(SigItem::SigType(self.parse_type_declarations()?));
            return Ok(());
        }
        if k == Kind::EXCEPTION {
            let decl = self.parse_constructor_declaration()?;
            self.skip_item_attributes()?;
            items.push(SigItem::SigException(decl));
            return Ok(());
        }
        if k == Kind::MODULE {
            if self.accepts(Kind::TYPE) {
                let name = self.parse_ident()?;
                let mut mtype = None;
                if self.accepts(Kind::EQUAL) || self.accepts(Kind::COLONEQUAL) {
                    mtype = Some(self.parse_module_type()?);
                }
                self.skip_item_attributes()?;
                items.push(SigItem::SigModuleType { name, mtype });
                return Ok(());
            }
            self.accept(Kind::REC);
            let mut modules = vec![];
            loop {
                let name = value(&self.expect(Kind::UIDENT)?);
                if self.accepts(Kind::COLONEQUAL) {
                    // module M := P
                    self.parse_mtype_path()?;
                    self.skip_item_attributes()?;
                    return Ok(());
                }
                let mtype = if self.accepts(Kind::EQUAL) {
                    // module N = M
                    ModType::MTAlias(self.parse_mtype_path()?)
                } else {
                    let params = self.parse_functor_params()?;
                    self.expect(Kind::COLON)?;
                    let result = self.parse_module_type()?;
                    functor_type(params, result)
                };
                self.skip_item_attributes()?;
                modules.push(SigItem::SigModule { name, mtype });
                if !self.accepts(Kind::AND) {
                    break;
                }
            }
            items.extend(modules);
            return Ok(());
        }
        if k == Kind::INCLUDE {
            let mtype = self.parse_module_type()?;
            self.skip_item_attributes()?;
            items.push(SigItem::SigInclude(mtype));
            return Ok(());
        }
        if k == Kind::OPEN {
            self.accept(Kind::BANG);
            let names = self.parse_mtype_path()?;
            self.skip_item_attributes()?;
            items.push(SigItem::SigOpen(names));
            return Ok(());
        }
        if k == Kind::LBRACKETATATAT {
            self.pos -= 1;
            return self.skip_balanced();
        }
        self.pos -= 1;
        self.error(Some("unsupported signature item"))
    }
}

// -- Building the syntax tree --

/// The alternatives of an or-pattern.
fn or_alternatives(p: Pat, alternatives: &mut Vec<Pat>) {
    match p.desc {
        PatDesc::POr(left, right) => {
            or_alternatives(*left, alternatives);
            or_alternatives(*right, alternatives);
        }
        desc => alternatives.push(Pat { desc, loc: p.loc }),
    }
}

/// Does the pattern have an alternative `exception p`?
fn has_exception_alternative(p: &Pat) -> bool {
    match &p.desc {
        PatDesc::POr(left, right) => has_exception_alternative(left) || has_exception_alternative(right),
        PatDesc::PException(_) => true,
        _ => false,
    }
}

fn or_pattern(alternatives: Vec<Pat>) -> Pat {
    let mut alternatives = alternatives.into_iter();
    let mut p = alternatives.next().unwrap();
    for a in alternatives {
        let loc = p.loc.clone();
        p = make_por(p, a, loc);
    }
    p
}

/// Separate the cases `| exception p -> e` of a match from the others: the
/// value cases, and the exception cases if any.
fn split_exception_cases(cases: Vec<Case>) -> (Vec<Case>, Option<Vec<Case>>) {
    let mut exn_cases = vec![];
    let mut values = vec![];
    for c in cases {
        if !has_exception_alternative(&c.pat) {
            values.push(c);
            continue;
        }
        // An or-pattern may mix both: `| exception E | () -> e`
        let mut alternatives = vec![];
        or_alternatives(c.pat, &mut alternatives);
        let (mut exns, mut vals) = (vec![], vec![]);
        for a in alternatives {
            match a.desc {
                PatDesc::PException(p) => exns.push(*p),
                desc => vals.push(Pat { desc, loc: a.loc }),
            }
        }
        // (the guard and the body are shared between the two)
        if !vals.is_empty() {
            values.push(Case { pat: or_pattern(vals), guard: c.guard.clone(), body: c.body.clone() });
        }
        exn_cases.push(Case { pat: or_pattern(exns), guard: c.guard, body: c.body });
    }
    (values, if exn_cases.is_empty() { None } else { Some(exn_cases) })
}

/// `functor (X1 : S1) ... (Xn : Sn) -> body`, from the parameters.
fn functor_expr(params: FunctorParams, mut body: ModExpr) -> ModExpr {
    for (param, mtype) in params.into_iter().rev() {
        body = ModExpr::MFunctor { param, mtype: mtype.map(Box::new), body: Box::new(body) };
    }
    body
}

/// The module type `functor (X1 : S1) ... (Xn : Sn) -> result`.
fn functor_type(params: FunctorParams, mut result: ModType) -> ModType {
    for (param, param_type) in params.into_iter().rev() {
        result = ModType::MTFunctor { param, param_type: param_type.map(Box::new), result: Box::new(result) };
    }
    result
}

/// [e1; ...; en] is e1 :: ... :: en :: []
fn list_expr(items: Vec<Expr>) -> Expr {
    let mut result = make_construct(name(b"[]"), None, None);
    for e in items.into_iter().rev() {
        result = make_construct(name(b"::"), Some(Expr::Tuple(vec![e, result])), None);
    }
    result
}

/// [p1; ...; pn] is p1 :: ... :: pn :: []
fn list_pattern(items: Vec<Pat>, loc: Option<Loc>) -> Pat {
    let mut result = make_pconstruct(name(b"[]"), None, loc.clone());
    for p in items.into_iter().rev() {
        result = make_pconstruct(name(b"::"), Some(make_ptuple2(p, result, None)), loc.clone());
    }
    result
}

/// `fun params -> body`; just `body` if there are no parameters (which
/// happens with `fun (type a) -> body`).
fn make_fun(params: Vec<Param>, body: Expr) -> Expr {
    if params.is_empty() {
        return body;
    }
    Expr::Fun { params, body: Box::new(body) }
}

/// Is `func` the Var that `e1.(e2)` and the like stand for? (Array.get,
/// String.get, or a user-defined indexing operator)
fn is_index_getter(func: &Expr) -> bool {
    let Expr::Var { name, path, .. } = func else {
        return false;
    };
    if let Some(path) = path
        && path.len() == 1
        && (&*path[0] == b"Array" || &*path[0] == b"String")
        && &**name == b"get"
    {
        return true;
    }
    name.first() == Some(&b'.') && (name.ends_with(b"()") || name.ends_with(b"[]") || name.ends_with(b"{}"))
}

/// The setter for an indexing getter: `e1.(e2) <- e3` is `Array.set e1 e2
/// e3`, `e1.%(e2) <- e3` is `( .%()<- ) e1 e2 e3`.
fn index_setter(func: &Expr) -> Expr {
    let Expr::Var { name: getter, path, .. } = func else { unreachable!() };
    if getter.first() != Some(&b'.') {
        return make_var(name(b"set"), path.clone(), None);
    }
    make_var(concat(&[getter, b"<-"]), path.clone(), None)
}

fn operator_name(tok: &Token) -> Name {
    match operator_token_name(tok.kind) {
        Ok(Some(name)) => name.as_bytes().into(),
        _ => value(tok),
    }
}

/// wrap(n, nbits) of values.py: the signed `nbits`-bit integer equal to n
/// modulo 2^nbits, from the 64 bits of n (two's complement).
fn wrap(n: u64, nbits: u32) -> i64 {
    if nbits == 64 {
        return n as i64;
    }
    let shift = 64 - nbits;
    ((n << shift) as i64) >> shift
}

fn bits_of(c: &Constant) -> u32 {
    match c {
        Constant::Int32(_) => 32,
        Constant::Int(_) => 63,
        _ => 64,
    }
}

/// The numeric constant -value (int, float or boxed integer).
fn negate(c: Constant) -> Constant {
    let bits = bits_of(&c);
    let neg = |i: i64| wrap((i as u64).wrapping_neg(), bits);
    match c {
        Constant::Float(f) => Constant::Float(-f),
        Constant::Int(i) => Constant::Int(neg(i)),
        Constant::Int32(i) => Constant::Int32(neg(i)),
        Constant::Int64(i) => Constant::Int64(neg(i)),
        Constant::Nativeint(i) => Constant::Nativeint(neg(i)),
        Constant::String(_) => c,
    }
}

/// `-e`, `-.e`, `+e`, `+.e`. As in the compiler (mkuminus, mkuplus), the
/// sign is folded into numeric constants.
fn unary_operator(k: Kind, arg: Expr) -> Expr {
    if let Expr::Const(c) = &arg {
        let boxed = matches!(c, Constant::Int32(_) | Constant::Int64(_) | Constant::Nativeint(_));
        if boxed && k == Kind::MINUS {
            return Expr::Const(negate(c.clone()));
        }
        if let Constant::Int(_) | Constant::Float(_) = c {
            let is_float = matches!(c, Constant::Float(_));
            if k == Kind::MINUS || (k == Kind::MINUSDOT && is_float) {
                return Expr::Const(negate(c.clone()));
            }
            if k == Kind::PLUS || (k == Kind::PLUSDOT && is_float) {
                return arg;
            }
        }
    }
    let name: &[u8] = match k {
        Kind::MINUS => b"~-",
        Kind::MINUSDOT => b"~-.",
        Kind::PLUS => b"~+",
        _ => b"~+.",
    };
    make_apply2(var(name), arg, None)
}

// -- Literals --

/// The runtime's parse_intnat (runtime/ints.c), as in values.py: optional
/// sign, optional 0x/0o/0b/0u prefix, digits and underscores. Decimal
/// numbers must fit in a signed `nbits`-bit integer; the others in an
/// unsigned one.
fn parse_intnat(s: &[u8], nbits: u32) -> Option<i64> {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut i = 0;
    let mut negative = false;
    if at(i) == b'-' {
        negative = true;
        i = 1;
    } else if at(i) == b'+' {
        i = 1;
    }
    let mut base = 10;
    let mut is_signed = true;
    if at(i) == b'0' && at(i + 1) != 0 && b"xXoObBuU".contains(&at(i + 1)) {
        base = match at(i + 1) | 0x20 {
            b'x' => 16,
            b'o' => 8,
            b'b' => 2,
            _ => 10,
        };
        is_signed = false;
        i += 2;
    }
    // The first character must be a digit; then digits or underscores.
    if at(i) == 0 || at(i) == b'_' {
        return None;
    }
    let mut res: u64 = 0;
    for &c in &s[i..] {
        if c == b'_' {
            continue;
        }
        let d = match c {
            b'0'..=b'9' => (c - b'0') as u64,
            _ if (c | 0x20).is_ascii_lowercase() => ((c | 0x20) - b'a' + 10) as u64,
            _ => 99,
        };
        if d >= base {
            return None;
        }
        // over 64 bits
        if res > (u64::MAX - d) / base {
            return None;
        }
        res = res * base + d;
    }
    if is_signed {
        let limit = 1u64 << (nbits - 1);
        if res > limit || (!negative && res == limit) {
            return None;
        }
    } else if nbits < 64 && res >= 1u64 << nbits {
        return None;
    }
    Some(wrap(if negative { res.wrapping_neg() } else { res }, nbits))
}

/// The value of an integer literal, as the compiler computes it (Misc.
/// Int_literal_converter.int): `max_int + 1` is accepted.
fn int_of_literal(lit: &[u8], nbits: u32) -> Option<i64> {
    let n = parse_intnat(&[b"-", lit].concat(), nbits)?;
    Some(wrap((n as u64).wrapping_neg(), nbits))
}

/// The value of an INT, FLOAT, CHAR or STRING token.
fn constant(tok: &Token) -> Res<Constant> {
    match tok.kind {
        Kind::INT => {
            let (kind, nbits): (fn(i64) -> Constant, u32) = match tok.modifier {
                0 => (Constant::Int, 63),
                b'l' => (Constant::Int32, 32),
                b'L' => (Constant::Int64, 64),
                b'n' => (Constant::Nativeint, 64),
                _ => return error_at(tok, "unknown modifier in integer literal"),
            };
            match int_of_literal(tok.text(), nbits) {
                Some(n) => Ok(kind(n)),
                None => error_at(tok, "integer literal exceeds the range of representable integers"),
            }
        }
        Kind::FLOAT => {
            if tok.modifier != 0 {
                return error_at(tok, "unknown modifier in float literal");
            }
            // (strtod reads hexadecimal floats too)
            Ok(Constant::Float(floats::float_of_string(tok.text()).unwrap_or(f64::NAN)))
        }
        Kind::CHAR => Ok(Constant::Int(tok.text()[0] as i64)),
        _ => Ok(Constant::String(value(tok))),
    }
}

// -- Hints for disambiguation --

/// The constructor patterns at the top of a pattern (through `|` and
/// `as`).
fn is_named_constructor(name: &[u8]) -> bool {
    !matches!(name, b"::" | b"[]" | b"()" | b"true" | b"false")
}

fn top_constructors<'a>(p: &'a mut Pat, result: &mut Vec<&'a mut Pat>) {
    let named = matches!(&p.desc, PatDesc::PConstruct { name, .. } if is_named_constructor(name));
    if named {
        result.push(p);
        return;
    }
    match &mut p.desc {
        PatDesc::POr(left, right) => {
            top_constructors(left, result);
            top_constructors(right, result);
        }
        PatDesc::PAlias { pat, .. } => top_constructors(pat, result),
        _ => {}
    }
}

/// The constructor patterns at the top of a pattern, or of the components
/// of a tuple pattern (through `|` and `as`), with their position: "" at
/// the top, "i." for the i-th component, "i.j." inside it...
fn positioned_constructors<'a>(p: &'a mut Pat, position: &str, result: &mut Vec<(String, &'a mut Pat)>) {
    if !matches!(p.desc, PatDesc::PTuple(_) | PatDesc::POr(..) | PatDesc::PAlias { .. }) {
        let mut top = vec![];
        top_constructors(p, &mut top);
        result.extend(top.into_iter().map(|c| (position.to_string(), c)));
        return;
    }
    match &mut p.desc {
        PatDesc::PTuple(items) => {
            for (i, item) in items.iter_mut().enumerate() {
                positioned_constructors(item, &format!("{position}{i}."), result);
            }
        }
        PatDesc::POr(left, right) => {
            positioned_constructors(left, position, result);
            positioned_constructors(right, position, result);
        }
        PatDesc::PAlias { pat, .. } => positioned_constructors(pat, position, result),
        _ => unreachable!(),
    }
}

/// The constructors at the top of the cases of a match all have the type
/// of the matched value (and those at the same position in tuples, the
/// type of that component): record their names in each of them
/// (PConstruct.siblings).
fn record_siblings(cases: &mut [Case]) {
    let mut patterns = vec![];
    for c in cases.iter_mut() {
        positioned_constructors(&mut c.pat, "", &mut patterns);
    }
    let names: Vec<(String, Name)> = patterns
        .iter()
        .map(|(position, p)| match &p.desc {
            PatDesc::PConstruct { name, .. } => (position.clone(), last_component(name)),
            _ => unreachable!(),
        })
        .collect();
    for (position, p) in patterns {
        // the names of the constructors at the same position (once each)
        let mut siblings: Vec<Name> = vec![];
        for (other, name) in &names {
            if *other == position && !siblings.contains(name) {
                siblings.push(name.clone());
            }
        }
        if let PatDesc::PConstruct { siblings: s, .. } = &mut p.desc {
            *s = Siblings::Names(siblings);
        }
    }
}

/// The constructors at the top of the cases of an exception handler are
/// exceptions (see S.EXCEPTION).
fn mark_exception_cases(cases: &mut [Case]) {
    for c in cases {
        let mut top = vec![];
        top_constructors(&mut c.pat, &mut top);
        for p in top {
            if let PatDesc::PConstruct { siblings, .. } = &mut p.desc {
                *siblings = Siblings::Exception;
            }
        }
    }
}

/// The modules of the stdlib whose functions have labels only in their
/// interface (e.g. BytesLabels.blit_string, OCaml 5.6's utf8_lexeme.ml):
/// the implementation is `include Bytes`, compiled with -nolabels. The
/// type checker orders the arguments as the labels of the interface, which
/// we do not know: we take them in the order of the source. (Were they not
/// in that order, the rebuilt compiler would differ: this cannot make a
/// check succeed wrongly.)
fn is_labels_module(name: &[u8]) -> bool {
    matches!(name, b"ArrayLabels" | b"BytesLabels" | b"ListLabels" | b"StringLabels" | b"FloatArrayLabels")
}

/// For an application `head args` (with these labels): record, in the
/// constructors among the arguments of `M.f`, that they may be of a type
/// of M (Construct.applied_in). Returns the labels to use (see
/// is_labels_module).
fn application_hints(head: &Expr, args: &mut [Expr], labels: Vec<Name>) -> Vec<Name> {
    let Expr::Var { path: Some(path), .. } = head else {
        return labels;
    };
    let Some(module) = path.first() else {
        return labels;
    };
    for a in args.iter_mut() {
        if let Expr::Construct { applied_in, .. } = a {
            *applied_in = Some(module.clone());
        }
    }
    if is_labels_module(module) {
        if labels.iter().any(|l| !l.is_empty() && l[0] != b'~') {
            return labels;
        }
        return labels.iter().map(|_| name(b"")).collect();
    }
    labels
}

/// Record the type of the expression e given by an annotation (the path
/// of its head type constructor, if any): on the constructors it may
/// evaluate to (they are then disambiguated by that type).
fn annotate(e: &mut Expr, path: &Option<Path>) {
    let Some(p) = path else { return };
    match e {
        Expr::Construct { annot, .. } => {
            if annot.is_none() {
                *annot = Some(p.clone());
            }
        }
        Expr::If { then_, else_, .. } => {
            annotate(then_, path);
            if let Some(else_) = else_ {
                annotate(else_, path);
            }
        }
        Expr::Match { cases, exn_cases, .. } => {
            for c in cases {
                annotate(&mut c.body, path);
            }
            for c in exn_cases.iter_mut().flatten() {
                annotate(&mut c.body, path);
            }
        }
        Expr::Try { body, cases } => {
            annotate(body, path);
            for c in cases {
                annotate(&mut c.body, path);
            }
        }
        Expr::Sequence(_, second) => annotate(second, path),
        Expr::Let { body, .. } | Expr::LetOpen { body, .. } | Expr::LetModule { body, .. } => annotate(body, path),
        Expr::LetException { body, .. } => annotate(body, path),
        _ => {}
    }
}

/// The same for a pattern.
fn annotate_pattern(p: &mut Pat, path: &Option<Path>) {
    let Some(new) = path else { return };
    match &mut p.desc {
        PatDesc::PConstruct { annot, .. } | PatDesc::PVar { annot, .. } => {
            if annot.is_none() {
                *annot = Some(new.clone());
            }
        }
        PatDesc::POr(left, right) => {
            annotate_pattern(left, path);
            annotate_pattern(right, path);
        }
        PatDesc::PAlias { pat, .. } => annotate_pattern(pat, path),
        _ => {}
    }
}

/// If the tokens of a type are `[params] M.N.t` (and nothing else), the
/// path of the type constructor ("M", "N", "t").
fn type_name(tokens: &[Token]) -> Option<Path> {
    let last = tokens.last()?;
    if last.kind != Kind::LIDENT {
        return None;
    }
    if tokens.iter().any(|t| matches!(t.kind, Kind::MINUSGREATER | Kind::STAR | Kind::AS)) {
        return None;
    }
    // the names, from the last one back
    let mut names = vec![value(last)];
    let mut i = tokens.len() as isize - 2;
    while i >= 1 && tokens[i as usize].kind == Kind::DOT && tokens[i as usize - 1].kind == Kind::UIDENT {
        names.push(value(&tokens[i as usize - 1]));
        i -= 2;
    }
    names.reverse();
    Some(path(names))
}

// -- Entry points --

fn make_parser(text: &[u8], file: &Bytes) -> Res<Parser> {
    Ok(Parser { tokens: tokenize(text, file)?, pos: 0, file: file.clone(), type_head: None })
}

/// The items of a .ml file; `file` is the name used in locations.
pub fn parse_implementation(text: &[u8], file: &Bytes) -> Res<Vec<StrItem>> {
    make_parser(text, file)?.parse_structure(Kind::EOF)
}

/// The items of a .mli file.
pub fn parse_interface(text: &[u8], file: &Bytes) -> Res<Vec<SigItem>> {
    make_parser(text, file)?.parse_signature(Kind::EOF)
}
