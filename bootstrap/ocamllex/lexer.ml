(* A hand-written replacement for lex/lexer.mll, the lexer of ocamllex.

   The OCaml build generates lex/lexer.ml from lex/lexer.mll with
   boot/ocamllex, a bytecode executable. To avoid it, ocamllex is first run
   with this lexer, written by hand, to generate lex/lexer.ml; then
   ocamllex, with the generated lexer, regenerates it: the two outputs must
   be identical (see bootstrap/ocamllex.py). This file then only needs to
   behave like lex/lexer.mll on lex/lexer.mll itself.

   It follows the rules of lex/lexer.mll one by one (same tokens, same
   positions, same errors). Rather than an automaton, it reads the whole
   input first, and works on a string with absolute positions. *)

open Syntax
open Parser

exception Lexical_error of string * string * int * int

(* The input, and the current position in it *)
let text = ref ""
let pos = ref 0                 (* absolute offset of the next character *)
let fname = ref ""
let lnum = ref 1                (* current line *)
let bol = ref 0                 (* offset of the beginning of the line *)
let started = ref false

let len () = String.length !text
let at_end () = !pos >= len ()
let peek k = if !pos + k < len () then Some !text.[!pos + k] else None
let next () = let c = !text.[!pos] in incr pos; c

(* Read the whole input from the lexbuf (as from_channel would do). *)
let start lexbuf =
  if not !started then begin
    started := true;
    while not lexbuf.Lexing.lex_eof_reached do
      lexbuf.Lexing.refill_buff lexbuf
    done;
    text := Bytes.sub_string lexbuf.Lexing.lex_buffer 0
              lexbuf.Lexing.lex_buffer_len;
    let p = lexbuf.Lexing.lex_curr_p in
    fname := p.Lexing.pos_fname;
    lnum := p.Lexing.pos_lnum
  end

let position offset =
  { Lexing.pos_fname = !fname; pos_lnum = !lnum; pos_bol = !bol;
    pos_cnum = offset }

(* -- What depends on the version of OCaml --------------------------------

   The tokens of lex/parser.mly. bootstrap/ocamllex.py keeps one of the
   two blocks below, the one for the version being bootstrapped (the
   lines between "(* BEGIN name *)" and "(* END *)"). *)

(* BEGIN tokens with positions *)
(* OCaml >= 5.6: Tparse and Tparse_shortest carry the position of the
   keyword; Taction, the location of the code in braces (to the closing
   brace, at offset end_offset) and the position after that brace. *)
let tparse start = Tparse (position start)
let tparse_shortest start = Tparse_shortest (position start)
let taction f start_offset start_line start_bol end_offset =
  let start_p = { Lexing.pos_fname = f; pos_lnum = start_line;
                  pos_bol = start_bol; pos_cnum = start_offset } in
  Taction (location_of_positions start_p (position end_offset),
           position (end_offset + 1))
(* END *)

(* BEGIN tokens without positions *)
(* OCaml < 5.6 *)
let tparse _ = Tparse
let tparse_shortest _ = Tparse_shortest
let taction f start_offset start_line start_bol end_offset =
  Taction { loc_file = f; start_pos = start_offset; end_pos = end_offset;
            start_line; start_col = start_offset - start_bol }
(* END *)

let error_at offset msg =
  raise (Lexical_error (msg, !fname, !lnum, offset - !bol + 1))

(* An error inside a string, comment or action: the location is the one
   of its start (handle_lexical_error in lexer.mll) *)
exception Located of string

let located f start_offset start_line start_bol =
  try f () with Located msg ->
    raise (Lexical_error (msg, !fname, start_line,
                          start_offset - start_bol + 1))

let warning offset msg =
  Printf.eprintf "ocamllex warning:\nFile \"%s\", line %d, character %d: %s.\n"
    !fname !lnum (offset - !bol + 1) msg;
  flush stderr

let newline () = incr lnum; bol := !pos     (* incr_loc lexbuf 0 *)

