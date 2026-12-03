(* The oracle for the interpreter's primitives that compute something: the
   results of the real OCaml's runtime.

     ocaml tests/oracle_prims.ml tests/data

   writes tests/data/oracle_prims.txt, one test a line, fields separated
   by spaces, strings in hexadecimal, floats as their bits:

     md5 S DIGEST                         caml_md5_string
     blake LEN KEY S DIGEST               caml_blake2_string
     blake_chunks LEN KEY CHUNK... DIGEST caml_blake2_create, update, final
     lxm A S X0 X1 R...                   caml_lxm_next, 8 times (int64s
                                          in hexadecimal)
     float1 NAME X R                      a float function of one float
     float2 NAME X Y R                    of two floats *)

let hex s =
  String.concat "" (List.init (String.length s)
                      (fun i -> Printf.sprintf "%02x" (Char.code s.[i])))

let bits x = Printf.sprintf "%016Lx" (Int64.bits_of_float x)
let i64 x = Printf.sprintf "%016Lx" x

let dir = if Array.length Sys.argv > 1 then Sys.argv.(1) else "."
let oc = open_out_bin (Filename.concat dir "oracle_prims.txt")
let line fields = output_string oc (String.concat " " fields ^ "\n")

let () = Random.init 20261203

let random_string n = String.init n (fun _ -> Char.chr (Random.int 256))

(* -- Digests -- *)

external blake2_string : int -> string -> string -> int -> int -> string
  = "caml_blake2_string"
type blake2_state
external blake2_create : int -> string -> blake2_state = "caml_blake2_create"
external blake2_update : blake2_state -> string -> int -> int -> unit
  = "caml_blake2_update"
external blake2_final : blake2_state -> int -> string = "caml_blake2_final"

let lengths =
  [0; 1; 2; 3; 55; 56; 57; 63; 64; 65; 119; 120; 127; 128; 129; 255; 256;
   257; 1000; 4096]

let () =
  List.iter (fun n ->
    let s = random_string n in
    line ["md5"; hex s; hex (Digest.string s)];
    List.iter (fun (len, key) ->
      line ["blake"; string_of_int len; hex key; hex s;
            hex (blake2_string len key s 0 n)])
      [16, ""; 32, ""; 64, ""; 1, ""; 64, "key"; 32, random_string 64;
       16, random_string 100])
    lengths;
  for _ = 1 to 30 do
    let len = 1 + Random.int 64 in
    let key = random_string (Random.int 70) in
    let chunks = List.init (Random.int 6) (fun _ ->
      random_string (List.nth [0; 1; 50; 127; 128; 129; 300] (Random.int 7)))
    in
    let st = blake2_create len key in
    List.iter (fun c -> blake2_update st c 0 (String.length c)) chunks;
    line (["blake_chunks"; string_of_int len; hex key]
          @ List.map (fun c -> if c = "" then "-" else hex c) chunks
          @ [hex (blake2_final st len)])
  done

(* -- Random's generator -- *)

let () =
  for _ = 1 to 10 do
    let st = Bigarray.Array1.create Bigarray.Int64 Bigarray.C_layout 4 in
    let init = Array.init 4 (fun _ -> Random.bits64 ()) in
    Array.iteri (fun i x -> st.{i} <- x) init;
    let s : Random.State.t = Obj.magic st in
    let r = List.init 8 (fun _ -> Random.State.bits64 s) in
    line (["lxm"] @ Array.to_list (Array.map i64 init) @ List.map i64 r)
  done

(* -- Floats -- *)

let floats =
  [0.; -0.; 1.; -1.; 0.5; 2.; 10.; 1e-10; 1e10; 1e300; -1e300; 5e-324;
   Float.pi; Float.pi /. 2.; 3.; 100.5; -2.5; 0.1; infinity; neg_infinity;
   nan; 0.999999; 1.000001; 710.; -745.; 1e-300]
  @ List.init 30 (fun _ -> Random.float 20. -. 10.)

let f1 =
  ["exp", exp; "log", log; "log10", log10; "log2", Float.log2;
   "expm1", expm1; "log1p", log1p; "exp2", Float.exp2; "sqrt", sqrt;
   "cbrt", Float.cbrt; "sin", sin; "cos", cos; "tan", tan; "asin", asin;
   "acos", acos; "atan", atan; "sinh", sinh; "cosh", cosh; "tanh", tanh;
   "asinh", Float.asinh; "acosh", Float.acosh; "atanh", Float.atanh;
   "erf", Float.erf; "erfc", Float.erfc;
   "ceil", ceil; "floor", floor; "trunc", Float.trunc; "round", Float.round]

let f2 =
  ["pow", ( ** ); "atan2", atan2; "hypot", hypot; "fmod", mod_float;
   "copysign", copysign; "nextafter", Float.next_after]

let () =
  List.iter (fun x ->
    List.iter (fun (name, f) -> line ["float1"; name; bits x; bits (f x)]) f1;
    List.iter (fun y ->
      List.iter (fun (name, f) ->
        line ["float2"; name; bits x; bits y; bits (f x y)]) f2)
      [0.; 1.; -1.; 2.; 0.5; 3.7; -2.25; infinity; nan; 1e-300])
    floats

let () = close_out oc
