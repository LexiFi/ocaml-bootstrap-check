(* The oracle for the interpreter's integer and float formatting and parsing:
   the results of the real OCaml's runtime, on many formats and values.

     ocaml tests/oracle_format.ml tests/data

   writes tests/data/oracle_format.txt, one test a line, fields separated
   by spaces. Strings are in hexadecimal (to keep the lines simple), floats
   are their bits in hexadecimal. A result is "=" and the string in
   hexadecimal, or "!F" and the message of Failure in hexadecimal, or "!I"
   and that of Invalid_argument:

     int FMT N RESULT           caml_format_int
     int32 FMT N RESULT         caml_int32_format
     int64 FMT N RESULT         caml_int64_format
     nativeint FMT N RESULT     caml_nativeint_format
     float FMT X RESULT         caml_format_float
     hex X PREC STYLE RESULT    caml_hexstring_of_float (STYLE a char code)
     of_string KIND S RESULT    KIND: int, int32, int64, nativeint, float;
                                the result: the number in decimal, or the
                                float's bits, after "="
     conv X I I32 I64 B32 FM FE MF MI CL SU PR
                                int_of_float, Int32.of_float, Int64.of_float,
                                Int32.bits_of_float (in decimal), frexp,
                                modf, classify_float (as an integer),
                                Float.succ and Float.pred *)

external format_int : string -> int -> string = "caml_format_int"
external int32_format : string -> int32 -> string = "caml_int32_format"
external int64_format : string -> int64 -> string = "caml_int64_format"
external nativeint_format : string -> nativeint -> string
  = "caml_nativeint_format"
external format_float : string -> float -> string = "caml_format_float"
external hexstring_of_float : float -> int -> char -> string
  = "caml_hexstring_of_float"

let hex s =
  String.concat "" (List.init (String.length s)
                      (fun i -> Printf.sprintf "%02x" (Char.code s.[i])))

let bits x = Printf.sprintf "%016Lx" (Int64.bits_of_float x)

let result f =
  match f () with
  | s -> "=" ^ s
  | exception Failure m -> "!F" ^ hex m
  | exception Invalid_argument m -> "!I" ^ hex m

let dir = if Array.length Sys.argv > 1 then Sys.argv.(1) else "."
let oc = open_out_bin (Filename.concat dir "oracle_format.txt")
let line fields = output_string oc (String.concat " " fields ^ "\n")

let () = Random.init 20261203

(* -- Integers -- *)

let flags = [""; "-"; "0"; "+"; " "; "#"; "-0"; "+0"; "#0"; "-#"; "+ "]
let widths = [""; "1"; "5"; "12"; "25"]
let precisions = [""; ".0"; ".1"; ".3"; ".20"]
let convs = ["d"; "i"; "u"; "x"; "X"; "o"]

let int_formats length =
  List.concat_map (fun f ->
    List.concat_map (fun w ->
      List.concat_map (fun p ->
        List.map (fun c -> "%" ^ f ^ w ^ p ^ length ^ c) convs)
        precisions) widths) flags
  @ ["%d"; "x%dy"; "[%5d]"; "%" ^ length ^ "d"; "%%%d"; "a%%b%5d%%";
     "%0000000000000000000000000d";
     "%000000000000000000000000000d"; "%.25d"]

let ints =
  [0; 1; -1; 7; -7; 8; 255; -255; 1000; 4095; 1 lsl 31; -(1 lsl 31);
   1 lsl 32 - 1; max_int; min_int; max_int - 1; min_int + 1]
  @ List.init 10 (fun _ -> Random.bits () - Random.bits () * Random.bits ())

let int32s =
  [0l; 1l; -1l; 7l; 255l; Int32.max_int; Int32.min_int; 1000l; -1000l]
  @ List.init 8 (fun _ -> Random.int32 Int32.max_int)

let int64s =
  [0L; 1L; -1L; 7L; 255L; Int64.max_int; Int64.min_int; 1000L; -1000L;
   0x1_0000_0000L; Int64.of_int max_int]
  @ List.init 8 (fun _ -> Int64.sub (Random.int64 Int64.max_int)
                            (Random.int64 Int64.max_int))

