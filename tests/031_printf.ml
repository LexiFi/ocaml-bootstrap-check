open Printf
let () = printf "%d %i %u %x %X %o|%5d|%-5d|%05d|%+d|% d\n" 42 (-7) 3 255 255 8 1 2 3 4 5
let () = printf "%s|%10s|%-10s|%S|%c|%C\n" "abc" "right" "left" "q\"uote\n" 'z' '\t'
let () = printf "%f %.2f %10.3f %e %E %g %G %F %.3e\n" 3.14159 2.5 1.0 12345.678 0.001 0.0001 1e20 1.0 100.
let () = printf "%b %B %ld %Ld %nd %lx %Lu\n" true false 42l (-1L) 7n 255l 18L
let () = printf "%*d|%-*d|%.*f\n" 5 1 4 2 3 3.14159
let () = printf "%a and %t\n" (fun oc s -> output_string oc ("<" ^ s ^ ">")) "pp" (fun oc -> output_string oc "t")
let () = printf "100%% done%!\n"
let () = printf "%f %f %f %F %F\n" nan infinity neg_infinity nan neg_infinity
let () = printf "%g %g %g %g %g\n" 0.1 1e-5 123456789. 1e16 (-0.)
let s = sprintf "%d-%s" 1 "x"
let () = print_endline s
let () = print_endline (sprintf "%5.1f%%" 99.44)
let f = sprintf "%d+%d=%d"
let () = print_endline (f 1 2 3)
let g = f 10
let () = print_endline (g 20 30)
let () = print_endline (ksprintf (fun s -> "[" ^ s ^ "]") "%s-%d" "k" 9)
let b = Buffer.create 16
let () = bprintf b "%d,%s" 1 "two"; bprintf b ";%c" '3'; print_endline (Buffer.contents b)
let fmt = "%d:%d" ^^ " (%s)"
let () = printf fmt 1 2 "three"; print_newline ()
let () = print_endline (string_of_format "%d%s")
let () = printf (format_of_string "%s!\n") "fos"
let () = eprintf ""; ifprintf stdout "%d" 1
let () = printf "%{%d%}|%(%s%)\n" "%d" "%s" "sub"
let () = printf "%s\n" (sprintf "%x %X %#x %#o" 3054 3054 3054 8)
let () = printf "%10s|%c|\n" "truncate" (Char.chr 99)
let () = printf "%i %d\n" max_int min_int
let () = printf "%Ld %Lx %lu %nx\n" Int64.max_int Int64.min_int (-1l) (-1n)
let () = printf "%h %H\n" 1.5 (-0.1)
let () = printf "@[%d@]\n" 5
(* Format *)
let () = Format.printf "@[<v 2>vertical:@,a@,b@]@."
let () = Format.printf "@[<h>%d@ %s@]@." 1 "h"
let () = Format.printf "@[<hov 2>%s@ %s@ %s@]@." "aaaa" "bbbb" "cccc"
let pp_list ppf l = Format.pp_print_list ~pp_sep:(fun ppf () -> Format.fprintf ppf ";@ ") Format.pp_print_int ppf l
let () = Format.printf "[%a]@." pp_list [1; 2; 3]
let () = print_endline (Format.asprintf "%a|%s|%5.2f" Format.pp_print_string "asp" "x" 1.0)
let () = Format.printf "@[<v>%a@]@." (Format.pp_print_list Format.pp_print_string) ["l1"; "l2"]
let long = String.concat " " (List.init 30 string_of_int)
let () = Format.printf "@[<hov 4>%a@]@." (Format.pp_print_list ~pp_sep:Format.pp_print_space Format.pp_print_string) (String.split_on_char ' ' long)
(* Scanf *)
let () = Scanf.sscanf "12 abc 3.5" "%d %s %f" (fun a b c -> printf "%d %s %.1f\n" a b c)
let () = Scanf.sscanf "x=42;y=hello" "x=%d;y=%s" (fun x y -> printf "%d %s\n" x y)
let () = printf "%d\n" (Scanf.sscanf "  7" " %d" Fun.id)
