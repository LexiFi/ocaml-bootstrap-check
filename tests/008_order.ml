(* Evaluation order, as in ocamlc: arguments right to left, then the
   function; let ... and ... left to right. *)
let p s = print_string s
let () = (p "f"; fun _ _ -> ()) (p "a") (p "b"); p "\n"
let () = ignore ((p "a"; 1) + (p "b"; 2)); p "\n"
let x = (p "a"; 1) and y = (p "b"; 2);; p "\n"
let () = let x = (p "a"; 1) and y = (p "b"; 2) in ignore (x + y); p "\n"
let () = (p "f"; fun _ -> fun _ -> ()) (p "a") (p "b"); p "\n"
let () = ignore ((p "a"; 1) = (p "b"; 2)); p "\n"
let f a = p "f"; fun b -> ()
let () = f (p "a") (p "b"); p "\n"
let _ = (p "a", p "b", p "c"); p "\n"
let _ = [p "a"; p "b"; p "c"]; p "\n"
let _ = p "a" :: p "b" :: []; p "\n"
let _ = Some (p "a", p "b"); p "\n"
let _ = match p "a"; 1 with 1 when (p "b"; false) -> p "c" | _ -> p "d"; p "\n"
(* records: the fields right to left in the source (ocamlc: in the reverse
   order of the declaration; the order is unspecified) *)
type r = { a : int; b : int; c : int }
let _ = { a = (p "a"; 1); b = (p "b"; 2); c = (p "c"; 3) }; p "\n"
let _ = { c = (p "c"; 3); a = (p "a"; 1); b = (p "b"; 2) }; p "\n"
let r = { a = 1; b = 2; c = 3 }
let _ = { (p "r"; r) with c = (p "c"; 2); a = (p "a"; 0) }; p "\n"
type v = A of int * int | B of { x : int; y : int }
let _ = A ((p "1"; 1), (p "2"; 2)); p "\n"
let _ = B { y = (p "y"; 1); x = (p "x"; 2) }; p "\n"
let _ = `Foo ((p "1"; 1), (p "2"; 2)); p "\n"
let () = for i = (p "a"; 1) to (p "b"; 2) do () done; p "\n"
type m = { mutable f : int }
let r = { f = 0 }
let () = (p "r"; r).f <- (p "v"; 1); p "\n"
let a = [| 1; 2 |]
let () = (p "a"; a).((p "i"; 0)) <- (p "v"; 1); p "\n"
let () = ignore ((p "a"; a).((p "i"; 0))); p "\n"
let x = ref 0
let () = (p "r"; x) := (p "v"; 1); p "\n"
let _ = [| p "a"; p "b"; p "c" |]; p "\n"
let nl () = print_newline ()
(* labelled arguments: right to left in the source, then the function
   (ocamlc: in the order of the parameters; the order is unspecified) *)
let f ~x ~y = x + y
let _ = f ~y:(p "y"; 1) ~x:(p "x"; 2); nl ()
let _ = f ~x:(p "x"; 2) ~y:(p "y"; 1); nl ()
let g ~x ~y z = x + y + z
let _ = g (p "z"; 3) ~y:(p "y"; 1) ~x:(p "x"; 2); nl ()
let _ = g ~y:(p "y"; 1) (p "z"; 3) ~x:(p "x"; 2); nl ()
let h1 = g ~y:(p "y"; 1) (p "z"; 3);; nl ()
let _ = h1 ~x:(p "x"; 2); nl ()
let k = fun ~x -> p "K"; fun ~y -> x + y
let _ = k ~y:(p "y"; 1) ~x:(p "x"; 2); nl ()
let o ?(a = (p "d"; 1)) b = p "B"; a + b
let _ = o (p "b"; 1); nl ()
let _ = o ~a:(p "a"; 1) (p "b"; 1); nl ()
let o2 ?a b c = 0
let _ = o2 (p "b"; 1) (p "c"; 2); nl ()
let pos ~x y = x - y
let _ = pos (p "1"; 10) (p "2"; 1); nl ()