let () =
  (* (a sample of the formats for each value, one in 40: all of them would
     be many) *)
  let sample l = List.filteri (fun _ _ -> Random.int 40 = 0) l in
  List.iter (fun n ->
    List.iter (fun fmt ->
      line ["int"; hex fmt; string_of_int n;
            result (fun () -> hex (format_int fmt n))])
      (sample (int_formats "") @ sample (int_formats "l")
       @ sample (int_formats "n") @ sample (int_formats "L")))
    ints;
  List.iter (fun n ->
    List.iter (fun fmt ->
      line ["int32"; hex fmt; Int32.to_string n;
            result (fun () -> hex (int32_format fmt n))])
      (sample (int_formats "") @ sample (int_formats "l")))
    int32s;
  List.iter (fun n ->
    List.iter (fun fmt ->
      line ["int64"; hex fmt; Int64.to_string n;
            result (fun () -> hex (int64_format fmt n))])
      (sample (int_formats "") @ sample (int_formats "L"));
    List.iter (fun fmt ->
      let n = Int64.to_nativeint n in
      line ["nativeint"; hex fmt; Nativeint.to_string n;
            result (fun () -> hex (nativeint_format fmt n))])
      (sample (int_formats "") @ sample (int_formats "n")))
    int64s

(* -- Floats -- *)

let floats =
  [0.; -0.; 1.; -1.; 0.5; 0.1; 0.2; 0.3; 1. /. 3.; 2. /. 3.; 10.; 100.;
   1e15; 1e16; 1e17; 1e21; 1e22; 1e23; 123456789.; 0.000123456;
   1e-5; 1e-4; 9.5; 0.5; 1.5; 2.5; 0.125; 0.375; 1e100; 1e-100; 1e300;
   1e-300; 5e-324; 2.2250738585072014e-308; 2.225073858507201e-308;
   max_float; min_float; epsilon_float; infinity; neg_infinity; nan;
   Float.of_int max_int; 9.999999; 9.9999999; 0.99999999; 999999.5;
   99999.95; 0.00001; 0.0001; 123.456; -123.456; 4.35; 2.675; 1.005;
   Float.pi; -. Float.pi; Float.of_string "-nan"]
  @ List.init 40 (fun _ ->
        Int64.float_of_bits (Int64.logor (Random.int64 Int64.max_int)
                               (if Random.bool () then Int64.min_int else 0L)))
  @ List.init 20 (fun _ -> Random.float 1000. -. 500.)
  @ List.init 20 (fun _ -> Float.of_int (Random.int 100000) /. 100.)

let float_formats =
  ["%f"; "%e"; "%g"; "%E"; "%G"; "%F"; "%.0f"; "%.1f"; "%.2f"; "%.3f";
   "%.12g"; "%.15g"; "%.16g"; "%.17g"; "%.0e"; "%.1e"; "%.20e"; "%.30f";
   "%#.0f"; "%#.0e"; "%#g"; "%#.3g"; "%010.3f"; "%-12.4e|"; "%+g"; "% g";
   "%+.3f"; "% 012.2e"; "%.0g"; "%.1g"; "%.2g"; "%5.1f"; "%-8g|"; "%08g";
   "%.40g"; "%.60e"; "%.330f"; "%12.5G"; "x%gy"; "%#E"; "%#.10G"; "%010g";
   "%-010f|"; "%+010.2f"; "%.f"]

let () =
  List.iter (fun x ->
    List.iter (fun fmt ->
      line ["float"; hex fmt; bits x;
            result (fun () -> hex (format_float fmt x))])
      float_formats;
    List.iter (fun prec ->
      List.iter (fun style ->
        line ["hex"; bits x; string_of_int prec; string_of_int (Char.code style);
              result (fun () -> hex (hexstring_of_float x prec style))])
        ['-'; '+'; ' '])
      [-1; 0; 1; 2; 5; 12; 13; 20];
    let m, e = Float.frexp x and f, i = Float.modf x in
    line ["conv"; bits x; string_of_int (int_of_float x);
          Int32.to_string (Int32.of_float x); Int64.to_string (Int64.of_float x);
          Int32.to_string (Int32.bits_of_float x); bits m; string_of_int e;
          bits f; bits i; string_of_int (Obj.magic (Float.classify_float x));
          bits (Float.succ x); bits (Float.pred x)])
    floats

