(* Scoping of local variables (compiled to slots of frames) *)

(* closures created in loops see the variables of their iteration *)
let () =
  let fs = ref [] in
  for i = 1 to 3 do
    let j = i * 10 in
    fs := (fun () -> i + j) :: !fs
  done;
  List.iter (fun f -> print_int (f ()); print_char ' ') !fs;
  let k = ref 0 and gs = ref [] in
  while !k < 3 do
    let v = !k in
    gs := (fun () -> v) :: !gs;
    incr k
  done;
  List.iter (fun g -> print_int (g ()); print_char ' ') !gs;
  print_newline ()

(* let open hides the local variables bound before it *)
module M = struct let x = "M.x" let y = "M.y" end
let () =
  let x = "local x" and z = "local z" in
  let open M in
  print_endline (String.concat ", " [x; y; z]);
  let x = "inner x" in
  print_endline M.(x ^ " " ^ y)

(* local modules see the local variables *)
let () =
  let base = 100 in
  let module N = struct let v = base + 1 let f n = n + base end in
  Printf.printf "%d %d\n" N.v (N.f 5);
  let module S = Set.Make (struct type t = int let compare a b = compare (a mod base) (b mod base) end) in
  print_int (S.cardinal (S.of_list [1; 101; 2])); print_newline ()

(* first-class modules *)
module type SHOW = sig val show : int -> string end
let show (module X : SHOW) n = X.show n
let () =
  let prefix = "#" in
  let m = (module struct let show n = prefix ^ string_of_int n end : SHOW) in
  print_endline (show m 7);
  (match m with (module Y) -> print_endline (Y.show 8));
  let (module Z) = m in print_endline (Z.show 9)

(* deep nesting, or-patterns, let rec values, local exceptions *)
let () =
  let a = 1 in
  let f b = let g c = let h d = a + b + c + d in h in g in
  print_int (f 2 3 4); print_newline ();
  let classify = function
    | (`A n | `B n) when n > 0 -> "pos " ^ string_of_int n
    | `A n | `B n -> "other " ^ string_of_int n in
  print_endline (classify (`B 3) ^ ", " ^ classify (`A (-1)));
  let rec ones = 1 :: twos and twos = 2 :: ones in
  print_int (List.nth ones 3 + List.nth twos 2); print_newline ();
  let exception Found of int in
  (try List.iter (fun x -> if x > 2 then raise (Found x)) [1; 2; 3; 4]
   with Found x -> Printf.printf "found %d\n" x);
  let opt ?(d = a + 10) () = d in
  Printf.printf "%d %d\n" (opt ()) (opt ~d:5 ())
