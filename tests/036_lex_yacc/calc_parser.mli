type token =
  | INT of (
# 1 "calc_parser.mly"
        int
# 6 "calc_parser.mli"
)
  | IDENT of (
# 2 "calc_parser.mly"
        string
# 11 "calc_parser.mli"
)
  | PLUS
  | MINUS
  | TIMES
  | DIV
  | LPAREN
  | RPAREN
  | LET
  | EQUAL
  | IN
  | EOL
  | EOF

val main :
  (Lexing.lexbuf  -> token) -> Lexing.lexbuf -> int option
