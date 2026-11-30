let pi n = print_int n; print_newline ()
let ps s = print_endline s
(* a signature hides components: this matters for open and include *)
let y = "outer y"
module M : sig val x : int end = struct let x = 1 let y = "inner y" end
include M
let () = ps y; pi x
module type S = sig
  type t = A | B of int
  val v : t
  val show : t -> string
  exception E
  module Sub : sig val z : int end
end
module Impl = struct
  type t = A | B of int
  type hidden = H
  let v = B 3
  let show = function A -> "A" | B n -> "B" ^ string_of_int n
  let secret = "secret"
  exception E
  module Sub = struct let z = 5 let w = "w" end
end
module Restricted : S = Impl
let secret = "visible secret"
let w = "outer w"
let () = let open Restricted in ps (show v); ps secret; pi Sub.z
let () = let open Restricted.Sub in ps w
let () = match Restricted.v with Restricted.B n -> pi n | Restricted.A -> ()
let () = try raise Restricted.E with Impl.E -> ps "same exception"
(* module types: paths, include, with, module type of *)
module type T = sig include S val extra : int end
module type U = S with type t = Impl.t
module type V = module type of Impl
module Full : V = Impl
let () = ps Full.secret
module type W = sig module Sub : sig end end with module Sub = Impl.Sub
module WW : W = Impl
let () = ps WW.Sub.w
module type Destr = sig module Sub : sig val z : int end val q : int end with module Sub := Impl.Sub
module D : Destr = struct module Sub = struct let z = 0 end let q = 9 end
let () = pi D.q
(* signatures of submodules restrict them *)
module N : sig module Sub : sig val a : int end end = struct
  module Sub = struct let a = 1 let b = "hidden b" end
end
let b = "outer b"
let () = let open N.Sub in ps b; pi a
(* module types defined inside modules and signatures *)
module Types = struct
  module type ORDERED = sig type t val compare : t -> t -> int end
end
module IntOrd : Types.ORDERED with type t = int = struct type t = int let compare = compare let unused = 0 end
let () = pi (IntOrd.compare 1 2)
module type WithLocal = sig module type L = sig val l : int end module X : L end
module WL : WithLocal = struct module type L = sig val l : int end module X = struct let l = 7 let m = 8 end end
let m = 100
let () = let open WL.X in pi (l + m)
(* (m : S) in expressions *)
module P = (Impl : sig val secret : string end)
let () = ps P.secret
