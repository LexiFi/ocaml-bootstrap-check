let pi n = print_int n; print_newline ()
let ps s = print_endline s
module M = struct
  let x = 1
  let f y = x + y
  type t = A | B of int
  type r = { a : int; mutable b : string }
  exception E of int
  module N = struct
    let x = 10
    let g () = x + f 0          (* f from the enclosing structure *)
    type t = C
  end
  let ( +++ ) a b = a * 10 + b
end
let () = pi M.x; pi (M.f 1); pi M.N.x; pi (M.N.g ())
let () = match M.B 3 with M.A -> ps "A" | M.B n -> pi n
let () = match M.N.C with M.N.C -> ps "C"
let r = { M.a = 1; b = "b" }
let () = pi r.M.a; ps r.M.b; r.M.b <- "c"; ps r.b
let () = match r with { M.a = n; _ } -> pi n
let () = try raise (M.E 5) with M.E n -> pi n
let () = pi (M.( +++ ) 1 2); pi M.(1 +++ 2 +++ 3)
(* local opens *)
let () = pi M.(x + N.x); pi M.N.(x + 1)
let () = let open M in pi (f x); match B 1 with B n -> pi n | A -> ()
let () = let open! M.N in pi x
let l = M.[x; x + 1]
let () = pi (match l with [a; b] -> a + b | _ -> 0)
let () = let r = M.{ a = 5; b = "x" } in pi r.a
let () = pi (Array.length M.[| x; x |])
(* open and include *)
module P = struct
  open M
  let y = x + 1           (* uses M.x *)
end
let () = pi P.y
let x = 100
module Q = struct
  include M
  let z = x + 1           (* M.x, through include *)
end
let () = pi Q.z; pi Q.x; pi (Q.f 2); pi Q.N.x
let () = match Q.B 7 with Q.B n -> pi n | _ -> ()
(* open in a structure does not export *)
module R = struct
  open M
  let w = f 1
end
let () = pi R.w
let () = pi x                   (* still 100 *)
open M
let () = pi x                   (* now M.x *)
let () = match A with A -> ps "A from open" | _ -> ()
(* module aliases *)
module MN = M.N
let () = pi MN.x
module Alias = M
let () = pi Alias.N.x; pi (Alias.f 5)
(* let module *)
let () =
  let module L = struct let v = 42 let double x = 2 * x end in
  pi (L.double L.v)
let k = let module K = struct exception X end in (try raise K.X with K.X -> 1)
let () = pi k
(* shadowing between modules *)
module S1 = struct let v = "s1" end
module S2 = struct let v = "s2" end
let () = let open S1 in let open S2 in ps v
let () = ps S1.(v ^ S2.v)
(* nested modules redefining names *)
module Outer = struct
  let v = 1
  module Inner = struct let v = v + 1 end
  let v = Inner.v + 1
end
let () = pi Outer.v; pi Outer.Inner.v
(* include struct and open struct *)
include struct let included = 7 end
let () = pi included
open struct let hidden = 8 end
let () = pi hidden
(* structures with types and exceptions used from outside *)
module Stack = struct
  type 'a t = { mutable items : 'a list }
  exception Empty
  let create () = { items = [] }
  let push s x = s.items <- x :: s.items
  let pop s = match s.items with [] -> raise Empty | x :: t -> s.items <- t; x
end
let () =
  let s = Stack.create () in
  Stack.push s 1; Stack.push s 2;
  pi (Stack.pop s); pi (Stack.pop s);
  try ignore (Stack.pop s) with Stack.Empty -> ps "empty"
