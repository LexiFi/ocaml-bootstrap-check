%token <int> INT
%token <string> IDENT
%token PLUS MINUS TIMES DIV LPAREN RPAREN LET EQUAL IN EOL EOF
%left PLUS MINUS
%left TIMES DIV
%nonassoc UMINUS
%start main
%type <int option> main
%%
main:
    expr EOL                { Some $1 }
  | EOF                     { None }
  | error EOL               { Some (-1) }
;
expr:
    INT                     { $1 }
  | IDENT                   { try List.assoc $1 !Calc_env.env with Not_found -> 0 }
  | LPAREN expr RPAREN      { $2 }
  | expr PLUS expr          { $1 + $3 }
  | expr MINUS expr         { $1 - $3 }
  | expr TIMES expr         { $1 * $3 }
  | expr DIV expr           { $1 / $3 }
  | MINUS expr %prec UMINUS { - $2 }
  | LET IDENT EQUAL expr    { Calc_env.env := ($2, $4) :: !Calc_env.env; $4 }
;