let is_identstart c =
  match c with
  | 'A'..'Z' | 'a'..'z' | '_' | '\192'..'\214' | '\216'..'\246'
  | '\248'..'\255' -> true
  | _ -> false

let is_identbody c = is_identstart c || c = '\'' || ('0' <= c && c <= '9')
let is_digit c = '0' <= c && c <= '9'
let is_hex c = is_digit c || ('a' <= c && c <= 'f') || ('A' <= c && c <= 'F')
let is_lowercase c = ('a' <= c && c <= 'z') || c = '_'
let is_backslash_escape c =
  match c with '\\' | '\'' | '"' | 'n' | 't' | 'b' | 'r' | ' ' -> true
  | _ -> false

let char_for_backslash = function
  | 'n' -> '\010' | 'r' -> '\013' | 'b' -> '\008' | 't' -> '\009' | c -> c

let hex_value c =
  let d = Char.code c in
  if d >= 97 then d - 87 else if d >= 65 then d - 55 else d - 48

let digit c = Char.code c - 48

(* The longest sequence of characters satisfying p, from offset i *)
let span p i =
  let j = ref i in
  while !j < len () && p !text.[!j] do incr j done;
  !j - i

(* ocaml_ident: (letter | utf8) (identchar | utf8)* *)
let ocaml_ident_length i =
  let is_start c = is_lowercase c || ('A' <= c && c <= 'Z') || c >= '\192'
  and is_char c =
    is_lowercase c || ('A' <= c && c <= 'Z') || c = '\'' || is_digit c
    || c >= '\128' in
  if i < len () && is_start !text.[i] then 1 + span is_char (i + 1) else 0

let buf = Buffer.create 256

(* -- Strings (rule string) ---------------------------------------------- *)

type string_context = Pattern | Action | Comment

let rec string ctx =
  if at_end () then raise (Located "unterminated string");
  let start = !pos in
  match next () with
  | '"' -> ()
  | '\\' ->
      let n = span (fun c -> c = '\013') !pos in
      if peek n = Some '\010' then begin
        (* backslash, newline, blanks *)
        pos := !pos + n + 1;
        let spaces = span (fun c -> c = ' ' || c = '\009') !pos in
        pos := !pos + spaces;
        incr lnum; bol := !pos - spaces;
        string ctx
      end else begin
        match peek 0, peek 1, peek 2, peek 3 with
        | Some c, _, _, _ when is_backslash_escape c ->
            incr pos; Buffer.add_char buf (char_for_backslash c); string ctx
        | Some c, Some d, Some u, _ when is_digit c && is_digit d && is_digit u ->
            pos := !pos + 3;
            let v = 100 * digit c + 10 * digit d + digit u in
            if ctx = Pattern then
              if v > 255 then
                error_at start (Printf.sprintf
                  "illegal backslash escape in string: '\\%c%c%c'" c d u)
              else Buffer.add_char buf (Char.chr v);
            string ctx
        | Some 'o', Some c, Some d, Some u
          when '0' <= c && c <= '3' && '0' <= d && d <= '7'
               && '0' <= u && u <= '7' ->
            pos := !pos + 4;
            Buffer.add_char buf (Char.chr (64 * digit c + 8 * digit d + digit u));
            string ctx
        | Some 'x', Some d, Some u, _ when is_hex d && is_hex u ->
            pos := !pos + 3;
            Buffer.add_char buf (Char.chr (16 * hex_value d + hex_value u));
            string ctx
        | Some 'u', Some '{', _, _
          when span is_hex (!pos + 2) > 0
               && peek (2 + span is_hex (!pos + 2)) = Some '}' ->
            let n = span is_hex (!pos + 2) in
            let s = String.sub !text (!pos + 2) n in
            pos := !pos + n + 3;
            let v = ref 0 in
            String.iter (fun c -> v := 16 * !v + hex_value c) s;
            if ctx = Pattern then
              if not (Uchar.is_valid !v) then
                error_at start (Printf.sprintf
                  "illegal uchar escape in string: '\\u{%s}'" s)
              else Buffer.add_utf_8_uchar buf (Uchar.unsafe_of_int !v);
            string ctx
        | Some c, _, _, _ ->
            incr pos;
            if ctx = Pattern then
              warning start (Printf.sprintf
                "illegal backslash escape in string: '\\%c'" c);
            Buffer.add_char buf '\\'; Buffer.add_char buf c;
            string ctx
        | None, _, _, _ ->
            Buffer.add_char buf '\\'; string ctx
      end
  | '\013' when (let n = span (fun c -> c = '\013') !pos in
                 peek n = Some '\010') ->
      let n = span (fun c -> c = '\013') !pos in
      pos := !pos + n + 1;
      if ctx <> Comment then warning start "unescaped newline in string";
      Buffer.add_string buf (String.sub !text start (n + 2));
      newline ();
      string ctx
  | '\010' ->
      if ctx <> Comment then warning start "unescaped newline in string";
      Buffer.add_char buf '\010';
      newline ();
      string ctx
  | c -> Buffer.add_char buf c; string ctx

