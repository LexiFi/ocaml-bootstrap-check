{ open Calc_parser }
let digit = ['0'-'9']
rule token = parse
  | [' ' '\t'] { token lexbuf }
  | '\n' { EOL }
  | (digit+ as n) { INT (int_of_string n) }
  | "let" { LET }
  | (['a'-'z'] ['a'-'z' '0'-'9']* as id) { IDENT id }
  | "0x" (['0'-'9' 'a'-'f']+ as h) { INT (int_of_string ("0x" ^ h)) }
  | '+' { PLUS } | '-' { MINUS } | '*' { TIMES } | '/' { DIV }
  | '(' { LPAREN } | ')' { RPAREN } | '=' { EQUAL }
  | eof { EOF }
