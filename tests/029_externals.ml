let pi n = print_int n; print_newline ()
let ps s = print_endline s
external add : int -> int -> int = "%addint"
external ident : 'a -> 'a = "%identity"
external neg : int -> int = "%negint" [@@noalloc]
external length : string -> int = "%string_length"
let () = pi (add 1 2); pi (ident 5); pi (neg 3); pi (length "four")
let add1 = add 1
let () = pi (add1 41)
external ( +! ) : int -> int -> int = "%addint"
let () = pi (3 +! 4)
(* externals that are never called need not be implemented *)
external not_implemented : int -> int = "caml_this_does_not_exist"
(* labelled externals *)
external sub : x:int -> y:int -> int = "%subint"
let () = pi (sub ~y:1 ~x:10); pi (sub 10 1)
let sub_from_100 = sub ~x:100
let () = pi (sub_from_100 ~y:1)
(* the arity is given by the arrows of the type, parentheses do not count *)
external apply1 : ('a -> 'b) -> 'a -> 'b = "%apply"
external apply2 : ('a -> 'b) -> ('a -> 'b) = "%apply"
let () = pi (apply1 succ 1); pi (apply2 succ 2)
(* externals in modules and signatures *)
module M : sig external get : 'a array -> int -> 'a = "%array_safe_get" val x : int end = struct
  external get : 'a array -> int -> 'a = "%array_safe_get"
  let x = 1
end
let () = pi (M.get [| 7; 8 |] 1)
(* locations *)
external __LOC__ : string = "%loc_LOC"
external __FILE__ : string = "%loc_FILE"
external __LINE__ : int = "%loc_LINE"
external __MODULE__ : string = "%loc_MODULE"
external __POS__ : string * int * int * int = "%loc_POS"
let () = ps __LOC__; ps __FILE__; pi __LINE__; ps __MODULE__
let () = let (f, l, c1, c2) = __POS__ in ps f; pi l; pi c1; pi c2
let where () = __LOC__
let () = ps (where ())
(* |> and @@: the argument is evaluated before the function *)
let p s = print_string s
let () = pi ((p "x"; 1) |> (p "f"; succ))
let () = pi ((p "f"; succ) @@ (p "x"; 1))
let () = pi (1 |> succ |> succ); pi (succ @@ succ @@ 1)
