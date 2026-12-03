(* A lexer for tests/oracle_engines.ml: an entry with bindings (the
   engine with memory of positions) and one without. *)
{ }
rule token = parse
  | [' ' '\t' '\n']+ { 0 }
  | ['a'-'z' '_']+ as id { ignore id; 1 }
  | (['0'-'9']+ as i) ('.' (['0'-'9']* as f))? { ignore (i, f); 2 }
  | "(*" { 3 }
  | '"' ([^ '"' '\\']* as s) ('\\' (_ as c))? '"' { ignore (s, c); 4 }
  | ['a'-'z']+ '=' (['0'-'9']+ as n) ';' { ignore n; 5 }
  | eof { 6 }
  | ['+' '-' '*' '/' '<' '>' '=']+ { 7 }
and simple = parse
  | ['a'-'z']+ { 0 }
  | ['0'-'9']+ '.' ['0'-'9']+ { 1 }
  | ['0'-'9']+ { 2 }
  | "<-" | "->" | "<" | ">" | "-" { 3 }
  | eof { 4 }
  | _ { 5 }
