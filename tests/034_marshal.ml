(* Marshal must give exactly the runtime's bytes (but on constructors and
   records: see the end) *)
let hex s = String.iter (fun c -> Printf.printf "%02x" (Char.code c)) s; print_newline ()
let m v = hex (Marshal.to_string v [])
type r = { a : int; b : string; c : float }
type v = A | B of int | C of int * int | D of string
exception E of int
let () =
  m 0; m 1; m 63; m 64; m (-1); m 127; m 128; m (-128); m (-129); m 32767; m 32768;
  m (-32768); m (-32769); m (1 lsl 30 - 1); m (1 lsl 30); m (- (1 lsl 30)); m (- (1 lsl 30) - 1);
  m max_int; m min_int;
  m ""; m "a"; m (String.make 31 'x'); m (String.make 32 'y'); m (String.make 255 'z'); m (String.make 256 'w');
  m 1.5; m (-0.); m nan; m infinity; m [| 1.; 2.5 |]; m (Array.make 300 0.25);
  m (1, 2); m [1; 2; 3]; m (Some "x"); m [||]; m (Array.make 8 1); m (Array.init 20 Fun.id);
  m (`Tag 3); m `Constant; m 1l; m (-2L); m 0x1234567890L; m 5n; m (-5n); m 0x123456789n;
  m 'c'; m true; m ()
(* sharing *)
let () =
  let l = [1; 2] in m (l, l);
  let s = "shared" in m [s; s; s];
  let f = 2.5 in m (f, f);
  let rec cycle = 1 :: 2 :: cycle in m cycle;
  let big = List.init 300 (fun i -> string_of_int i) in m (big, big);
  hex (Marshal.to_string (l, l) [Marshal.No_sharing])
(* forced lazy values *)
let () = let l = lazy (1 + 1) in ignore (Lazy.force l); m l
(* round trips *)
let rt v = Marshal.from_string (Marshal.to_string v []) 0
let () =
  let v = ([1; 2], "s", 1.5, [| 3. |], Some (B 4), -7L, 3l, 9n, { a = 1; b = "b"; c = 2. }) in
  Printf.printf "%b\n" (rt v = v);
  let l = [1; 2] in let (x, y) = rt (l, l) in Printf.printf "%b\n" (x == y);
  let rec cycle = 1 :: 2 :: cycle in (match rt cycle with 1 :: 2 :: 1 :: _ -> print_endline "cycle" | _ -> ());
  let s = Marshal.to_string [1; 2; 3] [] in
  Printf.printf "%d %d %d\n" (String.length s) (Marshal.header_size) (Marshal.data_size (Bytes.of_string s) 0);
  Printf.printf "%d\n" (Marshal.total_size (Bytes.of_string s) 0)
(* channels *)
let () =
  let file = Filename.temp_file "marshal" ".bin" in
  let oc = open_out_bin file in
  output_value oc [1; 2]; output_value oc "second"; close_out oc;
  let ic = open_in_bin file in
  let (l : int list) = input_value ic in
  let (s : string) = input_value ic in
  close_in ic; Sys.remove file;
  Printf.printf "%d %s\n" (List.length l) s
let () = try ignore (Marshal.to_string (fun x -> x) []) with Invalid_argument msg -> print_endline msg
(* constructors (exceptions included) and records are represented by their
   names (see interpreter/README.md): their bytes are those of that
   representation, not OCaml's (blocks with a large tag) *)
type many = T15 of int | T16 of int | T17 of int
let () =
  m { a = 1; b = "b"; c = 3.0 }; m [A; B 1; C (2, 3); D "d"];
  m (T16 1); m (T17 2); m (T15 3);
  m Not_found; m (Failure "f"); m (E 3)
