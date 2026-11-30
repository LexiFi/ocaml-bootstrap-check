(* Type-directed disambiguation cases that name-based lookup handles. *)
let pi n = print_int n; print_newline ()
module M = struct
  type t = A | B of int | C
  type r = { a : int; b : string; c : int list }
end
(* constructors and fields out of scope (warning 40) *)
let f (x : M.t) = match x with A -> 0 | B n -> n | C -> 2
let () = pi (f (M.B 5)); pi (f M.C)
let g (r : M.r) = r.a + (match r.c with [x] -> x | _ -> 0)
let () = pi (g { M.a = 1; b = "x"; c = [2] })
let h ({ a; b; _ } : M.r) = a + String.length b
let () = pi (h { M.a = 3; b = "four"; c = [] })
(* record types sharing field names: the type with exactly these fields *)
type p2 = { x : int; y : int }
type p3 = { x : int; y : int; z : int }
let a = { x = 1; y = 2 }
let b = { x = 1; y = 2; z = 3 }
let () = pi (a.y + b.z)
let () = match ({ x = 5; y = 6 } : p2) with { x; y } -> pi (x * y)
let () = match b with { z; _ } -> pi z
