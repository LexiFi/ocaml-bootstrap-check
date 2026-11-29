let () = print_string "hello, world"
let () = print_newline ()
let () = print_int 42; print_char ' '; print_int (-7); print_newline ()
let () = print_endline "line"
let () = print_string "tab\there \"quoted\" \\ \065\o102\x43 \u{e9}\n"
let () = print_string {|raw \n {foo}|}; print_newline ()
let () = print_string {x|a|}b|x}; print_newline ()
let () = print_char 'a'; print_char '\n'
let () = print_string "multi\
          line\n"
