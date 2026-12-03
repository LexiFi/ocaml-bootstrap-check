(* The oracle for the interpreter's lexing and parsing engines: each step of the
   real OCaml's engines on a lexer and a grammar of tests/engines/.

     ocaml tests/oracle_engines.ml tests/data

   (from interpreter/: it writes tests/engines/testlexer.ml and testparser.ml
   with ocamllex and ocamlyacc, then reads them) writes
   tests/data/oracle_engines.txt, one item a line, fields separated by
   spaces, strings in hexadecimal:

     lextables BASE BACKTRK DEFAULT TRANS CHECK BASE_CODE BACKTRK_CODE
               DEFAULT_CODE TRANS_CODE CHECK_CODE CODE
     lexentry NAME STATE MEMSIZE EOF_ACTION
     lex NAME INPUT STEP;STEP...     a step: action,start_pos,curr_pos,
                                     mem/mem/..., or !message
     parsetables TRANSL_CONST TRANSL_BLOCK LHS LEN DEFRED DGOTO SINDEX
                 RINDEX GINDEX TABLESIZE TABLE CHECK NAMES_CONST
                 NAMES_BLOCK START  (the int arrays: ints separated by ,)
     parse TOKEN,TOKEN... STEP;STEP...
         a token: cN (constant constructor N), iT:N (constructor of tag T
         with an int), sT:HEX (with a string); a step: the command, the
         result, then sp, state, errflag, curr_char, asp, rule_len,
         rule_number, stacksize, separated by , *)

let hex s =
  String.concat "" (List.init (String.length s)
                      (fun i -> Printf.sprintf "%02x" (Char.code s.[i])))

let ints a = String.concat "," (Array.to_list (Array.map string_of_int a))

let dir = if Array.length Sys.argv > 1 then Sys.argv.(1) else "."
let oc = open_out_bin (Filename.concat dir "oracle_engines.txt")
let line fields = output_string oc (String.concat " " fields ^ "\n")

let () =
  if Sys.command "ocamllex -q tests/engines/testlexer.mll" <> 0
  || Sys.command "ocamlyacc tests/engines/testparser.mly" <> 0
  then failwith "ocamllex or ocamlyacc failed";;

#use "engines/testlexer.ml";;
#use "engines/testparser.ml";;

let read_file name =
  let ic = open_in_bin name in
  let s = really_input_string ic (in_channel_length ic) in
  close_in ic; s

(* The integer after the first occurrence of [prefix] after [after]. *)
let int_after text after prefix =
  let find_from i pat =
    let n = String.length pat in
    let rec go i =
      if i + n > String.length text then raise Not_found
      else if String.sub text i n = pat then i + n else go (i + 1) in
    go i
  in
  let i = find_from (find_from 0 after) prefix in
  let j = ref i in
  while text.[!j] = '-' || (text.[!j] >= '0' && text.[!j] <= '9') do incr j done;
  int_of_string (String.sub text i (!j - i))

(* -- Lexing -- *)

let lexer_text = read_file "tests/engines/testlexer.ml"

let t = __ocaml_lex_tables
let () =
  line ["lextables"; hex t.Lexing.lex_base; hex t.lex_backtrk; hex t.lex_default;
        hex t.lex_trans; hex t.lex_check; hex t.lex_base_code;
        hex t.lex_backtrk_code; hex t.lex_default_code; hex t.lex_trans_code;
        hex t.lex_check_code; hex t.lex_code]

(* The entries: name, initial state, size of lex_mem (0: the engine
   without memory), action at the end of the input *)
let entries =
  ["token", 0, int_after lexer_text "token lexbuf =" "Array.make ", 6;
   "simple", int_after lexer_text "simple lexbuf =" "_rec lexbuf ", 0, 4]

let () =
  List.iter (fun (name, state, memsize, eof) ->
    line ["lexentry"; name; string_of_int state; string_of_int memsize;
          string_of_int eof])
    entries

let inputs =
  [""; "abc"; "abc def"; "12"; "12.5"; "12."; "x=12;"; "x=12"; "x=;";
   "\"a string\""; "\"esc\\n\""; "\"unterminated"; "(* c"; "+-*/<>=";
   "a1"; "<-->"; "1.2.3"; "\n\t  x"; "foo_bar 12.25 \"s\\\"\" y=3;";
   "?"; "a\000b"; String.make 300 'a'; "1.x"]

let () =
  List.iter (fun (name, state0, memsize, eof_action) ->
    List.iter (fun input ->
      let lb = Lexing.from_string input in
      let steps = ref [] in
      let rec loop n =
        if memsize > 0 then lb.Lexing.lex_mem <- Array.make memsize (-1);
        let rec go state =
          let r =
            if memsize > 0 then Lexing.new_engine __ocaml_lex_tables state lb
            else Lexing.engine __ocaml_lex_tables state lb in
          if r < 0 then (lb.Lexing.refill_buff lb; go r) else r
        in
        match go state0 with
        | action ->
            steps :=
              Printf.sprintf "%d,%d,%d,%s" action lb.Lexing.lex_start_pos
                lb.Lexing.lex_curr_pos
                (String.concat "/" (Array.to_list
                   (Array.map string_of_int lb.Lexing.lex_mem)))
              :: !steps;
            if action <> eof_action && n < 1000 then loop (n + 1)
        | exception Failure m -> steps := ("!" ^ hex m) :: !steps
      in
      loop 0;
      line ["lex"; name; (if input = "" then "-" else hex input);
            String.concat ";" (List.rev !steps)])
      inputs)
    entries

(* -- Parsing -- *)

