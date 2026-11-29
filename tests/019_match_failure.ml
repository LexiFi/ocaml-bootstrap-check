let pr = function
  | Match_failure (f, l, c) -> print_string f; print_char ' '; print_int l; print_char ' '; print_int c; print_newline ()
  | _ -> print_endline "other"
let f (Some x) = x
let () = try f None with e -> pr e
let g a (Some x) = x
let () = try g 1 None with e -> pr e
let () = try ignore (let (Some x) = None and y = 1 in x) with e -> pr e
let () = try ignore (begin match 1 with 2 -> () end) with e -> pr e
let () = try ignore (((function 2 -> ())) 1) with e -> pr e
let () = try ignore ( (* c *) (match 1 with 2 -> ())) with e -> pr e
let () = try (let x = 1 in fun (Some y) -> y) None with e -> pr e
let () = try (fun x -> function 3 -> ()) 1 2 with e -> pr e
let () = try let (Some x) = None in x with e -> pr e
let h = function 1 -> ()
let () = try h 2 with e -> pr e
let () = try match 3 with 1 -> () with e -> pr e
