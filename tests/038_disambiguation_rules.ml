(* Type-directed disambiguation without annotations *)

(* An exception does not hide the constructor of the expected variant
   type (here given by the other cases of the match) *)
exception Error of string
let get (r : _ result) = match r with Error _ -> 0 | Ok n -> n

(* A constructor written with two arguments is not the one in scope
   with three *)
type p = Unit | Named of string * int
type q = Unit | Named of string * int * int      (* in scope *)
let name (x : p) = match x with Unit -> "unit" | Named (s, _) -> s

let () =
  Printf.printf "%d %d\n" (get (Ok 3)) (get (Error "e" : _ result));
  print_endline (name (Named ("n", 1) : p));
  (try raise (Error "exn") with Error s -> print_endline s)

(* Constructors at the same position of tuple patterns are siblings *)
let both (a : (int, string) result) (b : (int, string) result) =
  match a, b with
  | Error "x", Error _ -> "both x"
  | Error _, Error _ -> "both"
  | Ok _, Error _ | Error _, Ok _ -> "one"
  | Ok _, Ok _ -> "none"

(* Siblings that are only the name itself say nothing: the exception *)
let printer = function Error s -> Some s | _ -> None

let () =
  print_endline (both (Error "x" : _ result) (Error "y" : _ result));
  print_endline (both (Ok 1 : _ result) (Error "y" : _ result));
  print_endline (match printer (Error "e") with Some s -> s | None -> "-")
