let p n = print_int n; print_newline ()
let add x y = x + y
let () = p (add 1 2)
let incr = add 1
let () = p (incr 41)
let twice f x = f (f x)
let () = p (twice incr 0)
let () = p (twice (twice (add 3)) 0)
let compose f g = fun x -> f (g x)
let () = p (compose incr (add 10) 0)
let k = fun x -> fun y -> x
let () = p (k 1 2)
let f = fun x y z -> x * 100 + y * 10 + z
let g = f 1
let h = g 2
let () = p (h 3); p (g 4 5); p (f 6 7 8)
let curried x = fun y -> fun z -> x + y + z
let () = p (curried 1 2 3)
let apply f = f
let () = p (apply add 3 4)
let (+++) a b = a * 10 + b
let () = p (1 +++ 2 +++ 3)
let () = p (( + ) 1 2); p (( * ) 3 4); p (( - ) 10 1)
let x = 1
let f () = x
let x = 2
let () = p (f ()); p x
let () = (fun () -> print_string "unit fun\n") ()
let _ = p 7
let () = ignore (add 1 2)
let () = let y = 5 in let z = y * 2 in p (y + z)
let () = p (let a = 1 and b = 2 in a + b)
let a = 10
let () = p (let a = 1 and b = a in b)
