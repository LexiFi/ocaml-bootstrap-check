let () = print_endline "init Shapes"
type t = Circle of int | Square of int
exception Bad of string
let area = function Circle r -> 3 * r * r | Square s -> s * s
let check = function Circle r when r < 0 -> raise (Bad "negative") | s -> s
let first_id = Util.next ()
module Make (P : Util.PRINTABLE) = struct
  let describe x = "<" ^ P.show x ^ ">"
end
