(* Modules unpacked in the arguments of constructors; Marshal.data_size on short buffers *)

module type S = sig val x : int end
type t = C of (module S) * int
let f = function C ((module M), y) -> M.x + y
let () = print_int (f (C ((module struct let x = 40 end), 2))); print_newline ()
type u = D of { m : (module S); k : int }
let g = function D { m = (module M); k } -> M.x * k
let () = print_int (g (D { m = (module struct let x = 7 end); k = 6 })); print_newline ()

let try_size b =
  match Marshal.data_size b 0 with
  | n -> Printf.printf "size %d\n" n
  | exception Failure m -> Printf.printf "Failure %s\n" m
  | exception Invalid_argument m -> Printf.printf "Invalid_argument %s\n" m
let () =
  let s = Marshal.to_bytes (1, "abc") [] in
  Printf.printf "header %d total %d\n" Marshal.header_size (Bytes.length s);
  try_size s;
  List.iter (fun n -> try_size (Bytes.sub s 0 n)) [20; 16; 10; 4; 0];
  try_size (Bytes.make 20 'x')
