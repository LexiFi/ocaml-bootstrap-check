let pi n = print_int n; print_newline ()
let ps s = print_endline s
module type ORDERED = sig type t val compare : t -> t -> int end
module MakeSet (O : ORDERED) = struct
  type elt = O.t
  type t = elt list
  let empty = []
  let rec add x = function
    | [] -> [x]
    | y :: rest as l -> let c = O.compare x y in if c = 0 then l else if c < 0 then x :: l else y :: add x rest
  let rec mem x = function [] -> false | y :: rest -> O.compare x y = 0 || mem x rest
  let rec elements = function [] -> [] | x :: t -> x :: elements t
end
module IntSet = MakeSet (struct type t = int let compare = compare end)
module RevSet = MakeSet (struct type t = int let compare a b = compare b a end)
let rec print = function [] -> print_newline () | x :: t -> print_int x; print_char ' '; print t
let rec fold f acc = function [] -> acc | x :: t -> fold f (f acc x) t
let () = print (IntSet.elements (fold (fun s x -> IntSet.add x s) IntSet.empty [3; 1; 2; 3]))
let () = print (RevSet.elements (fold (fun s x -> RevSet.add x s) RevSet.empty [3; 1; 2; 3]))
let () = ps (if IntSet.mem 2 (IntSet.add 2 IntSet.empty) then "mem" else "not mem")
(* functor arguments are restricted by the parameter's signature *)
module Incl (X : sig val a : int end) = struct include X let b = a + 1 end
let c = "outer c"
module R = Incl (struct let a = 1 let c = "hidden c" end)
let () = pi R.b; let open R in ps c
(* curried, generative, anonymous functors *)
module Pair (A : sig val v : int end) (B : sig val v : int end) = struct let sum = A.v + B.v end
module One = struct let v = 1 end
module Two = struct let v = 2 end
module P12 = Pair (One) (Two)
let () = pi P12.sum
module P1 = Pair (One)
module P1_2 = P1 (Two)
let () = pi P1_2.sum
module Counter () = struct let r = ref 0 let next () = incr r; !r end
module C1 = Counter ()
module C2 = Counter ()
let () = ignore (C1.next ()); pi (C1.next ()); pi (C2.next ())
module Twice = functor (X : sig val v : int end) -> struct let v = 2 * X.v end
module T = Twice (Twice (Two))
let () = pi T.v
(* functors with a result signature *)
module Hide (X : sig end) : sig val visible : int end = struct let visible = 1 let hidden = 2 end
module H = Hide (struct end)
let hidden = "outer hidden"
let () = let open H in pi visible; ps hidden
(* functor types *)
module type F = functor (X : sig val v : int end) -> sig val v : int end
module Twice' : F = Twice
let () = pi (let module X = Twice' (One) in X.v)
module Apply (F : functor (X : sig val v : int end) -> sig val v : int end) = F (Two)
let () = pi (let module A = Apply (Twice) in A.v)
(* first-class modules *)
module type SHOW = sig type t val x : t val show : t -> string end
let int_show = (module struct type t = int let x = 42 let show = string_of_int end : SHOW)
let str_show = (module struct type t = string let x = "s" let show s = s end : SHOW)
let display (module S : SHOW) = S.show S.x
let () = ps (display int_show); ps (display str_show)
let modules = [int_show; str_show]
let () = ps (fold (fun acc m -> let module M = (val m : SHOW) in acc ^ M.show M.x) "" modules)
let () = let (module M : SHOW) = str_show in ps (M.show M.x)
module type V = sig val v : int end
let pick b = if b then (module One : V) else (module Two)
let () = pi (let module X = (val pick false) in X.v)
(* recursive modules *)
module rec Even : sig val even : int -> bool end = struct
  let even n = n = 0 || Odd.odd (n - 1)
end
and Odd : sig val odd : int -> bool end = struct
  let odd n = n <> 0 && Even.even (n - 1)
end
let () = ps (if Even.even 10 && Odd.odd 7 then "rec ok" else "rec wrong")
module rec Tree : sig type t = Leaf | Node of Forest.t val size : t -> int end = struct
  type t = Leaf | Node of Forest.t
  let size = function Leaf -> 1 | Node f -> 1 + Forest.size f
end
and Forest : sig type t = Tree.t list val size : t -> int end = struct
  type t = Tree.t list
  let rec size = function [] -> 0 | t :: rest -> Tree.size t + size rest
end
let () = pi (Tree.size (Tree.Node [Tree.Leaf; Tree.Node [Tree.Leaf]]))
