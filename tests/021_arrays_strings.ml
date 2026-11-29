let pi n = print_int n; print_newline ()
let a = [| 1; 2; 3 |]
let () = pi (Array.length a); pi a.(0); pi a.(2)
let () = a.(1) <- 20; pi a.(1)
let sum a = let s = ref 0 in for i = 0 to Array.length a - 1 do s := !s + a.(i) done; !s
let () = pi (sum a)
let b = Array.make 5 0
let () = for i = 0 to 4 do b.(i) <- i * i done; pi (sum b)
let () = pi (Array.length [||])
let m = Array.make 3 [||]
let () = for i = 0 to 2 do m.(i) <- Array.make 3 i done; m.(1).(2) <- 7; pi (m.(1).(2) + m.(2).(0))
let () = try ignore a.(3) with Invalid_argument s -> print_endline s
let () = try a.(-1) <- 0 with Invalid_argument s -> print_endline s
let () = try ignore (Array.make (-1) 0) with Invalid_argument s -> print_endline s
let f = [| 1.5; 2.5 |]
let () = print_float (f.(0) +. f.(1)); print_newline ()
let () = match a with [| x; y; z |] -> pi (x + y + z) | _ -> pi 0
let () = match [||] with [||] -> print_endline "empty" | _ -> ()
let () = print_endline (if [| 1; 2 |] = [| 1; 2 |] && [| 1 |] < [| 2 |] && [| 3 |] < [| 1; 2 |] then "compare ok" else "?")
let s = "hello"
let () = pi (String.length s); print_char s.[1]; print_newline ()
let () = try ignore s.[5] with Invalid_argument msg -> print_endline msg
let bs = Bytes.create 3
let () = Bytes.set bs 0 'a'; Bytes.set bs 1 'b'; Bytes.set bs 2 'c'; print_endline (Bytes.to_string bs)
let bs2 = Bytes.of_string "xyz"
let () = Bytes.set bs2 1 'Y'; print_endline (Bytes.to_string bs2); print_char (Bytes.get bs2 1); print_newline ()
let () = print_endline (Bytes.to_string (Bytes.make 4 '-'))
let () = pi (Bytes.length bs)
let count_char c s = let n = ref 0 in for i = 0 to String.length s - 1 do if s.[i] = c then incr n done; !n
let () = pi (count_char 'l' "hello world")
