# byterun: a sketch of camlpyrun in C

Status: steps 1 to 5 work. `make`, then

    ./byterun [--stdlib DIR] [--hints FILE] [--argv0 NAME] FILE.ml... [-- ARG...]

runs a program (`python3 run_tests.py`: the 45 program tests pass). With
byterun's ocamlc as `boot/ocamlc` (the sources and hints of
`bootstrap/ocamlc.py`), stage 1 (`coldstart`, `ocamlc`, `ocamllex`) builds
in 136 s on 16 cores, 94 s through the fork server (`server.h`), and its
1,035 compiled files are identical to the reference build's (camlpyrun:
about half an hour).

The aim is the same as camlpyrun's: run the OCaml compiler from its
sources, without an OCaml binary, to bootstrap it. Written in C and linked
with OCaml's own runtime (`ocaml/runtime/`), it would:

- **make the C compiler the only trusted tool.** It is already trusted
  for `ocamlrun`. CPython, and the Python port of the runtime, leave the
  trust base.
- **be faster.** camlpyrun spends its time in CPython's dispatch: each
  OCaml operation costs several Python calls. An interpreter in C with the
  same structure (the syntax tree compiled to a tree of C closures) should
  be one to two orders of magnitude faster, so stage 1 would take minutes
  instead of half an hour.
- **be faithful by construction where it matters most.** Marshal,
  `compare`, `Hashtbl.hash`, float formatting and integer conversions are
  the runtime's own code, not ports.

It keeps camlpyrun's design, which works (trunk and 5.1 to 5.6 verify), and
its readability as far as C allows: camlpyrun stays the reference, and
each module here mirrors one there.

## The key decision: memory is never freed

Each compilation is a separate process (`make` runs `ocamlc` once per
file), so memory only has to last one compilation. Measured with the real
`ocamlc` (5.5.2, `OCAMLRUNPARAM=v=0x400`), the total allocated per file:

| File compiled              | Lines  | Total allocated | Live at peak |
|----------------------------|--------|-----------------|--------------|
| `stdlib/format.ml`         | 1,623  | ~75 MB          | 11 MB        |
| `typing/ctype.ml`          | 6,571  | ~430 MB         | 45 MB        |
| `typing/typecore.ml`       | 8,173  | ~560 MB         | 57 MB        |
| `parsing/parser.ml`        | 67,281 | ~1.8 GB         | 160 MB       |

An interpreter allocates more than compiled code, mainly call frames.
Most frames can live on a stack instead (below), so perhaps 1 to 3 times
these figures: up to a few GB for the generated `parser.ml`, far less for
everything else.

**The runtime's minor heap is the arena.** The runtime is started with a
single domain and a minor heap of 1G words (8 GB of address space: only
reserved, used as it is touched). Everything, the interpreter's values and
those the primitives allocate, is allocated there with the runtime's own
functions (`caml_alloc_small`, `caml_alloc`...), and never collected:

- a minor collection only happens when the minor heap is full (the arena
  is exhausted);
- blocks too large for the minor heap go to the major heap, and the
  runtime requests a major slice only after direct major allocations
  exceed a fifth of the minor heap's size (`alloc_shr` in
  `runtime/memory.c`): more than 1.6 GB of large blocks;
- custom blocks with memory outside the heap (channels...) could request
  one too: their limit (`OCAMLRUNPARAM` `n`) is set as large;
- the `Gc` primitives (`Gc.full_major`...) become no-ops;
- `Array.make` of more than 256 elements whose initial value is in the
  minor heap empties the minor heap first (`runtime/array.c`): byterun
  replaces it (`caml_make_vect`, `caml_array_make`,
  `caml_uniform_array_make`) by a version that does not.

So no value ever moves and none is freed: there are no GC roots to
register. Values are plain C pointers, held in C variables, which removes
the hardest and most error-prone part of an interpreter in C. Should the
runtime start a collection anyway, the hooks `caml_minor_gc_begin_hook` and
`caml_major_slice_begin_hook` stop the process with a message and a C
backtrace: a wrong assumption is a loud failure, never a dangling
pointer.

The interpreter's own data (the syntax tree, the compiled code, the
environments) is never freed either: `xmalloc` hands it out of 64 MB
chunks, one pointer bumped (`util.c`). Only what grows and is replaced
(hash tables, buffers) uses `malloc` and `free`.

Step 1 (`step1.c`) checks this: it reads the 1,023 values of all the
`.cmi` files of the compiler and the standard library with `input_value`
(the largest allocations of a compilation: they go to the major heap),
then allocates 2 GB of small blocks: no collection, and the memory of the
process grows only as the arena is used (2,067 MB for 2,048 MB). With a
tiny arena, the guard stops the process as it should.

