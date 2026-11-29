let pi n = print_int n; print_newline ()
let ps s = print_endline s
let sub ~x ~y = x - y
let () = pi (sub ~x:10 ~y:3); pi (sub ~y:3 ~x:10)
let x = 10 and y = 4
let () = pi (sub ~x ~y); pi (sub ~y ~x)
(* labels can be omitted in a total application *)
let () = pi (sub 10 3)
(* partial application, in any order *)
let sub_from_10 = sub ~x:10
let () = pi (sub_from_10 ~y:1)
let sub_3 = sub ~y:3
let () = pi (sub_3 ~x:20); pi (sub_3 20)
let mixed ~a b ~c d = a * 1000 + b * 100 + c * 10 + d
let () = pi (mixed ~a:1 2 ~c:3 4); pi (mixed 2 4 ~c:3 ~a:1); pi (mixed ~c:3 ~a:1 2 4)
let () = pi (mixed 1 2 3 4)
let m1 = mixed 2
let () = pi (m1 ~a:1 ~c:3 4)
let m2 = mixed ~c:3
let () = pi (m2 ~a:1 2 4); pi (m2 1 2 4)
(* optional arguments *)
let opt ?(a = 1) ?b c = a * 100 + (match b with None -> 0 | Some b -> b * 10) + c
let () = pi (opt 5); pi (opt ~a:2 5); pi (opt ~b:3 5); pi (opt ~b:3 ~a:2 5); pi (opt ?b:(Some 4) 5); pi (opt ?a:None 5)
let a = Some 7
let () = pi (opt ?a 1)
let opt_partial = opt ~b:9
let () = pi (opt_partial 1); pi (opt_partial ~a:3 1)
(* an optional parameter after the last positional one is not erased *)
let late x ?(y = 2) () = x + y
let () = pi (late 1 ()); pi (late 1 ~y:5 ())
let l1 = late 1
let () = pi (l1 ()); pi (l1 ~y:10 ())
(* defaults can use previous parameters *)
let range ?(start = 0) ?(stop = start + 10) () = stop - start
let () = pi (range ()); pi (range ~start:5 ()); pi (range ~stop:3 ())
(* labelled patterns *)
let swap ~pair:(a, b) = (b, a)
let () = let (a, b) = swap ~pair:(1, 2) in pi (a * 10 + b)
let with_type ~(n : int) ?(m : int = 3) () = n + m
let () = pi (with_type ~n:1 ()); pi (with_type ~m:1 ~n:1 ())
let opt_pat ?x:((Some _ | None) as y_opt) () = match y_opt with Some _ -> 1 | None -> 0
let () = pi (opt_pat ()) 
let fn_default ?f:(g = fun x -> x * 2) x = g x
let () = pi (fn_default 4); pi (fn_default ~f:(fun x -> x + 1) 4)
(* higher-order functions with labels *)
let apply_xy f = f ~x:1 ~y:2
let () = pi (apply_xy (fun ~x ~y -> x * 10 + y))
let () = pi (apply_xy sub)
let twice ~f x = f (f x)
let () = pi (twice ~f:(fun x -> x * 3) 1); pi (twice 1 ~f:(fun x -> x + 5))
(* functions returning labelled functions *)
let curried ~a = fun ~b -> a - b
let () = pi (curried ~a:5 ~b:3); pi (curried ~b:3 ~a:5)
let c1 = curried ~b:1
let () = pi (c1 ~a:10)
(* punning ~x in applications *)
let mk ~name ~age = name ^ ":" ^ string_of_int age
let () = let name = "bob" and age = 3 in ps (mk ~name ~age); ps (mk ~age ~name)
(* ?x punning *)
let call_opt ?x () = opt ?a:x 0
let () = pi (call_opt ()); pi (call_opt ~x:9 ())
(* function with labels and a unit *)
let greet ?(greeting = "hello") name = greeting ^ " " ^ name
let () = ps (greet "you"); ps (greet ~greeting:"hi" "you")
let fold ~f ~init l = let rec go acc = function [] -> acc | x :: t -> go (f acc x) t in go init l
let () = pi (fold ~f:( + ) ~init:0 [1; 2; 3]); pi (fold [1; 2; 3] ~init:10 ~f:( - ))
