//! The lexer and the parser: a few trees, and the standard library.

use interpreter::ast::*;
use interpreter::lexer::{Kind, tokenize};
use interpreter::parser::{parse_implementation, parse_interface};

fn file() -> Bytes {
    b"test.ml".as_slice().into()
}

fn parse(text: &str) -> Vec<StrItem> {
    parse_implementation(text.as_bytes(), &file()).unwrap_or_else(|e| panic!("{text}: {e}"))
}

/// The expression of `let x = <e>`.
fn expr(text: &str) -> Expr {
    match parse(&format!("let x = {text}")).pop() {
        Some(StrItem::SLet { mut bindings, .. }) => bindings.pop().unwrap().expr,
        other => panic!("{other:?}"),
    }
}

fn is_var(e: &Expr, expected: &str) -> bool {
    matches!(e, Expr::Var { name, .. } if &**name == expected.as_bytes())
}

#[test]
fn tokens() {
    let tokens =
        tokenize(b"let ( +! ) = fun ~x ?y:(z = 1) -> x.%{y} (* c *) 1_000L 0x1p-3 'a' {id|s|id}", &file()).unwrap();
    let kinds: Vec<Kind> = tokens.iter().map(|t| t.kind).collect();
    use Kind::*;
    assert_eq!(
        kinds,
        [
            LET,
            LPAREN,
            INFIXOP2,
            RPAREN,
            EQUAL,
            FUN,
            TILDE,
            LIDENT,
            OPTLABEL,
            LPAREN,
            LIDENT,
            EQUAL,
            INT,
            RPAREN,
            MINUSGREATER,
            LIDENT,
            DOTOP,
            LBRACE,
            LIDENT,
            RBRACE,
            INT,
            FLOAT,
            CHAR,
            STRING,
            EOF
        ]
    );
    let t = &tokens[20];
    assert_eq!((t.text(), t.modifier, t.col, t.end_col), (&b"1_000"[..], b'L', 49, 55));
    assert_eq!(tokens[23].delim.as_deref(), Some(&b"id"[..]));
    assert!(tokenize(b"\"unterminated", &file()).is_err());
    assert!(tokenize(b"(* unterminated", &file()).is_err());
}

#[test]
fn literals() {
    let c = |text| match expr(text) {
        Expr::Const(c) => c,
        e => panic!("{e:?}"),
    };
    assert_eq!(c("4611686018427387904"), Constant::Int(-4611686018427387904));
    assert_eq!(c("-0x8000_0000l"), Constant::Int32(-2147483648));
    assert_eq!(c("0xffff_ffff_ffff_ffffL"), Constant::Int64(-1));
    assert_eq!(c("- 1.5"), Constant::Float(-1.5));
    assert_eq!(c("0x1p-3"), Constant::Float(0.125));
    assert_eq!(c("'\\n'"), Constant::Int(10));
    assert!(parse_implementation(b"let x = 4611686018427387905", &file()).is_err());
}

#[test]
fn sugar() {
    // e1.(e2) <- e3 is Array.set e1 e2 e3
    let Expr::Apply { func, args, labels: None } = expr("a.(i) <- v") else { panic!() };
    assert!(matches!(&*func, Expr::Var { name, path: Some(p), .. } if &**name == b"set" && &*p[0] == b"Array"));
    assert_eq!(args.len(), 3);
    // [a; b] is a :: b :: []
    let Expr::Construct { name, arg: Some(arg), .. } = expr("[a; b]") else { panic!() };
    assert_eq!(&*name, b"::");
    assert!(matches!(&*arg, Expr::Tuple(items) if is_var(&items[0], "a")));
    // a + b * c
    let Expr::Apply { func, args, .. } = expr("a + b * c") else { panic!() };
    assert!(is_var(&func, "+"));
    assert!(matches!(&args[1], Expr::Apply { func, .. } if is_var(func, "*")));
    // labels
    let Expr::Apply { labels: Some(labels), .. } = expr("f ~x ?y:z w") else { panic!() };
    let labels: Vec<&[u8]> = labels.iter().map(|l| &**l).collect();
    assert_eq!(labels, [&b"~x"[..], b"?y", b""]);
    // function cases is fun x -> match x with cases
    let Expr::Fun { params, body } = expr("function A -> 1 | B -> 2") else { panic!() };
    assert_eq!(params.len(), 1);
    let Expr::Match { cases, exn_cases: None, .. } = &*body else { panic!() };
    // (the siblings of each constructor: those of the other cases)
    let PatDesc::PConstruct { siblings: Siblings::Names(names), .. } = &cases[0].pat.desc else { panic!() };
    assert_eq!(names.len(), 2);
}

#[test]
fn exception_cases() {
    let Expr::Match { cases, exn_cases: Some(exn_cases), .. } =
        expr("match f () with A -> 1 | exception E -> 2 | exception F | B -> 3")
    else {
        panic!()
    };
    assert_eq!((cases.len(), exn_cases.len()), (2, 2));
    let PatDesc::PConstruct { name, siblings: Siblings::Exception, .. } = &exn_cases[1].pat.desc else { panic!() };
    assert_eq!(&**name, b"F");
    assert_eq!(cases[1].body, exn_cases[1].body);
}

#[test]
fn locations() {
    // A Var in parentheses: from the opening one to after the closing one
    let Expr::Var { loc: Some(loc), .. } = expr("( y )") else { panic!() };
    assert_eq!((loc.line, loc.col, loc.end_col), (1, 8, 13));
    // after a line directive
    let items = parse("# 10 \"other.ml\"\nlet x = y");
    let StrItem::SLet { bindings, .. } = &items[0] else { panic!() };
    let Expr::Var { loc: Some(loc), .. } = &bindings[0].expr else { panic!() };
    assert_eq!((&*loc.file, loc.line, loc.col), (&b"other.ml"[..], 10, 8));
}

#[test]
fn errors() {
    let e = parse_implementation(b"let x = (1", &file()).unwrap_err();
    assert_eq!(e.0, "test.ml:1:10: expected RPAREN (at EOF)");
    let e = parse_implementation(b"let x = 1 <- 2", &file()).unwrap_err();
    assert_eq!(e.0, "test.ml:1:10: invalid left-hand side for <-");
}

/// Every file of the standard library parses.
#[test]
fn stdlib() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../ocaml/stdlib");
    let Ok(entries) = std::fs::read_dir(dir) else {
        eprintln!("no {dir}: skipped");
        return;
    };
    let mut n = 0;
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.to_str().unwrap().to_string();
        let file: Bytes = name.as_bytes().into();
        let parse = match path.extension().and_then(|e| e.to_str()) {
            Some("ml") => |t: &[u8], f: &Bytes| parse_implementation(t, f).map(drop),
            Some("mli") => |t: &[u8], f: &Bytes| parse_interface(t, f).map(drop),
            _ => continue,
        };
        parse(&std::fs::read(&path).unwrap(), &file).unwrap_or_else(|e| panic!("{e}"));
        n += 1;
    }
    assert!(n > 100, "{n} files");
}
