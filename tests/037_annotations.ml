(* Type annotations disambiguate constructors (as the type checker does
   with the expected type) *)
type a = Error of int | Other
type 'a r = Ok of 'a | Error of string
type u = Positive | Exported
type v = Projection | Mutation | Exported     (* the one in scope *)

let f (x : _ r) = match x with (Error _ : _ r) -> "r" | Ok _ -> "ok"
let g c : u = if c then Exported else Positive
let h (x : u) = match x with Positive -> 0 | (Exported : u) -> 1
let k c = let usage : u = if c then Exported else Positive in usage

let () =
  print_endline (f (Error "e" : int r));
  print_endline (f (Ok 1));
  Printf.printf "%d %d %d\n" (h (g true)) (h (g false)) (h (k true));
  let w : u = Exported in
  Printf.printf "%d\n" (h w)
