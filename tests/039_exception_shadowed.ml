(* An exception hidden by a later type constructor of the same name is
   still exported by the interface *)
module M : sig
  exception Unify of string
  val fail : unit -> 'a
  val kind : int -> string
end = struct
  exception Unify of string
  type t = Unify | Moregen
  let fail () = raise (Unify "trace")
  let kind = function 0 -> (match Unify with Unify -> "u" | Moregen -> "m")
                    | _ -> "?"
end

let () =
  (try M.fail () with M.Unify msg -> print_endline msg);
  print_endline (M.kind 0)
