let pi n = print_int n; print_newline ()
let ps s = print_endline s
let pl l = ps (String.concat " " (List.map string_of_int l))
(* List *)
let l = [5; 3; 8; 1; 9; 2]
let () = pl (List.sort compare l); pl (List.rev l); pi (List.length l)
let () = pl (List.filter (fun x -> x mod 2 = 0) l); pi (List.fold_left ( + ) 0 l)
let () = pl (List.map2 ( + ) [1; 2] [10; 20]); pl (List.init 5 (fun i -> i * i))
let () = pi (List.nth l 2); ps (string_of_bool (List.mem 8 l)); pi (List.assoc "b" ["a", 1; "b", 2])
let () = pl (List.concat [[1]; [2; 3]; []]); pl (List.flatten [[4]; [5]])
let () = let a, b = List.partition (fun x -> x > 4) l in pl a; pl b
let () = let a, b = List.split [(1, 2); (3, 4)] in pl a; pl b
let () = pl (List.sort_uniq compare [3; 1; 3; 2; 1]); pl (List.stable_sort (fun a b -> compare (a / 10) (b / 10)) [21; 12; 25; 11])
let () = ps (match List.find_opt (fun x -> x > 100) l with None -> "none" | Some _ -> "some")
let () = pi (List.fold_right (fun x acc -> x - acc) [1; 2; 3] 0)
let () = List.iteri (fun i x -> if i < 2 then pi (i * x)) l
let () = pl (List.filter_map (fun x -> if x > 4 then Some (x * 10) else None) l)
let () = pi (List.length (List.init 100_000 Fun.id)); pi (List.fold_left ( + ) 0 (List.init 100_000 Fun.id))
(* Array *)
let a = Array.init 6 (fun i -> 10 - i)
let () = Array.sort compare a; pl (Array.to_list a)
let () = pl (Array.to_list (Array.map (fun x -> x * 2) [| 1; 2; 3 |])); pi (Array.fold_left ( + ) 0 a)
let () = pl (Array.to_list (Array.append [| 1 |] [| 2; 3 |])); pl (Array.to_list (Array.sub a 1 2))
let m = Array.make_matrix 2 3 0
let () = m.(1).(2) <- 5; pi (Array.fold_left (fun acc r -> acc + Array.fold_left ( + ) 0 r) 0 m)
let () = ps (string_of_bool (Array.exists (fun x -> x = 7) a)); pl (Array.to_list (Array.of_list [7; 8]))
let fa = Array.make 3 1.5
let () = print_float (Array.fold_left ( +. ) 0. fa); print_newline ()
(* String, Bytes, Char *)
let s = "Hello, World"
let () = ps (String.uppercase_ascii s); ps (String.lowercase_ascii s); ps (String.sub s 7 5)
let () = pi (String.index s 'o'); pi (String.rindex s 'o'); ps (String.concat "-" ["a"; "b"; "c"])
let () = pl (List.map String.length (String.split_on_char ',' "a,bb,,ccc"))
let () = ps (String.trim "  trimmed  "); ps (String.make 3 'z'); ps (String.init 4 (fun i -> Char.chr (97 + i)))
let () = ps (string_of_bool (String.contains s 'W')); ps (String.map Char.uppercase_ascii "abc")
let () = ps (string_of_bool (String.starts_with ~prefix:"Hell" s)); ps (string_of_bool (String.ends_with ~suffix:"ld" s))
let () = ps (String.escaped "a\tb\n\"c\""); pi (String.compare "abc" "abd")
let () = let b = Bytes.of_string "abc" in Bytes.set b 0 'X'; Bytes.blit_string "yz" 0 b 1 2; ps (Bytes.to_string b)
let () = pi (Char.code 'A'); print_char (Char.chr 66); print_char (Char.lowercase_ascii 'C'); print_newline ()
let () = ps (Char.escaped '\n')
(* Buffer *)
let () =
  let b = Buffer.create 4 in
  Buffer.add_string b "abc"; Buffer.add_char b 'd'; Buffer.add_string b (String.make 10 'e');
  ps (Buffer.contents b); pi (Buffer.length b)
(* Option, Result, Fun, Int, Bool *)
let () = pi (Option.value ~default:0 None); pi (Option.get (Some 3)); ps (string_of_bool (Option.is_some (Some 1)))
let () = pi (match Result.map succ (Ok 1) with Ok n -> n | Error _ -> 0)
let () = pi (Fun.id 5); pi ((Fun.const 7) 0); pi (Int.max 3 4); pi (Int.abs (-5)); ps (Int.to_string 42)
let () = ps (Bool.to_string true); ps (string_of_int (int_of_string "123")); ps (string_of_float 1.5)
let () = ps (string_of_int max_int); print_float (float_of_string "2.5"); print_newline ()
(* Seq *)
let () = pl (List.of_seq (Seq.take 5 (Seq.ints 10)))
let () = pi (Seq.fold_left ( + ) 0 (List.to_seq [1; 2; 3]))
(* Stack, Queue *)
let () =
  let s = Stack.create () in
  Stack.push 1 s; Stack.push 2 s; pi (Stack.pop s); pi (Stack.length s);
  let q = Queue.create () in
  Queue.add 1 q; Queue.add 2 q; pi (Queue.take q); pi (Queue.length q)
(* Map, Set *)
module SMap = Map.Make (String)
let m = SMap.(empty |> add "one" 1 |> add "two" 2 |> add "three" 3)
let () = pi (SMap.find "two" m); pi (SMap.cardinal m); ps (String.concat "," (List.map fst (SMap.bindings m)))
let () = ps (string_of_bool (SMap.mem "four" m)); pi (SMap.fold (fun _ v acc -> v + acc) m 0)
module ISet = Set.Make (Int)
let s = ISet.of_list [5; 1; 3; 1]
let () = pl (ISet.elements s); pi (ISet.cardinal (ISet.union s (ISet.of_list [7; 8])))
(* exceptions from the stdlib *)
let () = try ignore (List.hd []) with Failure m -> ps m
let () = try ignore (List.assoc 9 []) with Not_found -> ps "Not_found"
let () = try ignore (String.sub "abc" 2 5) with Invalid_argument m -> ps m
let () = try ignore (int_of_string "abc") with Failure m -> ps m
