(* Evaluation order: tuples, applications and constructors right to left,
   as ocamlc; a tuple that is matched too (ocamlc: left to right without
   exception cases; the order is unspecified) *)
let p s = print_string s; s
let () =
  let (a, b) = (p "1", p "2") in print_endline (" let-tuple " ^ a ^ b);
  let (a, b, c) = (p "1", p "2", p "3") in print_endline (" let-tuple3 " ^ a ^ b ^ c);
  (match (p "1", p "2") with (a, b) -> print_endline (" match-tuple " ^ a ^ b));
  let f (a, b) = a ^ b in print_endline (" fun-tuple " ^ f (p "1", p "2"));
  let g = function (a, b) -> a ^ b in print_endline (" function-tuple " ^ g (p "1", p "2"));
  let x = p "1" and y = p "2" in print_endline (" let-and " ^ x ^ y);
  let r = ref "" in r := p "1" ^ p "2"; print_endline (" assign " ^ !r);
  (match p "1", p "2" with ("1", b) -> print_endline (" match-const " ^ b) | _ -> ())
let () =
  (match (p "1", p "2", p "3") with
   | (a, b, c) -> print_endline (" match3 " ^ a ^ b ^ c)
   | exception Not_found -> ());
  (match p "1", (p "2", p "3") with
   | a, (b, c) -> print_endline (" nested " ^ a ^ b ^ c));
  let f = function (a, b) -> a ^ b in
  print_endline (" " ^ (match (p "1", p "2") with x -> f x));
  (try (match (p "1", p "2") with ("x", _) -> () | _ -> raise Exit) with Exit -> print_endline " exit")
