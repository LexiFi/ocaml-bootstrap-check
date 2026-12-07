(* Constants are the same value each time they are evaluated (as ocamlc
   compiles them); other blocks are allocated each time *)
type r = { a : int; b : string }
type m = { mutable c : int }
type v = A of int * string | B of { x : int } | C of { mutable y : int }
exception E of int

let same f = f () == f ()
let () =
  let x = 1 in
  Printf.printf "%b %b %b %b %b %b %b\n"
    (same (fun () -> (1, "a")))
    (same (fun () -> Some 1))
    (same (fun () -> [1; 2; 3]))
    (same (fun () -> `A (1, 2.5)))
    (same (fun () -> { a = 1; b = "b" }))
    (same (fun () -> A (1, "x")))
    (same (fun () -> B { x = 1 }));
  Printf.printf "%b %b %b %b %b %b\n"
    (same (fun () -> (x, 1)))
    (same (fun () -> { c = 1 }))
    (same (fun () -> C { y = 1 }))
    (same (fun () -> E 1)) (* (unlike ocamlc, which allocates exceptions:
                              constructors are by name, exceptions too) *)
    (same (fun () -> [| 1; 2 |]))
    (same (fun () -> Some (x, 1)));
  Printf.printf "%b %b\n" (same (fun () -> __LOC__)) (same (fun () -> __POS__))

(* ~l:e for an optional parameter ?l is Some e, a constant if e is *)
let get ?(name = "") () = ignore name
let opt ?name () = name
let () =
  get ~name:"x" ();
  let y = "y" in
  Printf.printf "%b %b %b\n"
    (same (fun () -> opt ~name:"_" ()))
    (same (fun () -> opt ~name:y ()))
    (same (fun () -> opt ?name:(Some "z") ()))
