let p s = print_string s; print_newline ()
let l = lazy (print_string "forced "; 42)
let () = print_int (Lazy.force l); print_int (Lazy.force l); print_newline ()
let c = lazy 1
let () = print_int (Lazy.force c); print_newline ()
let f = lazy (fun x -> x + 1)
let () = print_int ((Lazy.force f) 1); print_newline ()
let x = 5
let lx = lazy x
let () = print_int (Lazy.force lx); print_newline ()
let n = ref 0
let failing = lazy (incr n; failwith "fail")
let () = try ignore (Lazy.force failing) with Failure s -> p s
let () = try ignore (Lazy.force failing) with Failure s -> p (s ^ " again"); print_int !n; print_newline ()
let rec self = lazy (Lazy.force self + 1)
let () = try ignore (Lazy.force self) with Lazy.Undefined -> p "undefined"
let () = match lazy (p "matched"; 3) with lazy 3 -> p "three" | _ -> p "other"
let lazies = [lazy 1; lazy (1 + 1)]
let rec sum = function [] -> 0 | lazy n :: t -> n + sum t
let () = print_int (sum lazies); print_newline ()
let pr = function Assert_failure (f, l, c) -> print_string f; print_char ' '; print_int l; print_char ' '; print_int c; print_newline () | _ -> ()
let () = assert true; assert (1 = 1); p "asserts ok"
let () = try assert (1 = 2) with e -> pr e
let () = try (assert false) with e -> pr e
let () = try ignore (  assert (1 > 2)  ) with e -> pr e
let () = try let x = 1 in assert (x = 2) with e -> pr e