(* -- Quoted strings, comments, actions ------------------------------------ *)

let rec quoted_string delim =
  if at_end () then raise (Located "unterminated string");
  let n = span (fun c -> c = '\013') !pos in
  if peek n = Some '\010' then begin
    pos := !pos + n + 1; newline (); quoted_string delim
  end else if peek 0 = Some '|' then begin
    let d = span is_lowercase (!pos + 1) in
    if peek (1 + d) = Some '}' then begin
      let delim' = String.sub !text (!pos + 1) d in
      pos := !pos + d + 2;
      if delim <> delim' then quoted_string delim
    end else (incr pos; quoted_string delim)
  end else (incr pos; quoted_string delim)

(* At the current position: an opening brace, optionally a percent sign
   (or two), an extension identifier and blanks, then a lowercase delimiter
   and a bar. Returns the delimiter and the length matched. *)
let quoted_string_start () =
  let i = ref (!pos + 1) in
  let ok = ref true in
  if !i < len () && !text.[!i] = '%' then begin
    incr i;
    if !i < len () && !text.[!i] = '%' then incr i;
    (* extattrident = ident ('.' ident)* *)
    let ident () =
      if !i < len () && is_identstart !text.[!i] then
        (i := !i + 1 + span is_identbody (!i + 1); true)
      else false in
    if ident () then begin
      while !i + 1 < len () && !text.[!i] = '.' && is_identstart !text.[!i + 1]
      do incr i; ignore (ident ()) done;
      i := !i + span (fun c -> c = ' ' || c = '\009' || c = '\012') !i
    end else ok := false
  end;
  if not !ok then None else begin
    let d = span is_lowercase !i in
    if !i + d < len () && !text.[!i + d] = '|' then
      Some (String.sub !text !i d, !i + d + 1 - !pos)
    else None
  end

(* rule skip_char, after a quote *)
let skip_char () =
  let n = span (fun c -> c = '\013') (!pos + (if peek 0 = Some '\\' then 1 else 0)) in
  let backslash = if peek 0 = Some '\\' then 1 else 0 in
  if peek (backslash + n) = Some '\010' && peek (backslash + n + 1) = Some '\''
  then begin
    pos := !pos + backslash + n + 2;
    incr lnum; bol := !pos - 1
  end else
    match peek 0, peek 1, peek 2, peek 3, peek 4 with
    | Some c, Some '\'', _, _, _ when c <> '\\' && c <> '\'' && c <> '\010'
                                      && c <> '\013' -> pos := !pos + 2
    | Some '\\', Some c, Some d, Some u, Some '\''
      when is_digit c && is_digit d && is_digit u -> pos := !pos + 5
    | Some '\\', Some 'o', Some c, Some d, Some u
      when '0' <= c && c <= '7' && '0' <= d && d <= '7' && '0' <= u && u <= '7'
           && peek 5 = Some '\'' -> pos := !pos + 6
    | Some '\\', Some 'x', Some d, Some u, Some '\''
      when is_hex d && is_hex u -> pos := !pos + 5
    | Some '\\', Some _, Some '\'', _, _ -> pos := !pos + 3
    | _ -> ()

