let pi n = print_int n; print_newline ()
let r = ref 0
let () = r := !r + 1; incr r; incr r; decr r; pi !r
let () = r.contents <- 10; pi r.contents
let () = for i = 1 to 5 do r := !r + i done; pi !r
let () = for i = 5 downto 1 do print_int i done; print_newline ()
let () = for i = 1 to 0 do print_string "never" done
let () = for _ = 1 to 3 do print_char '.' done; print_newline ()
let () = let i = ref 0 in while !i < 5 do print_int !i; incr i done; print_newline ()
let () = while false do () done
let counter = let c = ref 0 in fun () -> incr c; !c
let () = ignore (counter ()); ignore (counter ()); pi (counter ())
(* closures capture each iteration's loop variable *)
let fs = ref []
let () = for i = 1 to 3 do fs := (fun () -> i) :: !fs done
let rec call_all = function [] -> () | f :: t -> print_int (f ()); call_all t
let () = call_all !fs; print_newline ()
type account = { owner : string; mutable balance : int }
let acc = { owner = "me"; balance = 100 }
let deposit a n = a.balance <- a.balance + n
let () = deposit acc 50; deposit acc 25; pi acc.balance
let copy = { acc with owner = "you" }
let () = copy.balance <- 0; pi acc.balance; pi copy.balance
let alias = acc
let () = alias.balance <- 1; pi acc.balance
let () = print_endline (if alias == acc && not (copy == acc) then "physical" else "?")
let () = let x = ref 1 and y = ref 1 in print_endline (if x = y && x != y then "structural vs physical" else "?")
(* nested loops with refs *)
let () =
  let total = ref 0 in
  for i = 1 to 10 do
    for j = i to 10 do
      if (i + j) mod 3 = 0 then total := !total + i * j
    done
  done;
  pi !total
let () = let x = ref (ref 5) in !x := 6; pi !(!x)
let () = if true then r := 1; pi !r
let () = (if false then r := 2); pi !r
