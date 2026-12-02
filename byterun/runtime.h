/* The OCaml runtime (ocaml/runtime), used as a library: values, allocation,
   and the primitives of the C runtime (caml_ml_output, caml_compare...).

   Memory is never freed: the runtime's minor heap is made very large, and
   all the values of a run (the interpreter's and those the primitives
   allocate) are allocated there, never collected, so they never move. A C
   variable can hold a value without registering it as a GC root. If the
   runtime ever starts a collection, the process stops with a message
   (see guard in runtime.c): a wrong assumption is a crash, not a
   dangling pointer. */

#ifndef BYTERUN_RUNTIME_H
#define BYTERUN_RUNTIME_H

#define CAML_INTERNALS
#include <caml/mlvalues.h>
#include <caml/alloc.h>
#include <caml/fail.h>
#include <caml/fiber.h>
#include <caml/memory.h>
#include <caml/prims.h>

/* Start the runtime. `argv` is the program's (Sys.argv), NULL-terminated:
   its name, then its arguments. */
void runtime_init(char **argv);

/* Change the program's command line (Sys.argv, NULL-terminated; argv[0],
   the program name, is also Sys.executable_name): for server.c. */
void set_argv(char **argv);

/* fork(), for a process running OCaml code (the runtime's state after a
   fork: as Unix.fork, the child takes the domain lock afresh). */
int runtime_fork(void);

/* The predefined exception number `index`, as in runtime/caml/fail.h
   (FAILURE_EXN...): its slot. */
value predefined_exception(int index);

/* The C primitive `name` (e.g. "caml_ml_output"), or NULL. */
c_primitive find_primitive(const char *name);

/* Call the primitive `f` with `arity` arguments. As in the bytecode
   interpreter, primitives with more than 5 arguments take an array of
   them and its length. */
value call_primitive(c_primitive f, int arity, value *args);

/* Catching OCaml exceptions in C. The runtime raises them (caml_raise,
   runtime/fail_byt.c) by jumping to Caml_state->external_raise:

     struct handler h;
     if (TRY(h)) {
       ... code that may raise ...
       end_try(&h);
     } else {
       end_try(&h);
       ... h.exn is the exception ...
     }

   TRY must be a macro: sigsetjmp has to be called in the function that
   catches. */
struct handler {
  struct longjmp_buffer jmp;
  struct caml_exception_context context;
  volatile value exn;
  struct caml_exception_context *previous;
};
void begin_try(struct handler *h);
void end_try(struct handler *h);
#define TRY(h) (begin_try(&(h)), sigsetjmp((h).jmp.buf, 0) == 0)

/* Bytes allocated so far in the minor heap (the arena). */
size_t arena_used(void);

#endif