(* -- Parsing -- *)

let strings =
  ["0"; "1"; "-1"; "+1"; "12345"; "-0"; "007"; "1_000"; "_1"; "1_"; "1__2";
   ""; "-"; "+"; " 1"; "1 "; "--1"; "+-1"; "0x"; "0x1F"; "0X1f"; "-0x1F";
   "0o17"; "0O17"; "0b101"; "0B101"; "0u123"; "0U123"; "0o8"; "0b2"; "0xg";
   "4611686018427387903"; "4611686018427387904"; "-4611686018427387904";
   "-4611686018427387905"; "0x3FFFFFFFFFFFFFFF"; "0x4000000000000000";
   "0x7FFFFFFFFFFFFFFF"; "0xFFFFFFFFFFFFFFFF"; "0x10000000000000000";
   "-0xFFFFFFFFFFFFFFFF"; "0u4611686018427387904"; "0u9223372036854775808";
   "0u18446744073709551615"; "0u18446744073709551616";
   "9223372036854775807"; "9223372036854775808"; "-9223372036854775808";
   "-9223372036854775809"; "2147483647"; "2147483648"; "-2147483648";
   "-2147483649"; "0xFFFFFFFF"; "0x100000000"; "-0xFFFFFFFF"; "0u4294967295";
   "99999999999999999999999"; "1.5"; "1e3"; "0x_1"; "0_x1"; "1\0002";
   (* floats *)
   "1."; ".5"; "."; "1.5e3"; "1.5E-3"; "1e"; "1e+"; "1e+5"; "e5"; "-.5e-2";
   "inf"; "-inf"; "+inf"; "infinity"; "INF"; "Infinity"; "infinit"; "nan";
   "-nan"; "NaN"; "nan(123)"; "nan("; "nan()"; "nan(abc_1)"; " 1.5";
   "\t-2.5"; "1.5 "; "- 1.5"; "--1.5"; "+-1.5"; "1_000.000_1"; "_";
   "0x1p3"; "0x1P-3"; "0x1.8p1"; "-0x1.8p1"; "0x.8"; "0x8."; "0x1p";
   "0x1p+"; "0x1.fffffffffffffp1023"; "0x1.fffffffffffff8p1023";
   "0x1p1024"; "0x1p-1074"; "0x1p-1075"; "0x1.8p-1074"; "0x1p-1076";
   "0x1.00000000000008p0"; "0x1.00000000000008000001p0";
   "0x1.00000000000018p0"; "0x123456789abcdef0123456789p0";
   "0x0p99999999999"; "0x1p99999999999"; "0x1p-99999999999"; "0x0.0";
   "0x1..2"; "0x1.2.3"; "0x1q"; "0x1p3x"; "0x1p 3"; " 0x1p3"; "0x1p3 ";
   "-0x0p0"; "0x"; "0x."; "1e400"; "1e-400"; "2.4703282292062327e-324";
   "2.4703282292062328e-324"; "0.1"; "3.14159265358979323846264338327950288";
   "123456789012345678901234567890"; "4.9e-324"; "1.7976931348623157e308";
   "1.7976931348623159e308"; "00001.5"; "1.5e0003"; "1e-0"; "1.e5";
   "0e0"; "-0e0"; "1,5"; "1.5f"; "0x1.8"; "0x1.8e2";
   "nan(0x7)"; "nan(010)"; "nan(019)"; "nan(0x)"; "-nan(5)"; "NAN(Ab)";
   "nan(99999999999999999999999)"; "nan(0xfffffffffffffffff)";
   "0x1p\t3"; "0x1p -3"; "0x1p+ 3"; "0x1p\n"; "0x1p00000000000000000003"]

let () =
  List.iter (fun s ->
    let o kind f = line ["of_string"; kind; hex s; result f] in
    o "int" (fun () -> string_of_int (int_of_string s));
    o "int32" (fun () -> Int32.to_string (Int32.of_string s));
    o "int64" (fun () -> Int64.to_string (Int64.of_string s));
    o "nativeint" (fun () -> Nativeint.to_string (Nativeint.of_string s));
    o "float" (fun () -> bits (float_of_string s)))
    strings

let () = close_out oc