let rec comment depth =
  if at_end () then raise (Located "unterminated comment");
  match peek 0, peek 1 with
  | Some '(', Some '*' -> pos := !pos + 2; comment (depth + 1)
  | Some '*', Some ')' -> pos := !pos + 2; if depth > 0 then comment (depth - 1)
  | Some '"', _ ->
      incr pos; Buffer.clear buf; string Comment; Buffer.clear buf;
      comment depth
  | Some '{', _ when quoted_string_start () <> None ->
      let delim, n = Option.get (quoted_string_start ()) in
      pos := !pos + n; quoted_string delim; comment depth
  | Some '\'', _ -> incr pos; skip_char (); comment depth
  | Some '\010', _ -> incr pos; newline (); comment depth
  | _ ->
      let n = ocaml_ident_length !pos in
      pos := !pos + max n 1;
      comment depth

let rec action stk =
  if at_end () then raise (Located "unterminated action");
  let start = !pos in
  match peek 0, peek 1 with
  | Some '(', Some '*' -> pos := !pos + 2; comment 0; action stk
  | Some '(', _ -> incr pos; action ('(' :: stk)
  | Some '{', _ when quoted_string_start () <> None ->
      let delim, n = Option.get (quoted_string_start ()) in
      pos := !pos + n; quoted_string delim; action stk
  | Some '{', _ -> incr pos; action ('{' :: stk)
  | Some ')', _ ->
      incr pos;
      (match stk with
       | '(' :: stk' -> action stk'
       | _ -> error_at start "Unmatched ) in action")
  | Some '}', _ ->
      incr pos;
      (match stk with
       | [] -> start
       | '{' :: stk' -> action stk'
       | _ -> error_at start "Unmatched } in action")
  | Some '"', _ ->
      incr pos; Buffer.clear buf;
      let line = !lnum and b = !bol in
      located (fun () -> string Action) start line b;
      Buffer.clear buf;
      action stk
  | Some '\'', _ -> incr pos; skip_char (); action stk
  | Some '\010', _ -> incr pos; newline (); action stk
  | _ ->
      let n = ocaml_ident_length !pos in
      pos := !pos + max n 1;
      action stk

(* -- Tokens (rule main) ----------------------------------------------- *)

(* "#" [' ' '\t']* (['0'-'9']+ as num) [' ' '\t']*
   ('\"' ([^ '\010' '\013' '\"']* as name) '\"')? [^ '\010' '\013']*
   '\013'* '\010' : returns (number, name, length) if it matches *)
let line_directive () =
  let i = ref (!pos + 1) in
  i := !i + span (fun c -> c = ' ' || c = '\t') !i;
  let nd = span is_digit !i in
  if nd = 0 then None else begin
    let num = int_of_string (String.sub !text !i nd) in
    i := !i + nd;
    i := !i + span (fun c -> c = ' ' || c = '\t') !i;
    let name =
      if !i < len () && !text.[!i] = '"' then begin
        let n = span (fun c -> c <> '\010' && c <> '\013' && c <> '"') (!i + 1) in
        if !i + 1 + n < len () && !text.[!i + 1 + n] = '"' then begin
          let name = String.sub !text (!i + 1) n in
          i := !i + n + 2; Some name
        end else None
      end else None in
    i := !i + span (fun c -> c <> '\010' && c <> '\013') !i;
    i := !i + span (fun c -> c = '\013') !i;
    if !i < len () && !text.[!i] = '\010' then Some (num, name, !i + 1 - !pos)
    else None
  end

