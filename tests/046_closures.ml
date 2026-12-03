(* Closures: what they capture, and when (each closure has the values of
   the variables of its own iteration, call, recursive group...). *)

let print_list l = print_endline (String.concat " " (List.map string_of_int l))

(* Closures made in loops see the variables of their iteration *)
let () =
  let fs = ref [] in
  for i = 1 to 3 do
    let j = i * 10 in
    fs := (fun () -> i + j) :: !fs
  done;
  print_list (List.map (fun f -> f ()) !fs);
  let gs = ref [] and k = ref 0 in
  while !k < 3 do
    let v = !k in
    gs := (fun () -> v) :: !gs;
    incr k
  done;
  print_list (List.map (fun g -> g ()) !gs)

(* Nested closures, used after the functions that made them returned *)
let adder a = fun b -> fun c -> a + b + c
let () =
  let f = adder 1 in
  let g = f 20 and h = f 300 in
  print_list [g 4000; h 4000; (adder 5 6) 7]

let make_counter start =
  let n = ref start in
  let incr () = n := !n + 1; !n and get () = !n in
  (incr, get)
let () =
  let (incr1, get1) = make_counter 0 and (incr2, get2) = make_counter 100 in
  ignore (incr1 ()); ignore (incr1 ()); ignore (incr2 ());
  print_list [get1 (); get2 ()]

(* A variable used only by an inner closure, through several levels *)
let outer x =
  let y = x + 1 in
  let middle () = let inner () = x * y in inner in
  middle ()
let () = print_list [(outer 3) (); (outer 10) ()]

(* let rec: mutual recursion, local and in closures *)
let () =
  let base = 100 in
  let rec even n = if n = 0 then base else odd (n - 1)
  and odd n = if n = 0 then -base else even (n - 1) in
  print_list [even 10; odd 10; even 7];
  let rec fact n = if n <= 1 then 1 else n * fact (n - 1) in
  let fs = List.map (fun k -> (fun () -> fact k)) [3; 4; 5] in
  print_list (List.map (fun f -> f ()) fs)

(* let rec with values that are not functions *)
let () =
  let rec ones = 1 :: twos and twos = 2 :: ones in
  print_list [List.nth ones 5; List.nth twos 5];
  let rec r = { contents = (fun () -> List.length !l) }
  and l = ref [1; 2; 3] in
  l := 0 :: !l;
  print_list [!r ()];
  let rec f x = if x = 0 then 0 else g (x - 1) + 1
  and g = (fun y -> f y) in
  print_list [f 5; g 6];
  let rec h n = if n = 0 then [] else n :: k (n - 1)
  and k = let m = List.map (fun x -> x * 2) in fun n -> m (h n) in
  print_list (h 3)

(* Optional arguments whose defaults use captured variables, in tail
   calls *)
let () =
  let scale = 7 in
  let rec loop ?(step = scale) n acc =
    if n = 0 then acc else loop ~step (n - 1) (acc + step) in
  let rec down ?(by = scale * 2) n = if n <= 0 then n else down (n - by) in
  print_list [loop 3 0; loop ~step:1 3 0; down 100; down ~by:30 100]

(* Partial applications, with labels *)
let () =
  let base = 1000 in
  let f ~a ~b c = base + a * 100 + b * 10 + c in
  let g = f ~b:2 in
  let h = g ~a:3 in
  let k = f ~b:5 ~a:4 in
  print_list [h 1; g ~a:5 6; k 7; List.fold_left (fun acc x -> acc + h x) 0 [1; 2]];
  let app = List.map (f ~a:1 ~b:1) [1; 2; 3] in
  print_list app

(* Local modules and opens inside closures *)
module type S = sig val x : int end
let () =
  let a = 5 in
  let f b =
    let module M = struct let x = a + b end in
    let m = (module M : S) in
    fun () -> let module N = (val m) in N.x * 2 in
  print_list [(f 1) (); (f 10) ()];
  let g = let open List in fun l -> length (rev l) + a in
  print_list [g [1; 2; 3]]

(* Lazy values, exceptions *)
let () =
  let v = 41 in
  let l = lazy (v + 1) in
  let fs = List.map (fun d -> lazy (Lazy.force l + d)) [1; 2] in
  print_list (List.map Lazy.force fs);
  let check n = try if n > 2 then raise Exit else n with Exit -> v in
  print_list (List.map check [1; 2; 3])

(* Deep recursion, and Stack_overflow caught *)
let () =
  let rec build n = if n = 0 then [] else n :: build (n - 1) in
  print_list [List.length (build 100_000)];
  let rec forever n = 1 + forever (n + 1) in
  print_endline (try string_of_int (forever 0) with Stack_overflow -> "overflow")
