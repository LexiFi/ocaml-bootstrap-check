"""camlpyrun: an interpreter of OCaml in Python, to bootstrap the OCaml
compiler without trusting an OCaml binary.

It runs OCaml programs from their sources: the compiler's own sources,
with the standard library's. There is no type checker (the sources are
those of a compiler that type-checks them): where OCaml's types decide
what the program means, the interpreter works it out otherwise (see
disambiguate.py). Values have the same representation as in OCaml, down
to the tags of blocks and the sharing of constants, so that what the
compiler writes (marshalled data, bytecode) is byte for byte the same.

Reading order, from the values to the whole program:

  values.py        the representation of OCaml values in Python (ints,
                   floats, bytearrays, Block...), exceptions, comparison
  lexer.py         source text -> tokens, as parsing/lexer.mll
  syntax.py        the syntax tree (a subset of the compiler's Parsetree)
  parser.py        tokens -> syntax tree, as parsing/parser.mly; also
                   records hints about types for disambiguate.py
  env.py           environments: namespaces, frames, the declarations of
                   types, constructors and record fields
  disambiguate.py  choosing a constructor or field without types
  modules.py       structures, modules, functors, signatures
  compiler.py      expressions and patterns -> Python closures (frames,
                   tail calls, applications with labels, pattern matching)
  prims.py         the table of primitives (`external`); translprim.py
                   has those the compiler translates itself ("%addint"),
                   runtime/ those of the C runtime ("caml_..."), one module
                   per C file
  deps.py          which modules a source file mentions
  driver.py        loading a program and the units of the standard library
                   it uses, running it, reporting how it ended
  __main__.py      the command line: python3 -m camlpyrun FILE.ml...
  server.py,       a fork server, for running the compiler many times
  client.py          without loading it each time (the bootstrap)

How a primitive is found: `external f : ... = "name"` makes a Prim from
prims.PRIMITIVES["name"], filled by the @primitive decorator of each
function of runtime/ (named as the C function) and by translprim.py.

The bootstrap itself (building the stdlib and the compiler with this
interpreter, then comparing with OCaml's boot/ocamlc) is in bootstrap/.
"""
