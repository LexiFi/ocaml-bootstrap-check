type point = { x : int; y : int }
let p = { x = 1; y = 2 }
let () = print_int p.x; print_int p.y; print_newline ()
let q = { p with y = 10 }
let () = print_int q.x; print_int q.y; print_int p.y; print_newline ()
let { x; y = yy } = q
let () = print_int (x + yy); print_newline ()
let abs_like n = if n < 0 then -n else n
let norm1 { x; y } = abs_like x + abs_like y
let () = print_int (norm1 { x = -3; y = 4 }); print_newline ()
let () = match p with { x = 1; _ } -> print_endline "x is 1" | _ -> print_endline "other"
let () = match p with { y = 3; _ } -> print_endline "y is 3" | { x; _ } -> print_int x; print_newline ()
type person = { name : string; age : int; friends : person list }
let alice = { name = "Alice"; age = 30; friends = [] }
let bob = { name = "Bob"; age = 25; friends = [alice] }
let () = match bob.friends with [f] -> print_endline (bob.name ^ " knows " ^ f.name) | _ -> ()
let () = print_endline (if { x = 1; y = 2 } = p then "equal" else "different")
let () = print_endline (if { x = 1; y = 3 } > p then "greater" else "smaller")
let older p = { p with age = p.age + 1 }
let () = print_int (older (older alice)).age; print_newline ()
let x = 5
let r = { x; y = x * 2 }
let () = print_int (r.x + r.y); print_newline ()
type 'a box = { contents : 'a; label : string }
let b = { label = "int"; contents = 42 }
let () = print_endline (b.label ^ ":" ^ string_of_int b.contents)
let get_contents { contents = c; _ } = c
let () = print_int (get_contents b); print_newline ()
type nested = { inner : point; tag : string }
let n = { inner = { x = 7; y = 8 }; tag = "n" }
let () = print_int n.inner.x; print_int (n.inner).y; print_newline ()
let f r = r.inner.y + 1
let () = print_int (f n); print_newline ()
