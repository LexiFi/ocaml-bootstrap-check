/* Type-directed disambiguation, without types: a translation of
   camlpyrun/disambiguate.py (see its docstring for the rules).

   OCaml's type checker knows the type expected where a constructor or a
   record field is used, and may use it to pick a constructor or field
   that is not the one in scope. The interpreter has no types. It looks up
   the name in scope, and when that cannot be right, chooses among all the
   constructors or fields declared with that name so far (ALL_CONSTRUCTORS,
   ALL_FIELDS in env.h) using what it can see: the arity it is written
   with, the expected type when known (a struct hint), the files involved,
   and hints from files (bootstrap/hints/). */

#ifndef BYTERUN_DISAMBIGUATE_H
#define BYTERUN_DISAMBIGUATE_H

#include "env.h"

/* The number of arguments a constructor is written with (see
   written_arity), when unknown. */
#define ARITY_UNKNOWN (-2)

/* The constructor `name` used at `where`, as the type checker would pick
   it. `hint`: the expected type, if known (else NULL); `arity`: the number
   of arguments it is written with (ARITY_UNKNOWN; -1 if some, but we can't
   tell how many). */
struct constructor *constructor(struct env *env, const char *name,
                                struct hint *hint, int arity,
                                struct loc where);

/* The number of arguments a constructor is written with: 0, n for a tuple
   of n, 1 for another expression or pattern, or -1 if it has some but we
   can't tell how many (a record: an inline record has one per field; `_`
   in a pattern). */
int written_arity(struct node *arg);

/* The constructor of the Construct or PConstruct `node` (with the argument
   `arg`), as `constructor`, with caches: this is on the hot path. */
struct constructor *node_constructor(struct node *node, struct node *arg,
                                     struct hint *hint, struct env *env,
                                     struct loc where);

/* The hint given by a type annotation: the names of the constructors of
   the type `path`, if it is a variant type (else NULL). */
struct hint *annotation_hint(struct strings *path, struct env *env);

/* The type of the i-th argument of the constructor c, if known. */
struct type_info *argument_type(struct constructor *c, int i);

/* The field `name`. If the record it is accessed in is known (`size`: its
   number of fields, else -1), and the field in scope belongs to a record
   type of another size, a field of that name in a record type of that
   size. */
struct field *field(struct env *env, const char *name, long size);

/* The record type of a record expression (`exact`: it must have exactly
   the fields `names`) or pattern (it must have them all, and `size`
   fields if not -1: that of the value matched). */
struct record_type *record_type(struct env *env, const char **names, int n,
                                int exact, long size);

/* Set by the driver: the units a source file mentions, and the source
   file (without extension) of each unit. */
void set_file_units(const char *file, struct strings *units);
void set_unit_file(const char *unit, const char *file);

/* Read a file of hints: lines `FILE:LINE:COLUMN NAME UNIT.PATH`, meaning
   that the constructor NAME used at FILE:LINE:COLUMN (FILE: a suffix of
   the path) is that of the type PATH (e.g. t or M.t, possibly a suffix of
   its path) declared in the compilation unit UNIT; `#` starts a comment. */
void load_hints(const char *path);

#endif
