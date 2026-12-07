let p s = print_string s; print_newline ()
exception E
exception F of int
exception G of string * int
exception H of { code : int; msg : string }
let () = try raise E with E -> p "caught E"
let () = try raise (F 42) with F n -> p ("caught F " ^ string_of_int n)
let () = try raise (G ("g", 1)) with F _ -> p "F" | G (s, n) -> p ("caught G " ^ s ^ string_of_int n)
let () = try raise (H { msg = "h"; code = 7 }) with H { code; msg } -> p ("caught H " ^ msg ^ string_of_int code)
let () = try raise (H { msg = "h2"; code = 8 }) with H r -> p ("caught H " ^ r.msg ^ string_of_int r.code)
let () = try failwith "boom" with Failure s -> p ("Failure " ^ s)
let () = try invalid_arg "bad" with Invalid_argument s -> p ("Invalid_argument " ^ s)
let () = try ignore (1 / 0) with Division_by_zero -> p "Division_by_zero"
let () = try ignore (1 mod 0) with Division_by_zero -> p "Division_by_zero (mod)"
let () = try raise Not_found with Not_found -> p "Not_found"
let () = try raise Exit with Exit -> p "Exit"
(* nested; unmatched exceptions propagate *)
let () =
  try
    (try raise (F 1) with E -> p "wrong handler")
  with F n -> p ("outer got F " ^ string_of_int n)
let () = try (try raise E with e -> raise e) with E -> p "re-raised"
let () = try raise E with _ -> p "wildcard"
let f x = if x < 0 then raise (F x) else x * 2
let () = p (string_of_int (try f 5 with F _ -> 0) ^ " " ^ string_of_int (try f (-3) with F n -> n))
let () = try raise (F 3) with F n when n > 5 -> p "big" | F n -> p "small"
(* exceptions as values *)
let exns = [E; F 1; G ("x", 2); Not_found]
let describe = function E -> "E" | F n -> "F" ^ string_of_int n | G (s, _) -> "G" ^ s | Not_found -> "NF" | _ -> "?"
let rec iter f = function [] -> () | x :: t -> f x; iter f t
let () = iter (fun e -> print_string (describe e ^ " ")) exns; print_newline ()
let () = p (if E = E && F 1 = F 1 && F 1 <> F 2 && E <> Not_found then "equalities ok" else "wrong")
(* match with exception cases *)
let find x l = let rec go = function [] -> raise Not_found | y :: t -> if x = y then y else go t in go l
let () = match find 3 [1; 2; 3] with n -> p ("found " ^ string_of_int n) | exception Not_found -> p "not found"
let () = match find 4 [1; 2; 3] with n -> p ("found " ^ string_of_int n) | exception Not_found -> p "not found"
let () =
  try
    match 1 with
    | 1 -> raise E          (* not caught by the exception case below *)
    | _ -> ()
    | exception E -> p "wrong"
  with E -> p "body exceptions are not caught"
(* let exception *)
let g () = let exception Local of int in try raise (Local 5) with Local n -> n
let () = p (string_of_int (g ()))
(* exception aliases and extensible types *)
(* (the interpreter identifies exceptions by their names: an alias is
   another exception, see interpreter/README.md) *)
exception E2 = E
let () = try raise E2 with E2 -> p "alias"
type ext = ..
type ext += A | B of int
type ext += C
let show = function A -> "A" | B n -> "B" ^ string_of_int n | C -> "C" | _ -> "other"
let () = p (show A ^ show (B 2) ^ show C)
(* a loop with try inside *)
let rec loop i acc = if i = 0 then acc else loop (i - 1) (acc + (try if i mod 3 = 0 then raise E else i with E -> 0))
let () = p (string_of_int (loop 1000 0))
(* evaluation order *)
let () = try raise (G ((print_string "a"; "s"), (print_string "b"; 1))) with G _ -> p ""
