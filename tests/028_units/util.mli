val double : int -> int
val next : unit -> int
module type PRINTABLE = sig type t val show : t -> string end
module Show_int : PRINTABLE with type t = int
