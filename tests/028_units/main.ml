let () = print_endline "init Main"
let pi n = print_int n; print_newline ()
let secret = "main secret"
let () = pi (Util.double 21)
let () = pi Shapes.first_id; pi (Util.next ())
let () = pi (Shapes.area (Shapes.Circle 2) + Shapes.area (Shapes.Square 3))
let () = match Shapes.check (Shapes.Square 1) with Shapes.Square n -> pi n | _ -> ()
let () = try ignore (Shapes.check (Shapes.Circle (-1))) with Shapes.Bad s -> print_endline s
open Util
let () = print_endline secret            (* Util.secret is hidden by util.mli *)
module D = Shapes.Make (Show_int)
let () = print_endline (D.describe 42)
let () = print_endline (Show_int.show 7)
open Shapes
let () = pi (area (Circle 1))
