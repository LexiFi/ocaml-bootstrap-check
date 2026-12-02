/* Primitives: the functions that OCaml code cannot define itself (a
   translation of camlpyrun/prims.py). There are two kinds:

   - the primitives of the runtime, written in C ("caml_int_of_string"...):
     OCaml's own, called directly (find_primitive in runtime.h);
   - the primitives that the compiler translates itself ("%addint"...,
     lambda/translprim.ml): translprim.c. Many of them become calls to the
     runtime there too ("%int32_add" is caml_int32_add). */

#ifndef BYTERUN_PRIMS_H
#define BYTERUN_PRIMS_H

#include "values.h"

/* The primitives the evaluator treats specially when fully applied (see
   compile.c, compile_apply): %sequand and %sequor (the second argument is
   evaluated only if needed), %apply and %revapply (for their evaluation
   order). */
enum prim_special {
  PRIM_ORDINARY, PRIM_SEQUAND, PRIM_SEQUOR, PRIM_APPLY, PRIM_REVAPPLY
};

/* A primitive, as a function value (see values.h). */
struct prim {
  struct function header;               /* FUNCTION_PRIM */
  const char *name;
  int arity;
  enum prim_special special;
  value (*fn)(value *args);             /* a % primitive */
  c_primitive c_fn;                     /* or one of the C runtime */
  const char *error;                    /* if it can't be called: why */
};

/* The primitive `name` of an `external` declaration whose type has `arity`
   arrows, as a function value. A primitive that is not implemented only
   raises an error when called, so that declaring it is harmless. */
value lookup_primitive(const char *name, int arity);

/* Call a primitive with `arity` arguments. */
value call_prim(struct prim *p, value *args);

/* %lazy_force. */
value lazy_force(value v);

/* CamlinternalLazy.force_lazy_block and
   CamlinternalFormat.fmt_ebb_of_string, once loaded (set by the driver;
   0 before). */
extern value force_lazy_block, fmt_ebb_of_string;

/* The % primitives, in translprim.c: the function and arity of `name`, or
   0. */
int translated_primitive(const char *name, int *arity,
                         value (**fn)(value *), c_primitive *c_fn,
                         enum prim_special *special);

#endif
