/* Runtime values: a translation of camlpyrun/values.py.

   Values are OCaml's own (runtime/caml/mlvalues.h), made and taken apart
   with the runtime's macros and functions, so that Marshal, Obj, compare
   and Hashtbl.hash are the real thing:

     OCaml                      here
     int, char, bool, unit      tagged integers (Val_long)
     constant constructors      tagged integers, numbered in order from 0
     float                      a Double_tag block
     string, bytes              a String_tag block
     tuples, records, arrays,   a block: tag 0, but for constructors
       non-constant               (numbered in order, from 0, apart from
       constructors               the constant ones)
     float arrays, records      a Double_array_tag block (see get_field)
       of floats only
     empty arrays               Atom(0)
     polymorphic variants       caml_hash_variant(name), or [hash; arg]
     lazy values                [closure] with Lazy_tag, then Forward_tag
     int32, int64, nativeint    the runtime's custom blocks
     exceptions                 see below
     functions                  Closure_tag blocks (see below)
     modules (first-class)      an Abstract_tag block (see module_value)

   Exceptions (and constructors of extensible types) are identified by a
   "slot": a block with Object_tag holding the name of the exception and a
   unique id. A constant exception is its slot; an exception with arguments
   is [slot; arg1; ...; argn]. Matching compares slots physically.

   A block built by a record expression also knows its record type
   (record_type_of), in a table outside of the value. */

#ifndef BYTERUN_VALUES_H
#define BYTERUN_VALUES_H

#include "runtime.h"
#include "ast.h"

/* An error that stops the program, without being an OCaml exception:
   something the interpreter does not support, or that cannot happen in a
   well-typed program. Prints "Fatal error: ..." and exits (2). With a
   location (file NULL: none), "file:line:col: ..." first. */
void fatal(const char *format, ...)
  __attribute__((noreturn, format(printf, 1, 2)));
void fatal_at(struct loc where, const char *format, ...)
  __attribute__((noreturn, format(printf, 2, 3)));

/* -- Blocks ------------------------------------------------------------------ */

/* What camlpyrun calls a Block: a block with fields (tuples, records,
   constructors, arrays, exception slots, lazy values...), not a string, a
   float, a function, a custom block. */
int is_block(value v);
int is_float(value v);
int is_string(value v);

/* The number of fields of a block, and field i, for any block, float
   arrays included (whose fields are unboxed: get_field boxes them, as
   Array.get does). */
mlsize_t block_size(value v);
value get_field(value b, mlsize_t i);
void set_field(value b, mlsize_t i, value v);

/* A new block with the given tag and fields; tag 0 and size 0 is the
   empty array (an atom). */
value make_block(tag_t tag, mlsize_t size, value *fields);
/* An array of the given values. As in the runtime (caml_make_array), an
   array whose first element is a float is a float array. */
value make_array(mlsize_t size, value *values);

/* An OCaml string from a C string, or from `length` bytes. */
value ocaml_string(const char *s);
value ocaml_bytes(const char *s, size_t length);

/* The record type a block was made with by a record expression, if any
   (see env.h; it helps find which field a name refers to), and setting
   it. */
struct record_type;
struct record_type *record_type_of(value block);
void set_record_type(value block, struct record_type *r);

/* -- Exceptions -------------------------------------------------------------- */

/* A new id of objects and exceptions (runtime/obj.c). */
CAMLextern value caml_fresh_oo_id(value unit);

/* A new exception slot. */
value exception_slot(const char *name);

/* The predefined exceptions, in the order of runtime/caml/fail.h; the
   compiler gives them the ids -1, -2... Those of all the versions: Todo is
   new in OCaml 5.6 (older sources do not see it, unless they define their
   own Todo, which then hides it). */
enum predefined {
  EXN_OUT_OF_MEMORY, EXN_SYS_ERROR, EXN_FAILURE, EXN_INVALID_ARGUMENT,
  EXN_END_OF_FILE, EXN_DIVISION_BY_ZERO, EXN_NOT_FOUND, EXN_MATCH_FAILURE,
  EXN_STACK_OVERFLOW, EXN_SYS_BLOCKED_IO, EXN_ASSERT_FAILURE,
  EXN_UNDEFINED_RECURSIVE_MODULE, EXN_TODO,
  N_PREDEFINED
};
extern const char *predefined_names[N_PREDEFINED];
extern const int predefined_arities[N_PREDEFINED];
value predefined_slot(enum predefined e);

/* Raise an OCaml exception (caml_raise: see TRY in runtime.h). */
void raise_exception(value exn) __attribute__((noreturn));
/* Raise the predefined exception e with one argument. */
void raise_predefined(enum predefined e, value arg) __attribute__((noreturn));
/* Match_failure or Assert_failure at `loc` (file, line, column). */
void raise_location(enum predefined e, struct loc loc)
  __attribute__((noreturn));

/* -- Functions --------------------------------------------------------------- */

/* A function value is a Closure_tag block, so that compare and Marshal
   reject it as OCaml does:

     field 0  the function: a struct funcode (compiled code, see
              compile.c), a struct prim (a primitive, see prims.h), or
              PARTIAL (see compile.c), all starting with a struct function
     field 1  the closure information, which says that the captured values
              start after the last field: the runtime looks at no other
              field as a value (Hashtbl.hash), as some are C pointers
     then     for code: the values it captured, those of the variables of
              the enclosing functions that it uses (see compile.c);
              for a primitive: the arguments received so far (a C array),
              and their number;
              for a partially applied function (PARTIAL): the closure, the
              arguments of its parameters so far, and those for the
              function it returns (see compile.c)

   The C memory they point to is never freed (see runtime.h). */
enum function_kind { FUNCTION_CODE, FUNCTION_PRIM, FUNCTION_PARTIAL };
struct function { enum function_kind kind; };

/* The first field after the closure information. */
#define CLOSURE_FIELDS 2

/* A new struct function of `size` bytes (zeroed). Functions are in an area
   of their own, which the runtime knows as code (a "code fragment"), as
   it knows bytecode: Marshal then rejects closures as OCaml does
   ("functional value"). */
void *new_function(size_t size);
/* A function value of `n` fields after the closure information (field
   CLOSURE_FIELDS on, to fill: Val_unit until then). */
value make_function(struct function *fn, mlsize_t n);
int is_function(value v);
struct function *closure_function(value v);

/* A parameter of a partially applied closure without an argument yet. */
extern const value MISSING;

/* -- Modules, and __LOC__ ---------------------------------------------------- */

/* A module as an OCaml value (a first-class module): an Abstract_tag
   block pointing to it (one per module). */
struct module;
value module_value(struct module *m);
struct module *value_module(value v);

/* The value of an `external` with a %loc_ primitive and no parameter
   (__FILE__, __LINE__, __LOC__, __MODULE__, __POS__): it stands for the
   location of each of its uses. `kind` is e.g. "LOC". NULL if v is not
   one. */
value loc_prim(const char *kind);
const char *loc_prim_kind(value v);

/* The value of another external without parameters (e.g. `external argv
   : string array = "%sys_argv"`): ocamlc compiles each use as a call of
   the primitive with (), and so does byterun, the primitive `prim` (a
   function value) standing for it. (Sys.argv is not the same in each
   child of server.c.) The primitive of `v`, or 0 if v is not one. */
value prim_at_use(value prim);
value prim_at_use_function(value v);

#endif
