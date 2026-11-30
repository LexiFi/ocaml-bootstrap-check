let pi n = print_int n; print_newline ()
let ps s = print_endline s
(* binding operators *)
let ( let* ) o f = match o with None -> None | Some x -> f x
let ( and* ) a b = match a, b with Some x, Some y -> Some (x, y) | _ -> None
let ( let+ ) o f = Option.map f o
let r = let* x = Some 1 in let* y = Some 2 in Some (x + y)
let () = pi (Option.get r)
let r2 = let* x = Some 1 and* y = Some 10 and* z = Some 100 in Some (x + y + z)
let () = pi (Option.get r2)
let r3 = let+ x = Some 4 in x * 2
let () = pi (Option.get r3)
let r4 = let* (a, b) = Some (1, 2) in Some (a - b)
let () = pi (Option.get r4)
let r5 = let x = Some 5 in let* x in Some (x + 1)
let () = pi (Option.get r5)
let p s = print_string s
let _ = let* _ = (p "a"; Some 1) and* _ = (p "b"; Some 2) in (p "c"; None)
let () = print_newline ()
(* labelled tuples *)
let lt = (~x:1, ~y:"two")
let () = let (~x, ~y) = lt in pi x; ps y
let f (~a, b) = a - b
let () = pi (f (~a:10, 3))
let a = 5
let () = let (~a:a', ~(b : int)) = (~a, ~b:6) in pi (a' * b)
(* constructor arguments that are constructor applications *)
type either = Left of int | Right of int * int
let g = function Some Left n -> n | Some Right (a, b) -> a + b | None -> 0
let () = pi (g (Some (Left 1))); pi (g (Some (Right (2, 3)))); pi (g None)
let h = function Some Some x :: _ -> x | _ -> -1
let () = pi (h [Some (Some 7)])
(* p as x :: rest *)
let first_two = function (Some _ as x) :: rest -> (x, List.length rest) | _ -> (None, 0)
let () = let (x, n) = first_two [Some 1; None; None] in pi (Option.get x); pi n
let k = function (1 as a), b | b, (1 as a) -> a + b | _ -> 0
let () = pi (k (5, 1))
(* local opens in patterns *)
module M = struct type r = { u : int; v : int } type t = A | B of int end
let lo M.{ u; v } = u * v
let () = pi (lo { M.u = 3; v = 4 })
let lo2 = function M.(B n) -> n | M.(A) -> 0
let () = pi (lo2 (M.B 8))
(* defining indexing operators *)
let ( .%() ) s i = String.get s (i mod String.length s)
let ( .%[]<- ) a i v = a.(i mod Array.length a) <- v
let () = print_char "abc".%(4); print_newline ()
let arr = [| 0; 0 |]
let () = arr.%[3] <- 9; pi arr.(1)
(* #t patterns *)
type base = [ `A | `B of int ]
type ext = [ base | `C ]
let classify = function #base as b -> (match b with `A -> "A" | `B n -> "B" ^ string_of_int n) | `C -> "C"
let () = ps (classify `A); ps (classify (`B 2)); ps (classify `C)
module N = struct type v = [ `X | `Y ] end
type alias = N.v
let is_v = function #N.v -> true | _ -> false
let is_alias = function #alias -> true | _ -> false
let () = ps (string_of_bool (is_v `X)); ps (string_of_bool (is_v `Z)); ps (string_of_bool (is_alias `Y))
(* prefix operators bind tighter than field access and indexing *)
type t = { fld : int }
let q = ref { fld = 7 }
let ra = ref [| 10; 20 |]
let () = pi !q.fld; pi !ra.(1); !ra.(0) <- 5; pi (!ra).(0)
