(* The version string in the global data of a bytecode executable
   (Sys.ocaml_version: the only string there that is a whole version), run
   by the interpreter for bootstrap/bootversion.py (see its docstring):

     interpreter/target/release/interpreter bootstrap/bootversion.ml -- BYTECODE_EXECUTABLE

   prints it, or nothing if there is not exactly one. *)

let read_file path =
  let ic = open_in_bin path in
  let s = really_input_string ic (in_channel_length ic) in
  close_in ic;
  s

(* The sections of a bytecode executable (bytecomp/bytesections.ml): a
   table of (name, length) at the end, before a 16-byte trailer (the
   number of sections, then the magic number). *)
let section data name =
  let n = String.length data in
  let count = Int32.to_int (String.get_int32_be data (n - 16)) in
  let table = n - 16 - 8 * count in
  let rec find i end_ =
    if i < 0 then failwith ("no section " ^ name)
    else
      let entry = table + 8 * i in
      let length = Int32.to_int (String.get_int32_be data (entry + 4)) in
      if String.sub data entry 4 = name then String.sub data (end_ - length) length
      else find (i - 1) (end_ - length)
  in
  find (count - 1) table

(* MAJOR.MINOR.PATCHLEVEL, then maybe +EXTRA or ~EXTRA *)
let is_version s =
  let n = String.length s in
  let rec digits i = if i < n && s.[i] >= '0' && s.[i] <= '9' then digits (i + 1) else i in
  let number i = let j = digits i in if j > i then Some j else None in
  let dot i = if i < n && s.[i] = '.' then Some (i + 1) else None in
  let ( >>= ) = Option.bind in
  match number 0 >>= dot >>= number >>= dot >>= number with
  | Some i -> i = n || s.[i] = '+' || s.[i] = '~'
  | None -> false

module Seen = Hashtbl.Make (struct
  type t = Obj.t
  let equal = ( == )
  let hash = Hashtbl.hash
end)

(* The strings reachable from a value (of the global data: no closures). *)
let strings v =
  let seen = Seen.create 1000 and found = Hashtbl.create 100 in
  let rec walk stack =
    match stack with
    | [] -> ()
    | v :: rest when Obj.is_int v || Seen.mem seen v -> walk rest
    | v :: rest ->
      Seen.add seen v ();
      let tag = Obj.tag v in
      if tag = Obj.string_tag then begin
        Hashtbl.replace found (Obj.obj v : string) ();
        walk rest
      end else if tag < Obj.no_scan_tag then begin
        let stack = ref rest in
        for i = Obj.size v - 1 downto 0 do stack := Obj.field v i :: !stack done;
        walk !stack
      end else walk rest
  in
  walk [v];
  Hashtbl.fold (fun s () acc -> s :: acc) found []

let () =
  let data = section (read_file Sys.argv.(1)) "DATA" in
  match List.filter is_version (strings (Marshal.from_string data 0)) with
  | [v] -> print_endline v
  | _ -> ()
