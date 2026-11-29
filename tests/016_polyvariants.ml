let show = function
  | `Red -> "red"
  | `Green -> "green"
  | `Rgb (r, g, b) -> string_of_int (r + g + b)
  | `Other s -> s
let () = print_endline (show `Red ^ " " ^ show `Green ^ " " ^ show (`Rgb (1, 2, 3)) ^ " " ^ show (`Other "x"))
let f x = match x with `A | `B -> 1 | `C n -> n
let () = print_int (f `A + f `B + f (`C 10)); print_newline ()
let l = [`Foo; `Bar 1; `Foo]
let () = print_int (match l with [`Foo; `Bar n; `Foo] -> n | _ -> 0); print_newline ()
let () = print_endline (if `Abc = `Abc && `Abc <> `Abd then "eq" else "neq")
type t = [ `X | `Y of int ]
let g : t -> int = function `X -> 0 | `Y n -> n
let () = print_int (g (`Y 4)); print_newline ()
