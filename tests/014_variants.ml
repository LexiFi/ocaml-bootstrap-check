type color = Red | Green | Blue
let name = function Red -> "red" | Green -> "green" | Blue -> "blue"
let () = print_endline (name Red ^ " " ^ name Green ^ " " ^ name Blue)
type shape =
  | Circle of float
  | Rect of float * float
  | Point
  | Poly of (float * float) list
  | Empty
let area = function
  | Circle r -> 3. *. r *. r
  | Rect (w, h) -> w *. h
  | Point | Empty -> 0.
  | Poly l -> float_of_int (let rec len = function [] -> 0 | _ :: t -> 1 + len t in len l)
let () = print_float (area (Circle 1.)); print_newline ();
         print_float (area (Rect (2., 3.))); print_newline ();
         print_float (area Point +. area Empty +. area (Poly [(0., 0.); (1., 1.)])); print_newline ()
(* (compare: constructors are represented by their names, see
   interpreter/README.md: constant ones first, then by name, not by the order
   of the declaration as in OCaml) *)
let () = print_endline (if Blue < Green && Green < Red then "by name" else "?")
let () = print_endline (if Point < Circle 1. && Empty < Point then "constants first" else "?")
let () = print_endline (if Circle 5. < Rect (0., 0.) then "by name" else "?")
type 'a tree = Leaf | Node of 'a tree * 'a * 'a tree
let rec insert x = function
  | Leaf -> Node (Leaf, x, Leaf)
  | Node (l, y, r) as t ->
    if x < y then Node (insert x l, y, r)
    else if x > y then Node (l, y, insert x r)
    else t
let rec to_list = function Leaf -> [] | Node (l, x, r) -> to_list l @ (x :: to_list r)
let rec fold f acc = function [] -> acc | x :: t -> fold f (f acc x) t
let t = fold (fun t x -> insert x t) Leaf [5; 3; 8; 1; 4; 7; 9; 3]
let rec print_list = function [] -> print_newline () | x :: t -> print_int x; print_char ' '; print_list t
let () = print_list (to_list t)
type expr = Num of int | Add of expr * expr | Mul of expr * expr | Neg of expr
let rec eval = function
  | Num n -> n
  | Add (a, b) -> eval a + eval b
  | Mul (a, b) -> eval a * eval b
  | Neg e -> - (eval e)
let () = print_int (eval (Add (Num 1, Mul (Num 2, Neg (Num 3))))); print_newline ()
type pair = P of (int * int)          (* one argument, a tuple *)
type two = T of int * int             (* two arguments *)
let () = match P (1, 2), T (3, 4) with P p, T (a, b) -> print_int (fst p + snd p + a + b); print_newline ()
let () = match T (1, 2) with T _ -> print_endline "T _"
type inline = I of { x : int; mutable y : string } | J of int
let show = function I { x; y = s } -> string_of_int x ^ s | J n -> string_of_int n
let () = print_endline (show (I { x = 1; y = "a" }) ^ show (J 2))
let () = match I { y = "b"; x = 3 } with I r -> print_endline (string_of_int r.x ^ r.y) | J _ -> ()
type t = A | B of int | C | D of int | E
let tags = [A; B 1; C; D 2; E]
let rec show_tags = function
  | [] -> print_newline ()
  | (A | C | E as x) :: t -> print_string (match x with A -> "A" | C -> "C" | _ -> "E"); show_tags t
  | (B n | D n) :: t -> print_int n; show_tags t
let () = show_tags tags
(* shadowing *)
type u = A | Z
let () = print_endline (match A with A -> "u.A" | Z -> "Z")
let some_none = [Some 1; None; Some 3]
let () = print_int (fold (fun acc -> function Some n -> acc + n | None -> acc) 0 some_none); print_newline ()
