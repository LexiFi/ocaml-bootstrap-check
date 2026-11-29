let p n = print_int n; print_newline ()
let pair = (1, 2)
let () = p (fst pair); p (snd pair)
let (a, b) = pair
let () = p (a + b)
let x, y, z = 1, 2, 3
let () = p (x * 100 + y * 10 + z)
let swap (a, b) = (b, a)
let () = let (a, b) = swap (1, 2) in p a; p b
let add3 (a, b, c) = a + b + c
let () = p (add3 (1, 2, 3))
let nested = ((1, 2), (3, (4, 5)))
let ((a, _), (_, (_, e))) = nested
let () = p (a + e)
let f = fun (a, b) (c, d) -> a * b + c * d
let () = p (f (1, 2) (3, 4))
let t = 1, "two", 3.0
let () = let (_, s, f) = t in print_string s; print_float f; print_newline ()
let () = let a, b = 10, 20 in p (a - b)
