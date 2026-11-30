(* Development tool (not part of the bootstrap): list the constructor and
   record field names declared by several types of the given files with
   different representations (tag and arity for constructors, position for
   fields). Such names may be resolved by type-directed disambiguation in
   the compiler, which name-based lookup cannot reproduce. *)

open Parsetree

let constructors = Hashtbl.create 1000   (* name -> (tag, arity, where) *)
let fields = Hashtbl.create 1000         (* name -> (index, where) *)

let add_type file (td : type_declaration) =
  let where = file ^ ":" ^ td.ptype_name.txt in
  match td.ptype_kind with
  | Ptype_variant cds ->
      let const = ref 0 and block = ref 0 in
      List.iter (fun cd ->
          let arity = match cd.pcd_args with
            | Pcstr_tuple l -> List.length l
            | Pcstr_record l -> List.length l in
          let tag = if arity = 0 then (incr const; !const - 1)
                    else (incr block; !block - 1) in
          Hashtbl.add constructors cd.pcd_name.txt (tag, arity, where))
        cds
  | Ptype_record lds ->
      List.iteri (fun i ld -> Hashtbl.add fields ld.pld_name.txt (i, where))
        lds
  | _ -> ()

let iterator file =
  { Ast_iterator.default_iterator with
    type_declaration = (fun it td ->
        add_type file td;
        Ast_iterator.default_iterator.type_declaration it td) }

let () =
  for i = 1 to Array.length Sys.argv - 1 do
    let file = Sys.argv.(i) in
    try
      let ic = open_in_bin file in
      let lexbuf = Lexing.from_channel ic in
      Location.init lexbuf file;
      let it = iterator file in
      if Filename.check_suffix file ".mli" then
        it.signature it (Parse.interface lexbuf)
      else it.structure it (Parse.implementation lexbuf);
      close_in ic
    with _ -> prerr_endline ("cannot parse " ^ file)
  done;
  let report kind tbl repr =
    let names = Hashtbl.fold (fun k _ acc -> k :: acc) tbl [] in
    List.iter (fun name ->
        let all = Hashtbl.find_all tbl name in
        let reprs = List.sort_uniq compare (List.map repr all) in
        if List.length reprs > 1 then
          Printf.printf "%s %s: %d definitions, %d representations\n"
            kind name (List.length all) (List.length reprs))
      (List.sort_uniq compare names)
  in
  report "constructor" constructors (fun (t, a, _) -> (t, a));
  report "field" fields (fun (i, _) -> (i, 0))
