let pb b = print_string (if b then "true" else "false"); print_newline ()
let () = pb true; pb false; pb (not true)
let () = pb (1 < 2); pb (1 > 2); pb (2 <= 2); pb (3 >= 4); pb (1 = 1); pb (1 <> 1)
let () = pb ("abc" < "abd"); pb ("abc" = "abc"); pb ("ab" < "abc"); pb ("b" > "abc")
let () = pb (1.5 < 2.); pb (0. = -0.)
let nan = 0. /. 0.
let () = pb (nan = nan); pb (nan <> nan); pb (nan < 1.); pb (nan > 1.)
let () = print_int (compare nan nan); print_int (compare nan 1.); print_int (compare 1. nan); print_newline ()
let () = print_int (compare 1 2); print_int (compare "b" "a"); print_int (compare 3 3); print_newline ()
let () = pb (true && false); pb (true || false); pb (false || false)
let loud s b = print_string s; b
let () = pb (loud "a" false && loud "b" true)
let () = pb (loud "a" true || loud "b" true)
let () = pb (loud "a" true && loud "b" true)
let () = pb (1 == 1); pb (1 != 2)
let () = if 1 < 2 then print_string "then\n" else print_string "else\n"
let () = if 1 > 2 then print_string "no\n"
let () = print_int (if true then 1 else 2 + 10); print_newline ()
let () = print_int (1 + if false then 1 else 2 + 10); print_newline ()
let () = pb (true = true); pb (false < true)
