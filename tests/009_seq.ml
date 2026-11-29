let () = print_string "a"; print_string "b"; print_newline ()
let () = begin print_string "c"; print_string "d" end; print_newline ()
let () = (print_string "e"; print_string "f";); print_newline ()
let () = begin end
let f () = print_string "g"; print_string "h"; print_newline ()
let () = f ()
let () = let x = 1 in print_int x; print_int x; print_newline ()
let () = if true then print_string "i"; print_string "j"; print_newline ()
let () = if false then print_string "k" else print_string "l"; print_string "m"; print_newline ()
;;
print_string "toplevel expression\n";;
print_string "another\n"
let () = print_endline "end"
