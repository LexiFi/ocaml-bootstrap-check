(* Development tool (an oracle, not part of the bootstrap): for each use
   of a constructor in the given .cmt files (from the reference build,
   bootstrap/_build/reference, see bootstrap/stage1.py), print the type the type checker
   resolved it to, in the format of bootstrap/hints/5.5.txt:

     FILE:LINE:COLUMN NAME UNIT.TYPE TAG/ARITY

   (FILE relative to ROOT, the first argument; TYPE: the name of the type,
   in UNIT or in a submodule; TAG/ARITY: the representation of the
   constructor, which tells apart types of the same name). Constructors of predefined
   types and of extensible types (exceptions...) are left out: they are
   not disambiguated by type. With that output in FILE,
   OCAML_ORACLE=FILE makes the interpreter check each of its resolutions
   against it and write the hints that would fix the differences to
   OCAML_ORACLE_LOG (see interpreter/src/disambiguate.rs).

   ocamlfind-less build: ocamlc -I +compiler-libs ocamlcommon.cma
     tools/oracle_constructors.ml *)

open Typedtree

let root = ref ""

let relative file =
  let n = String.length !root in
  if String.length file > n && String.sub file 0 n = !root then
    String.sub file n (String.length file - n)
  else file

let print (lid : Longident.t Location.loc) (cd : Data_types.constructor_description) =
  match cd.cstr_tag, cd.cstr_uid, Types.get_desc cd.cstr_res with
  | Cstr_extension _, _, _ -> ()
  | _, Shape.Uid.Item { comp_unit; _ }, Types.Tconstr (p, _, _) ->
      let pos = lid.loc.loc_start in
      let tag =
        match cd.cstr_tag with
        | Cstr_constant n | Cstr_block n -> n
        | Cstr_unboxed | Cstr_extension _ -> 0
      in
      Printf.printf "%s:%d:%d %s %s.%s %d/%d\n" (relative pos.pos_fname)
        pos.pos_lnum (pos.pos_cnum - pos.pos_bol) cd.cstr_name
        comp_unit (Path.last p) tag cd.cstr_arity
  | _ -> ()

let iterator =
  let open Tast_iterator in
  let expr it e =
    (match e.exp_desc with
     | Texp_construct (lid, cd, _) -> print lid cd
     | _ -> ());
    default_iterator.expr it e
  in
  let pat (type k) it (p : k general_pattern) =
    (match p.pat_desc with
     | Tpat_construct (lid, cd, _, _) -> print lid cd
     | _ -> ());
    default_iterator.pat it p
  in
  { default_iterator with expr; pat }

let () =
  root := Sys.argv.(1);
  for i = 2 to Array.length Sys.argv - 1 do
    let cmt = Cmt_format.read_cmt Sys.argv.(i) in
    match cmt.cmt_annots with
    | Implementation str -> iterator.structure iterator str
    | _ -> ()
  done
