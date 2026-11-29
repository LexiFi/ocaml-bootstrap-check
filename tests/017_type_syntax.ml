(* Type expressions and annotations are parsed and ignored. *)
type 'a t1 = 'a list
type ('a, 'b) t2 = ('a * 'b) list -> 'a option
type t3 = int -> int -> int
type t4 = x:int -> ?y:int -> int
type +'a t5 = 'a
type -'a t6 = 'a -> unit
type _ t7 = int
type 'a t8 = (< m : int; n : int -> int; .. > as 'a) -> unit
type ('a, 'b) t9 = ([> `A | `B of int ] as 'a) -> ([< `C | `D > `C ] as 'b) -> [ `E ]
type t10 = { f : 'a. 'a -> 'a; mutable g : int [@attr]; h : (int * string) t1 }
type t11 = A of int * string list | B of (int * int) | C of { a : int } | D [@attr]
and t12 = t11
and 'a t13 = 'a constraint 'a = int
type t14 = int and t15 = string
type t16 = t11 = A of int * string list | B of (int * int) | C of { a : int } | D
type t17 = private int
type t18 = ..
type (_, _) gadt =
  | G1 : int -> (int, string) gadt
  | G2 : 'a * 'b -> ('a, 'b) gadt
  | G3 : (int, int) gadt
  | G4 : { x : int } -> (unit, unit) gadt
type t20 = int * (int -> int) * int t1 t1
type nonrec t21 = int
type t22 = int list [@@deriving_absent] [@@ocaml.doc "x"]
[@@@ocaml.warning "-a"]
let x : int = 1
let f (x : int) (y : int list) : int = x
let g : 'a. 'a -> 'a = fun x -> x
let h : type a. a -> a = fun x -> x
let k (type a b) (x : a) : a = x
let l = fun (type a) (x : a) -> x
let m = fun x : int -> x
let n = (1 : int) + (2 :> int)
let o = ((fun x -> x) : int -> int) 3
let p (x : int) = (x : int)
let q = match (1, "a") with ((a : int), (_ : string)) -> a
let[@inline] r x = x
let s = (r [@inlined]) 1 [@attr]
let t = { f = (fun x -> x); g = 1; h = [] }
let u = (G1 1, G2 (1, 2), G3, G4 { x = 5 })
let () = match u with (G1 a, G2 (b, c), G3, G4 { x = d }) -> print_int (a + b + c + d); print_newline () | _ -> ()
let () = print_int (x + f 1 [] + g 1 + h 2 + k 3 + l 4 + m 5 + n + o + p 6 + q + s); print_newline ()
let () = match A (1, ["x"]) with A (n, [s]) -> print_int n; print_endline s | _ -> ()
