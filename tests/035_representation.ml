(* Representations that depend on types in OCaml (records of floats,
   [@@unboxed]): the interpreter represents records and constructors by name
   (see interpreter/README.md), whatever their types; the values behave as
   in OCaml *)
let hex s = String.iter (fun c -> Printf.printf "%02x" (Char.code c)) s; print_newline ()
let show name v =
  let r = Obj.repr v in
  Printf.printf "%s: tag %d size %d hash %d\n" name (Obj.tag r)
    (if Obj.is_int r then 0 else Obj.size r) (Hashtbl.hash v);
  hex (Marshal.to_string v [])
type point = { x : float; y : float }
type mixed = { m : float; n : int }
type mut = { mutable fx : float; fy : Float.t }
type unboxed_record = { u : int list } [@@unboxed]
type unboxed_string = { s : string } [@@ocaml.unboxed]
type unboxed_constructor = U of string [@@unboxed]
type unboxed_inline = I of { i : int * int } [@@unboxed]
type boxed = B of string
let () =
  show "point" { x = 1.5; y = -2. };
  show "complex" { Complex.re = 1.; im = 2. };
  show "mixed" { m = 1.; n = 2 };
  show "mut" { fx = 0.5; fy = 3. };
  show "unboxed record" { u = [1; 2] };
  show "unboxed string" { s = "abc" };
  show "unboxed constructor" (U "x");
  show "unboxed inline" (I { i = (3, 4) });
  show "boxed" (B "x")
let () =
  let p = { x = 1.; y = 2. } in
  let q = { p with y = 5. } in
  Printf.printf "%g %g %g\n" q.x q.y (Complex.norm { Complex.re = 3.; im = 4. });
  let r = { fx = 1.; fy = 2. } in r.fx <- 10.; Printf.printf "%g\n" r.fx;
  let { u } = { u = [7] } in Printf.printf "%d\n" (List.hd u);
  let v = { s = "unboxed" } in print_endline v.s;
  (match U "matched" with U s -> print_endline s);
  (match I { i = (1, 2) } with I { i = (a, b) } -> Printf.printf "%d\n" (a + b));
  (match I { i = (5, 6) } with I r -> Printf.printf "%d\n" (fst r.i));
  let w = { s = "with" } in print_endline { w with s = w.s ^ "!" }.s
