(* The oracle for the interpreter's runtime tests, run with the real OCaml:

     ocaml tests/oracle.ml tests/data

   writes oracle.bin (an array of values, marshalled) and oracle.txt: what
   OCaml computes on these values once read back (hashes, comparisons,
   marshalling), for tests/runtime.rs to compare with the interpreter's. *)

type flat = { a : float; b : float }
type big = B of int * int * int * int * int * int * int * int

let values : Obj.t array =
  let r = Obj.repr in
  let shared = "shared" and pi = 3.14 in
  let tag15 = Obj.new_block 15 7 and tag16 = Obj.new_block 16 1 in
  for i = 0 to 6 do Obj.set_field tag15 i (r i) done;
  Obj.set_field tag16 0 (r "x");
  [| (* integers, at the bounds of each encoding *)
     r 0; r 1; r (-1); r 63; r 64; r 127; r 128; r (-128); r (-129);
     r 32767; r 32768; r (-32768); r (-32769); r (1 lsl 30 - 1);
     r (1 lsl 30); r (-(1 lsl 30)); r (-(1 lsl 30) - 1); r max_int;
     r min_int;
     (* floats *)
     r 0.; r (-0.); r 1.5; r (-2.5e300); r nan; r (-. nan); r infinity;
     r neg_infinity; r 1e-310;
     (* strings, at the bounds of each encoding and of the words *)
     r ""; r "a"; r "abc"; r "abcd"; r "abcdefg"; r "abcdefgh";
     r (String.make 31 'x'); r (String.make 32 'y'); r (String.make 255 'z');
     r (String.make 300 'w'); r "\000\255\128"; r "abd"; r "ab";
     (* float arrays, flat records *)
     r ([||] : float array); r [| 1.0; nan; -0. |]; r (Array.make 300 2.5);
     r { a = 1.; b = 2. }; r { a = 1.; b = nan };
     (* blocks *)
     r (1, 2); r (1, "a", 3.0); r [1; 2; 3]; r ["x"; "y"]; r (Some None);
     r (B (1, 2, 3, 4, 5, 6, 7, 8)); tag15; tag16; r [| 1; 2 |];
     r (List.init 1000 Fun.id); r ([] : int list); r (Some 0);
     (* polymorphic variants *)
     r `A; r `Abc; r (`B 1); r (`Bcd (1, 2));
     (* custom blocks *)
     r 0l; r (-1l); r Int32.max_int; r Int32.min_int; r 0L; r (-1L);
     r Int64.max_int; r Int64.min_int; r 0x1_0000_0000L; r 0n; r 1n;
     r Nativeint.min_int; r 0x7fff_ffffn; r (-0x8000_0001n);
     (* sharing *)
     r (shared, shared, [shared]); r (pi, pi); r [| shared; shared |];
     (* predefined exceptions *)
     r Not_found; r (Failure "x"); r (Invalid_argument "y");
  |]

(* Cyclic values: hashed and marshalled with sharing only *)
let cyclic : Obj.t array =
  let rec l = 1 :: 2 :: l in
  let t = Obj.new_block 0 2 in
  Obj.set_field t 0 t;
  Obj.set_field t 1 (Obj.repr "t");
  [| Obj.repr l; t |]

let hex s = String.concat "" (List.map (fun c -> Printf.sprintf "%02x" (Char.code c)) (List.of_seq (String.to_seq s)))

let result f = match f () with
  | n -> string_of_int n
  | exception Invalid_argument msg -> "E:" ^ String.map (fun c -> if c = ' ' then '_' else c) msg

let () =
  let dir = Sys.argv.(1) in
  let bin = Marshal.to_string (values, cyclic) [] in
  Out_channel.with_open_bin (Filename.concat dir "oracle.bin") (fun oc -> output_string oc bin);
  (* computed on the values read back, as the interpreter sees them *)
  let (values, cyclic) : Obj.t array * Obj.t array = Marshal.from_string bin 0 in
  let oc = open_out_bin (Filename.concat dir "oracle.txt") in
  let hashes v = Printf.sprintf "%d %d %d %d"
      (Hashtbl.hash v) (Hashtbl.hash_param 1 1 v) (Hashtbl.hash_param 100 256 v) (Hashtbl.seeded_hash 42 v) in
  Array.iteri (fun i v ->
      Printf.fprintf oc "value %d %s %s %s\n" i (hashes v)
        (hex (Marshal.to_string v [])) (hex (Marshal.to_string v [Marshal.No_sharing])))
    values;
  Array.iteri (fun i v ->
      Printf.fprintf oc "cyclic %d %s %s\n" i (hashes v) (hex (Marshal.to_string v [])))
    cyclic;
  let b f = fun () -> if f () then 1 else 0 in
  Array.iteri (fun i x ->
      Array.iteri (fun j y ->
          Printf.fprintf oc "pair %d %d %s %s %s %s %s %s %s\n" i j
            (result (fun () -> compare x y))
            (result (b (fun () -> x = y))) (result (b (fun () -> x <> y)))
            (result (b (fun () -> x < y))) (result (b (fun () -> x <= y)))
            (result (b (fun () -> x > y))) (result (b (fun () -> x >= y))))
        values)
    values;
  List.iter (fun (name, v) -> Printf.fprintf oc "variant %s %d\n" name v)
    ["A", Obj.magic `A; "Abc", Obj.magic `Abc; "Some_longer_name", Obj.magic `Some_longer_name;
     "zzzzzzzzzzzzzzzz", Obj.magic `zzzzzzzzzzzzzzzz; "Ok", Obj.magic `Ok];
  List.iter (fun (seed, s) -> Printf.fprintf oc "strhash %d %s %d\n" seed (hex s) (String.seeded_hash seed s))
    [0, ""; 0, "a"; 7, "abcd"; 42, "hello, world"; -1, String.make 100 'z'];
  close_out oc
