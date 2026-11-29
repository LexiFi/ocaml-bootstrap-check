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
