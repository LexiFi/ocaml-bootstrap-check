let p n = print_int n; print_newline ()
let rec print_list = function
  | [] -> print_newline ()
  | [x] -> print_int x; print_newline ()
  | x :: rest -> print_int x; print_string "; "; print_list rest
let l = [1; 2; 3]
let () = print_list l; print_list []; print_list [42]; print_list (0 :: l)
let () = print_list [1; 2; 3;]
let rec length = function [] -> 0 | _ :: t -> 1 + length t
let () = p (length l)
let rec map f = function [] -> [] | x :: t -> let y = f x in y :: map f t
let () = print_list (map (fun x -> x * x) l)
let rec fold_left f acc = function [] -> acc | x :: t -> fold_left f (f acc x) t
let () = p (fold_left ( + ) 0 l)
let rev l = fold_left (fun acc x -> x :: acc) [] l
let () = print_list (rev l)
let () = print_list (l @ [4; 5] @ [] @ [6])
let rec range a b = if a > b then [] else a :: range (a + 1) b
let () = p (fold_left ( + ) 0 (range 1 100))
(* long lists: tail-recursive functions must not grow the stack *)
let rec rev_range acc a b = if a > b then acc else rev_range (a :: acc) (a + 1) b
let big = rev_range [] 1 100_000
let () = p (length (rev big) mod 1000); p (fold_left ( + ) 0 big)
let () = print_list (match l with [a; b; c] -> [c; b; a] | _ -> [])
let rec filter f = function
  | [] -> []
  | x :: t when f x -> x :: filter f t
  | _ :: t -> filter f t
let () = print_list (filter (fun x -> x mod 2 = 0) (range 1 10))
let rec assoc k = function [] -> None | (k', v) :: t -> if k = k' then Some v else assoc k t
let () = match assoc 2 [(1, "one"); (2, "two")] with
  | Some s -> print_endline s
  | None -> print_endline "none"
let l2 = [[1; 2]; []; [3]]
let () = p (length l2); p (fold_left (fun acc l -> acc + length l) 0 l2)
