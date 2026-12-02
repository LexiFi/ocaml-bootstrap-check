/* Expressions and patterns compiled to trees of C closures: a translation
   of camlpyrun/compiler.py (see its docstring, and compile.c). */

#ifndef BYTERUN_COMPILE_H
#define BYTERUN_COMPILE_H

#include "env.h"

/* The value of the expression `expr` (at the level of a structure) in the
   environment `env`. */
value eval_expr(struct node *expr, struct env *env);

/* Evaluate the bindings of a `let` item of a structure; return the
   extended environment. */
struct env *eval_let(int rec, struct list *bindings, struct env *env);

/* Apply the function value `f` to `n` values (with their labels, NULL if
   none: see Apply in syntax.py). */
value apply(value f, int n, value *values, const char **labels);

/* A closure, at the level of a structure whose environment is `env`, of
   the parameters (Param nodes) and body: for modules.c, make_external. */
value function(struct list *params, struct node *body, struct env *env);

/* The calls of OCaml functions nest on the C stack: when the stack is
   nearly used up (its `size` bytes, from here, minus STACK_MARGIN), they
   raise Stack_overflow. */
#define STACK_MARGIN (16 << 20)
void set_stack_limit(size_t size);

#endif
