let () = print_endline "init Util"
let secret = "util secret"
let double x = 2 * x
let counter = ref 0
let next () = incr counter; !counter
module type PRINTABLE = sig type t val show : t -> string end
module Show_int = struct type t = int let show = string_of_int end
