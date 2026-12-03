/* A grammar for tests/oracle_engines.ml: precedences, an epsilon
   production, error recovery. */
%token <int> INT
%token <string> IDENT
%token PLUS TIMES MINUS LPAREN RPAREN COMMA SEMI EOF
%left PLUS MINUS
%left TIMES
%nonassoc UMINUS
%start main
%type <int> main
%%
main:
    stmts EOF { 0 }
  | error EOF { 1 }
;
stmts:
    /* empty */ { 0 }
  | stmts stmt SEMI { 0 }
  | stmts error SEMI { 0 }
;
stmt:
    expr { 0 }
  | IDENT LPAREN args RPAREN { 0 }
;
args:
    /* empty */ { 0 }
  | expr { 0 }
  | args COMMA expr { 0 }
;
expr:
    INT { 0 }
  | IDENT { 0 }
  | expr PLUS expr { 0 }
  | expr MINUS expr { 0 }
  | expr TIMES expr { 0 }
  | MINUS expr %prec UMINUS { 0 }
  | LPAREN expr RPAREN { 0 }
  | LPAREN error RPAREN { 0 }
;