If memory became a problem, the fallbacks, in order: freeing what a phase
of the interpreter no longer needs; a conservative non-moving collector
(Boehm's), which still needs no roots but adds a large library to the
trust base.

## Values: OCaml's representation

Exactly OCaml's layout (`runtime/caml/mlvalues.h`), so that the runtime's
functions work on our values:

- `int`: tagged, `(n << 1) | 1`;
- blocks: a header word (size, tag), then the fields;
- strings: `String_tag` blocks with OCaml's padding;
- floats: boxed in `Double_tag` blocks, float arrays and records as
  `Double_array_tag`;
- `int32`, `int64`, `nativeint`: custom blocks pointing to the runtime's
  own `custom_operations` (so `compare`, `hash` and Marshal work);
- closures: `Closure_tag` blocks, so that `compare` and Marshal reject
  them as OCaml does. Their first field points to our compiled function,
  not to bytecode, and the closure info field marks where the captured
  values start. Compiled functions are allocated in an area the runtime
  knows as code (`caml_register_code_fragment`), so that Marshal says
  "functional value" as OCaml does.

## Reusing OCaml's runtime

Link `libcamlrun.a` (with `runtime/prims.o`, the table of primitives), and
use its common files (`runtime_COMMON_C_SOURCES` in OCaml's Makefile:
alloc, compare, extern, intern, hash, ints, floats, str, array, io, sys,
lexing, parsing...). The bytecode-only ones are linked but not used, or
replaced:

| Bytecode-only file | Replaced by                                       |
|--------------------|---------------------------------------------------|
| `interp.c`         | the interpreter (this project)                    |
| `startup_byt.c`    | our startup (`runtime.c`): initialise the runtime, no bytecode; the predefined exceptions, which the runtime finds in `caml_global_data` (normally the program's global data) |
| `callback.c`'s bytecode part | calling our closures back (Printexc's handler, `at_exit`, finalisers) |
| `fail_byt.c`       | kept: `caml_raise` long-jumps to `Caml_state->external_raise`, which our `try` sets |
| `backtrace_byt.c`, `fix_code.c`, `zstd.c` | stubs, or left out          |

Primitives (`external f : ... = "caml_..."`) are looked up by name in the
runtime's generated table (`caml_names_of_builtin_cprim` in `prims.c`),
as `ocamlrun` does, and called directly with our values. The `%`
primitives, which the compiler turns into bytecode instructions
(`%addint`, `%field0`, `%apply`...), are implemented in the interpreter,
as in camlpyrun's `translprim.py`.

Primitives that allocate do so in the same minor heap, which is never
collected: their results need no special treatment.

## The front end: lexing and parsing

A C port of camlpyrun's hand-written lexer and recursive-descent parser,
which already handle every source the bootstrap needs, and record the
hints the disambiguation uses (siblings of match cases, annotations,
`M.f C`...). The syntax tree is allocated in the arena.

The alternatives are worse: OCaml's own lexer and parser are generated
code (`lexer.ml` by ocamllex, the binary being replaced; `parser.ml` by
Menhir) and would need a parser to parse them; a yacc or bison grammar for
OCaml is a large job, and less readable than recursive descent.

**Testing:** both front ends print the syntax tree in one canonical text
form (`--dump-ast`), and must agree on every source file of the compiler,
the standard library and the tests (500 files today), field by field,
hints included.

While the C front end does not exist yet, camlpyrun can write syntax trees
in that format for the C evaluator to load, so that both halves can be
built in parallel. That scaffolding goes away once the C front end
agrees.

## The evaluator

The same structure as camlpyrun, module by module:

| byterun            | camlpyrun          |                                      |
|--------------------|--------------------|--------------------------------------|
| `lexer.c`          | `lexer.py`         | tokens                               |
| `parser.c`, `ast.h`| `parser.py`, `syntax.py` | the syntax tree, and the hints |
| `env.c`            | `env.py`           | environments, declarations of types  |
| `disambiguate.c`   | `disambiguate.py`  | constructors and fields without types; the same hint files (`bootstrap/hints/`) |
| `modules.c`        | `modules.py`       | structures, functors, signatures     |
| `compile.c`        | `compiler.py`      | the syntax tree compiled to C closures |
| `translprim.c`     | `translprim.py`    | the `%` primitives                   |
| `driver.c`, `main.c` | `driver.py`, `__main__.py` | loading the units of a program, the command line |
| `deps.c`           | `deps.py`          | the units a source uses              |
| `server.c`         | `server.py`, `client.py` | the fork server, and its client |

**Compiled code.** Each expression is compiled once into a node with a C
function pointer, specialised where it pays: a variable at depth 0 or 1, an
application of one or two arguments, and so on:

```c
typedef struct node node;
typedef value (*eval_fn)(node *, value *frame);
struct node { eval_fn eval; /* then fields of the node's kind */ };

/* the variable in slot k of the current frame */
static value eval_local(node *n, value *frame) {
  return frame[((struct local *) n)->slot];
}
```

**Frames and closures.** As in camlpyrun, each call of a function has a
frame, whose slots are the variables bound in the function, each binding
with its own slot known at compile time. Unlike camlpyrun, whose
closures capture the frame they are made in (and through it the frames
of the enclosing functions), closures are flat, like OCaml's: a closure
is a block `[code; closinfo; v1; ...; vn]` with the values of the
variables of enclosing functions that its function uses, copied when it
is made, and the code reads them there. Variables being immutable, the
copy cannot differ from the variable; `let rec` copies again once the
whole group is made. So nothing refers to a frame after its call: frames
are arrays on the C stack, and slot 0 is the closure being run.

**Tail calls** go through a trampoline, as in camlpyrun: an application in
tail position returns a "tail call" (code, closure and arguments) to the
loop that runs function bodies.

**Labelled and optional arguments** are matched at run time, as in
camlpyrun (`assign`, following `typecore.ml`).

**Exceptions.** `try` pushes a `sigjmp_buf` as
`Caml_state->external_raise`. `raise`, and the runtime's `caml_raise`,
long-jump to it, which gives one mechanism for OCaml's exceptions and the
runtime's.

**Deep recursion.** OCaml programs recurse deeply (`List.map` on long
lists). The interpreter runs in a thread with a large stack (1 GB of
virtual memory, as camlpyrun does); each call checks the C stack pointer
against a limit 16 MB short of the end, and raises `Stack_overflow`
there.

## Size and testing

A rough estimate: 13,000 to 15,000 lines of C (camlpyrun: 11,000 lines of
Python, of which the runtime port, about 2,700, is replaced by OCaml's
runtime). For readability, each file mirrors a camlpyrun module, with the
same names, the same order and the same docstrings as comments.

Testing, from the smallest to the largest:

1. the front end: syntax trees identical to camlpyrun's on all 500 files;
2. the program tests (`tests/*.ml`), whose expected outputs come from the
   real OCaml;
3. compiling the first units of the standard library, compared with the
   real `ocamlc` (as `tools/bench_ocamlc.py` does);
4. the bootstrap: `bootstrap/verify.py` with byterun as the interpreter,
   on every branch.

camlpyrun and byterun can also check each other: on any program, both
must produce the same output, so a disagreement points to a bug in one of
them.

## Steps

1. **The runtime as a library (done):** our startup, the minor heap as
   the arena, the guard; primitives called by name, exceptions caught,
   `compare` and `hash` (identical to OCaml's), `input_value` on all the
   `.cmi` files, 2 GB allocated without a collection (`step1.c`).
2. **The front end:** lexer, parser, `--dump-ast`, agreement with
   camlpyrun on all files. Done: the lexer (`lexer.c`, `lexdump`) and the
   parser (`parser.c`, `ast.h`, `astdump`). On all the 6,150 `.ml` and
   `.mli` files of OCaml's trunk and 5.5 trees (testsuite included) and of
   the tests, `compare_lexer.py` finds the same tokens (kinds, values,
   positions, files of line directives) as camlpyrun's, and
   `compare_parser.py` the same syntax trees (every field, the hints for
   disambiguation included), or both reject the file (1,217 do: mostly
   classes and objects, which camlpyrun does not support either).
3. **The evaluator:** environments, modules, compiled code, primitives;
   the program tests. Done: the 45 program tests pass, about 15 times
   faster than camlpyrun.
4. **Disambiguation,** with the same hint files. Done.
5. **The compiler:** `ocamlc` on the standard library, compared with the
   real one; then the fork server, and stage 1. Done: stage 1 is identical
   to the reference build (above). Starting ocamlc (`ocamlc -version`)
   takes 0.67 s, which the server saves on each file. The client is
   byterun itself (`--client`), so the build needs no Python.
6. **The bootstrap:** `verify.py --interpreter byterun` (see
   `bootstrap/interpreter.py`). Done: trunk and 5.1 to 5.6 verify, in
   2 to 3 minutes each with `-j 8` (camlpyrun: over half an hour).
   To remove Python
   from the trust base entirely, the bootstrap scripts (`bootstrap/*.py`,
   orchestration only) would also need to become shell scripts or make
   rules.

## Open questions

- How much the interpreter allocates beyond compiled code, above all for
  `parsing/parser.ml` (68,000 lines; with `BYTERUN_STATS` set, byterun
  prints its memory at exit): 5.6 GB resident for 5.5's, of which 3.7 GB
  of OCaml values (the arena; the real `ocamlc` allocates 1.8 GB in all)
  and about 1.8 GB of the interpreter's own data (it was 9.2 GB before
  closures were flat, of which 4.8 GB of captured frames). Every other file needs far less, but a build
  with `-j` must leave room for it. If that became a problem: the
  fallbacks above.
- Whether to keep camlpyrun's closure compilation as is, or compile some
  constructs further (e.g. pattern matching into decision trees). Start
  with the same scheme, which is proven, and measure.
