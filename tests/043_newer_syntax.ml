(* Syntax used by the sources of OCaml > 5.5 (5.6, trunk) *)

(* module _ = M: evaluated for its effects *)
module M = struct
  let () = print_endline "M evaluated"
  let x = 1
end
[@@warning "-unused-value-declaration"]

module _ = M
module _ = struct let () = print_endline "anonymous structure" end

let () =
  let module _ = struct let () = print_endline "let module _" end in
  ()

(* Refutation cases *)
type _ t = Int : int t | Bool : bool t

let to_int : int t -> int = function
  | Int -> 42
  | _ -> .

let describe (type a) (w : a t) (x : a) =
  match w, x with
  | Int, n -> string_of_int n
  | Bool, b -> string_of_bool b

(* Indexing operators from a module: e.M.%[i], e.M.N.%(i) <- v *)
module Table = struct
  let ( .%[] ) t k = List.assoc k !t
  let ( .%[]<- ) t k v = t := (k, v) :: List.remove_assoc k !t
  module Deep = struct
    let ( .%() ) a i = a.(i) * 10
    let ( .%()<- ) a i v = a.(i) <- v + 1
  end
end

let () =
  print_int (to_int Int); print_newline ();
  print_endline (describe Int 3 ^ " " ^ describe Bool true);
  let t = ref [] in
  t.Table.%["a"] <- 1;
  t.Table.%["b"] <- 2;
  t.Table.%["a"] <- 3;
  Printf.printf "%d %d\n" t.Table.%["a"] t.Table.%["b"];
  let a = [| 1; 2; 3 |] in
  a.Table.Deep.%(1) <- 5;
  Printf.printf "%d %d\n" a.Table.Deep.%(0) a.Table.Deep.%(1)

(* Labelled arguments for a function of a *Labels module, whose
   implementation has no labels (OCaml 5.6: utils/utf8_lexeme.ml) *)
let () =
  let res = Bytes.make 6 '.' in
  BytesLabels.blit_string ~src:"abcdef" ~src_pos:1 ~dst:res ~dst_pos:1 ~len:5;
  print_endline (Bytes.to_string res);
  print_endline (StringLabels.sub "labels" ~pos:1 ~len:3)
