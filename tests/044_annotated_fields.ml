(* A field of a record that does not remember its type (here, read back
   by Marshal; in the compiler, read from a .cmi), when another record type
   with a field of that name and as many fields is in scope: the annotation
   of the parameter tells which (OCaml 5.6, lambda/translprim.ml) *)

module Primitive = struct
  type description = { prim_name : string; prim_arity : int }
end

module Typedtree = struct
  type primitive_description = { prim_id : int; prim_name : string }
end

open Primitive
open Typedtree

let name (p : Primitive.description) = p.prim_name

let () =
  let d = { Primitive.prim_name = "caml_foo"; prim_arity = 2 } in
  let d' : Primitive.description =
    Marshal.from_string (Marshal.to_string d []) 0 in
  print_endline (name d');
  let t = { prim_id = 1; prim_name = "bar" } in
  print_endline t.prim_name

(* The same in a pattern, under a constructor whose argument has a declared
   type (OCaml 5.6, typing/typecore.ml: Val_prim {prim_name="%apply"}) *)
type value_kind = Val_reg | Val_prim of Primitive.description

let is_apply = function
  | Val_prim {prim_name = "%apply"} -> true
  | _ -> false

let () =
  let k : value_kind = Marshal.from_string (Marshal.to_string
    (Val_prim { Primitive.prim_name = "%apply"; prim_arity = 2 }) []) 0 in
  print_endline (string_of_bool (is_apply k))