let parser_text = read_file "tests/engines/testparser.ml"
let start = int_after parser_text "Parsing.yyparse yytables" " "

let () =
  let t = yytables in
  line ["parsetables"; ints t.Parsing.transl_const; ints t.transl_block;
        hex t.lhs; hex t.len; hex t.defred; hex t.dgoto; hex t.sindex;
        hex t.rindex; hex t.gindex; string_of_int t.tablesize; hex t.table;
        hex t.check; hex t.names_const; hex t.names_block;
        string_of_int start]

(* Parsing.parser_env, with the positions as integers *)
type env =
  { mutable s_stack : int array;
    mutable v_stack : Obj.t array;
    mutable symb_start_stack : int array;
    mutable symb_end_stack : int array;
    mutable stacksize : int;
    mutable stackbase : int;
    mutable curr_char : int;
    mutable lval : Obj.t;
    mutable symb_start : int;
    mutable symb_end : int;
    mutable asp : int;
    mutable rule_len : int;
    mutable rule_number : int;
    mutable sp : int;
    mutable state : int;
    mutable errflag : int }

external parse_engine : Parsing.parse_tables -> env -> int -> Obj.t -> int
  = "caml_parse_engine"

let token_repr (t : token) =
  let r = Obj.repr t in
  if Obj.is_int r then Printf.sprintf "c%d" (Obj.obj r)
  else
    let f = Obj.field r 0 in
    if Obj.is_int f then Printf.sprintf "i%d:%d" (Obj.tag r) (Obj.obj f)
    else Printf.sprintf "s%d:%s" (Obj.tag r) (hex (Obj.obj f))

(* Parsing.yyparse, with small stacks (4, doubled when full), and the rule
   numbers as semantic values; stops at the first semantic action of
   rule 0 (the start: in yyparse, it raises YYexit). *)
let parse tokens =
  let env =
    { s_stack = Array.make 4 0; v_stack = Array.make 4 (Obj.repr ());
      symb_start_stack = Array.make 4 0; symb_end_stack = Array.make 4 0;
      stacksize = 4; stackbase = 1; curr_char = start; lval = Obj.repr ();
      symb_start = 0; symb_end = 0; asp = 0; rule_len = 0; rule_number = 0;
      sp = 0; state = 0; errflag = 0 } in
  let grow () =
    let n = 2 * env.stacksize in
    let g a x = Array.init n (fun i -> if i < env.stacksize then a.(i) else x) in
    env.s_stack <- g env.s_stack 0;
    env.v_stack <- g env.v_stack (Obj.repr ());
    env.symb_start_stack <- g env.symb_start_stack 0;
    env.symb_end_stack <- g env.symb_end_stack 0;
    env.stacksize <- n in
  let tokens = ref tokens and pos = ref 0 in
  let steps = ref [] in
  let rec loop n cmd arg =
    let r = parse_engine yytables env cmd arg in
    steps := Printf.sprintf "%d,%d,%d,%d,%d,%d,%d,%d,%d,%d" cmd r env.sp
        env.state env.errflag env.curr_char env.asp env.rule_len
        env.rule_number env.stacksize :: !steps;
    if n < 10000 then
    match r with
    | 0 (* Read_token *) ->
        let t = match !tokens with t :: l -> tokens := l; t | [] -> EOF in
        env.symb_start <- !pos; env.symb_end <- !pos + 1; incr pos;
        loop (n + 1) 1 (Obj.repr t)
    | 1 (* Raise_parse_error *) -> ()
    | 2 -> grow (); loop (n + 1) 2 (Obj.repr ())
    | 3 -> grow (); loop (n + 1) 3 (Obj.repr ())
    | 4 (* Compute_semantic_action *) ->
        if env.rule_number <> 0 then
          loop (n + 1) 4 (Obj.repr env.rule_number)
    | _ (* Call_error_function *) -> loop (n + 1) 5 (Obj.repr ())
  in
  loop 0 0 (Obj.repr ());
  List.rev !steps

let sentences =
  [[EOF];
   [INT 1; SEMI; EOF];
   [INT 1; PLUS; INT 2; TIMES; INT 3; SEMI; EOF];
   [MINUS; LPAREN; INT 1; MINUS; INT 2; RPAREN; TIMES; IDENT "x"; SEMI; EOF];
   [IDENT "f"; LPAREN; INT 1; COMMA; IDENT "y"; COMMA; INT 3; RPAREN; SEMI;
    IDENT "g"; LPAREN; RPAREN; SEMI; EOF];
   [LPAREN; LPAREN; LPAREN; LPAREN; LPAREN; LPAREN; INT 1; RPAREN; RPAREN;
    RPAREN; RPAREN; RPAREN; RPAREN; SEMI; EOF];
   (* errors *)
   [INT 1; PLUS; SEMI; INT 2; SEMI; EOF];
   [IDENT "f"; LPAREN; INT 1; COMMA; SEMI; EOF];
   [LPAREN; PLUS; RPAREN; SEMI; EOF];
   [RPAREN; EOF];
   [INT 1; INT 2; SEMI; EOF];
   [INT 1; SEMI; INT 2];
   [PLUS; PLUS; PLUS; EOF];
   [SEMI; SEMI; INT 1; SEMI; EOF];
   [LPAREN; INT 1; INT 2; RPAREN; SEMI; IDENT "z"; SEMI; EOF]]

let () =
  List.iter (fun tokens ->
    line ["parse"; String.concat "," (List.map token_repr tokens);
          String.concat ";" (parse tokens)])
    sentences

let () = close_out oc
