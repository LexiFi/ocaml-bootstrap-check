(* Regressions found by a review of the interpreter. *)

(* __LOC__ in parentheses: the location of the parentheses *)
let () = print_endline __LOC__
let () = print_endline (__LOC__)
let () = print_endline (begin __LOC__ end)

(* Floats out of the range of the integer type, nan, infinity: as on
   x86-64 (the smallest integer of the type, before int's 63 bits) *)
let () =
  List.iter (fun x ->
      Printf.printf "%d %ld %Ld %nd\n" (int_of_float x) (Int32.of_float x)
        (Int64.of_float x) (Nativeint.of_float x))
    [3.7; -3.7; 3e9; 5e18; 1e19; -1e19; nan; infinity; neg_infinity]

(* Hexadecimal float literals too large for a double: infinity *)
let () = Printf.printf "%f %f\n" 0x1p1024 (-0x1p1024)

(* A long chain of && and ||: compiled in linear time *)
let f x =
  x <> 0 && x <> 1 && x <> 2 && x <> 3 && x <> 4 && x <> 5 && x <> 6
  && x <> 7 && x <> 8 && x <> 9 && x <> 10 && x <> 11 && x <> 12
  && x <> 13 && x <> 14 && x <> 15 && x <> 16 && x <> 17 && x <> 18
  && x <> 19 && x <> 20 && x <> 21 && x <> 22 && x <> 23 && x <> 24
  || x = 99
let () = Printf.printf "%b %b %b\n" (f 100) (f 3) (f 99)
