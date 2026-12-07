let pi n = print_int n; print_newline ()
(* Hashtbl.hash must be exactly the runtime's (but on constructors and
   records: see the end) *)
type r = { a : int; b : string }
type v = A | B of int | C of string * float
exception E of int
let () = List.iter pi [
  Hashtbl.hash 0; Hashtbl.hash 1; Hashtbl.hash (-1); Hashtbl.hash max_int; Hashtbl.hash min_int;
  Hashtbl.hash 'a'; Hashtbl.hash true; Hashtbl.hash ();
  Hashtbl.hash ""; Hashtbl.hash "a"; Hashtbl.hash "abcd"; Hashtbl.hash "hello world";
  Hashtbl.hash 1.5; Hashtbl.hash 0.; Hashtbl.hash (-0.); Hashtbl.hash nan; Hashtbl.hash infinity;
  Hashtbl.hash (1, 2); Hashtbl.hash [1; 2; 3]; Hashtbl.hash (Some "x"); Hashtbl.hash [| 1.; 2. |];
  Hashtbl.hash 1l; Hashtbl.hash (-1L); Hashtbl.hash 123456789012345L; Hashtbl.hash 5n;
  Hashtbl.hash `Poly; Hashtbl.hash (`Poly 1); Hashtbl.hash (lazy 1);
  Hashtbl.hash (List.init 100 Fun.id); Hashtbl.hash (Array.init 300 Fun.id);
  Hashtbl.seeded_hash 42 "seeded"; Hashtbl.hash_param 2 10 [1; 2; 3; 4];
  String.hash "str"; Int.hash 7;
]
(* iteration order follows the hashes *)
let h = Hashtbl.create 16
let () = List.iter (fun k -> Hashtbl.replace h k (String.length k)) ["one"; "two"; "three"; "four"; "five"; "six"; "seven"]
let () = Hashtbl.iter (fun k v -> Printf.printf "%s=%d " k v) h; print_newline ()
let () = Hashtbl.add h "two" 20; Printf.printf "%d %d %d\n" (Hashtbl.find h "two") (List.length (Hashtbl.find_all h "two")) (Hashtbl.length h)
let () = Hashtbl.remove h "two"; Printf.printf "%d %b\n" (Hashtbl.find h "two") (Hashtbl.mem h "eight")
let h2 = Hashtbl.create 1
let () = for i = 1 to 1000 do Hashtbl.add h2 (i * 7919) i done
let () = Printf.printf "%d %d\n" (Hashtbl.length h2) (Hashtbl.fold (fun k v acc -> if acc < 5 then (Printf.printf "%d:%d " k v; acc + 1) else acc) h2 0); print_newline ()
module SH = Hashtbl.Make (struct type t = string let equal = ( = ) let hash = Hashtbl.hash end)
let sh = SH.create 8
let () = SH.add sh "x" 1; SH.add sh "y" 2; SH.iter (fun k v -> Printf.printf "%s%d " k v) sh; print_newline ()
(* constructors (exceptions included) and records are represented by their
   names (see interpreter/README.md): their hashes are those of that
   representation, not OCaml's *)
let () = List.iter pi [
  Hashtbl.hash { a = 1; b = "b" }; Hashtbl.hash A; Hashtbl.hash (B 3); Hashtbl.hash (C ("c", 2.));
  Hashtbl.hash Not_found; Hashtbl.hash (E 3);
]