let rec token () =
  if at_end () then (Tend, !pos) else
  let start = !pos in
  match next () with
  | ' ' | '\013' | '\009' | '\012' -> token ()
  | '\010' -> newline (); token ()
  | '#' when (pos := start; line_directive ()) <> None ->
      let num, name, n = Option.get (line_directive ()) in
      pos := start + n;
      (match name with Some f -> fname := f | None -> ());
      lnum := num; bol := !pos;
      token ()
  | '#' -> pos := start + 1; (Thash, start)
  | '(' when peek 0 = Some '*' ->
      incr pos;
      let line = !lnum and b = !bol in
      located (fun () -> comment 0) start line b;
      token ()
  | '_' when not (match peek 0 with Some c -> is_identbody c | None -> false) ->
      (Tunderscore, start)
  | c when is_identstart c ->
      let n = span is_identbody !pos in
      pos := !pos + n;
      let tok = match String.sub !text start (n + 1) with
        | "rule" -> Trule | "parse" -> tparse start
        | "shortest" -> tparse_shortest start
        | "and" -> Tand | "eof" -> Teof | "let" -> Tlet | "as" -> Tas
        | "refill" -> Trefill | s -> Tident s in
      (tok, start)
  | '"' ->
      Buffer.clear buf;
      let line = !lnum and b = !bol in
      located (fun () -> string Pattern) start line b;
      (Tstring (Buffer.contents buf), start)
  | '\'' -> (char_literal start, start)
  | '{' ->
      let n1 = !pos and l1 = !lnum and s1 = !bol and f = !fname in
      let line = !lnum and b = !bol in
      let n2 = located (fun () -> action []) start line b in
      (taction f n1 l1 s1 n2, start)
  | '=' -> (Tequal, start) | '|' -> (Tor, start)
  | '[' -> (Tlbracket, start) | ']' -> (Trbracket, start)
  | '*' -> (Tstar, start) | '?' -> (Tmaybe, start) | '+' -> (Tplus, start)
  | '(' -> (Tlparen, start) | ')' -> (Trparen, start)
  | '^' -> (Tcaret, start) | '-' -> (Tdash, start)
  | c -> error_at start ("illegal character " ^ String.escaped (String.make 1 c))

(* After a quote, in rule main: the character literals *)
and char_literal start =
  match peek 0, peek 1, peek 2, peek 3, peek 4 with
  | Some '\\', Some c, Some '\'', _, _ when is_backslash_escape c ->
      pos := !pos + 3; Tchar (Char.code (char_for_backslash c))
  | Some '\\', Some c, Some d, Some u, Some '\''
    when is_digit c && is_digit d && is_digit u ->
      pos := !pos + 5;
      let v = 100 * digit c + 10 * digit d + digit u in
      if v > 255 then
        error_at start (Printf.sprintf "illegal escape sequence \\%c%c%c" c d u)
      else Tchar v
  | Some '\\', Some 'o', Some c, Some d, Some u
    when '0' <= c && c <= '3' && '0' <= d && d <= '7' && '0' <= u && u <= '7'
         && peek 5 = Some '\'' ->
      pos := !pos + 6; Tchar (64 * digit c + 8 * digit d + digit u)
  | Some '\\', Some 'x', Some d, Some u, Some '\'' when is_hex d && is_hex u ->
      pos := !pos + 5; Tchar (16 * hex_value d + hex_value u)
  | Some '\\', Some c, _, _, _ ->
      error_at start (Printf.sprintf "illegal escape sequence \\%c" c)
  | Some c, Some '\'', _, _, _ when c <> '\\' ->
      pos := !pos + 2; Tchar (Char.code c)
  | _ -> error_at start ("illegal character " ^ String.escaped "'")

let main lexbuf =
  start lexbuf;
  let tok, start_offset = token () in
  (* the positions of the token, for the parser's error messages *)
  lexbuf.Lexing.lex_start_p <- position start_offset;
  lexbuf.Lexing.lex_curr_p <- position !pos;
  tok
