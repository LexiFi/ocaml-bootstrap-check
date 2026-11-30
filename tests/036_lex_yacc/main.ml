let input = "1 + 2 * 3\n(1 + 2) * 3\n-4 + 0x10\nlet x = 6\nx * 7\n1 + * 2\n10 / 3 - 1\n"
let () =
  let lexbuf = Lexing.from_string input in
  let rec loop () =
    match Calc_parser.main Calc_lexer.token lexbuf with
    | Some n -> Printf.printf "%d (line ends at %d)\n" n lexbuf.Lexing.lex_curr_p.Lexing.pos_cnum; loop ()
    | None -> print_endline "done"
  in
  loop ()
