/* See values.h. */

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "values.h"
#include "util.h"

#include <sys/mman.h>
#include <caml/codefrag.h>

void fatal(const char *format, ...)
{
  va_list args;
  va_start(args, format);
  fprintf(stderr, "Fatal error: ");
  vfprintf(stderr, format, args);
  fprintf(stderr, "\n");
  va_end(args);
  exit(2);
}

void fatal_at(struct loc where, const char *format, ...)
{
  va_list args;
  va_start(args, format);
  fprintf(stderr, "Fatal error: ");
  if (where.file != NULL)
    fprintf(stderr, "%s:%ld:%d: ", where.file, where.line, where.col);
  vfprintf(stderr, format, args);
  fprintf(stderr, "\n");
  va_end(args);
  exit(2);
}

/* -- Blocks ------------------------------------------------------------------ */

int is_block(value v)
{
  if (!Is_block(v)) return 0;
  tag_t tag = Tag_val(v);
  if (tag == Double_array_tag) return 1;
  return tag < No_scan_tag && tag != Closure_tag && tag != Infix_tag;
}

int is_float(value v)
{
  return Is_block(v) && Tag_val(v) == Double_tag;
}

int is_string(value v)
{
  return Is_block(v) && Tag_val(v) == String_tag;
}

mlsize_t block_size(value v)
{
  return Wosize_val(v);     /* (64 bits: a float is one word) */
}

value get_field(value b, mlsize_t i)
{
  if (Tag_val(b) == Double_array_tag)
    return caml_copy_double(Double_flat_field(b, i));
  return Field(b, i);
}

/* Fields are assigned directly, without caml_modify: there is no
   collection, so the runtime does not need to know. */
void set_field(value b, mlsize_t i, value v)
{
  if (Tag_val(b) == Double_array_tag)
    Store_double_flat_field(b, i, Double_val(v));
  else
    Field(b, i) = v;
}

value make_block(tag_t tag, mlsize_t size, value *fields)
{
  if (size == 0) return Atom(tag);
  value b = caml_alloc(size, tag);
  for (mlsize_t i = 0; i < size; i++) set_field(b, i, fields[i]);
  return b;
}

value make_array(mlsize_t size, value *values)
{
  if (size > 0 && is_float(values[0]))
    return make_block(Double_array_tag, size, values);
  return make_block(0, size, values);
}

value ocaml_string(const char *s)
{
  return caml_copy_string(s);
}

value ocaml_bytes(const char *s, size_t length)
{
  value v = caml_alloc_string(length);
  memcpy(Bytes_val(v), s, length);
  return v;
}

/* Blocks never move: their address identifies them. */
static struct ptrmap *record_types;

struct record_type *record_type_of(value block)
{
  void *r;
  if (record_types == NULL || !ptrmap_get(record_types, (void *) block, &r))
    return NULL;
  return r;
}

void set_record_type(value block, struct record_type *r)
{
  if (record_types == NULL) record_types = new_ptrmap();
  ptrmap_set(record_types, (void *) block, r);
}

/* -- Exceptions -------------------------------------------------------------- */

value exception_slot(const char *name)
{
  value slot = caml_alloc_small(2, Object_tag);
  Field(slot, 0) = Val_unit;
  Field(slot, 1) = Val_unit;
  Field(slot, 0) = ocaml_string(name);
  Field(slot, 1) = caml_fresh_oo_id(Val_unit);
  return slot;
}

const char *predefined_names[N_PREDEFINED] = {
  "Out_of_memory", "Sys_error", "Failure", "Invalid_argument",
  "End_of_file", "Division_by_zero", "Not_found", "Match_failure",
  "Stack_overflow", "Sys_blocked_io", "Assert_failure",
  "Undefined_recursive_module", "Todo"
};
const int predefined_arities[N_PREDEFINED] = {
  0, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1, 1, 1
};

/* The runtime has all of them but Todo (see runtime.c): the exceptions
   the primitives raise are then those the program matches. */
value predefined_slot(enum predefined e)
{
  static value todo = 0;
  if (e != EXN_TODO) return predefined_exception(e);
  if (todo == 0) {
    todo = caml_alloc_small(2, Object_tag);
    Field(todo, 0) = Val_unit;
    Field(todo, 1) = Val_long(-1 - EXN_TODO);
    Field(todo, 0) = ocaml_string("Todo");
  }
  return todo;
}

void raise_exception(value exn)
{
  caml_raise(exn);
}

void raise_predefined(enum predefined e, value arg)
{
  value fields[2] = {predefined_slot(e), arg};
  raise_exception(make_block(0, 2, fields));
}

void raise_location(enum predefined e, struct loc loc)
{
  value fields[3] = {
    ocaml_string(loc.file), Val_long(loc.line), Val_long(loc.col)
  };
  raise_predefined(e, make_block(0, 3, fields));
}

/* -- Functions --------------------------------------------------------------- */

/* The area of functions: reserved (only used as it is touched). */
#define FUNCTION_AREA ((size_t) 1 << 32)
static char *function_area, *function_next;

void *new_function(size_t size)
{
  if (function_area == NULL) {
    function_area = mmap(NULL, FUNCTION_AREA, PROT_READ | PROT_WRITE,
                         MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (function_area == MAP_FAILED) fatal("cannot reserve memory");
    function_next = function_area;
    caml_register_code_fragment(function_area, function_area + FUNCTION_AREA,
                                DIGEST_IGNORE, NULL);
  }
  size = (size + 15) & ~(size_t) 15;
  if (function_next + size > function_area + FUNCTION_AREA)
    fatal("too many functions");
  void *p = function_next;
  function_next += size;
  return p;
}

value make_closure(struct function *fn, void *field2, void *field3,
                   void *field4)
{
  value v = caml_alloc_small(CLOSURE_SIZE, Closure_tag);
  Field(v, 0) = (value) fn;
  Field(v, 1) = Make_closinfo(0, CLOSURE_SIZE);
  Field(v, 2) = (value) field2;
  Field(v, 3) = (value) field3;
  Field(v, 4) = (value) field4;
  return v;
}

int is_function(value v)
{
  return Is_block(v) && Tag_val(v) == Closure_tag;
}

struct function *closure_function(value v)
{
  return (struct function *) Field(v, 0);
}

/* A block of its own, so that it is a value like the others. */
static value missing_block[2] = { Make_header(1, Abstract_tag, 0), 0 };
const value MISSING = (value) &missing_block[1];

/* -- Modules, and __LOC__ ---------------------------------------------------- */

/* Abstract blocks: [magic; C pointer], the magic number telling them
   apart. */
static const int module_magic, loc_prim_magic, prim_at_use_magic;

static value abstract_pair(const void *magic, const void *p)
{
  value v = caml_alloc_small(2, Abstract_tag);
  Field(v, 0) = (value) magic;
  Field(v, 1) = (value) p;
  return v;
}

static int has_magic(value v, const void *magic)
{
  return Is_block(v) && Tag_val(v) == Abstract_tag && Wosize_val(v) == 2
    && Field(v, 0) == (value) magic;
}

/* (One value per module, for physical equality.) */
static struct ptrmap *module_values;

value module_value(struct module *m)
{
  void *v;
  if (module_values == NULL) module_values = new_ptrmap();
  if (!ptrmap_get(module_values, m, &v)) {
    v = (void *) abstract_pair(&module_magic, m);
    ptrmap_set(module_values, m, v);
  }
  return (value) v;
}

struct module *value_module(value v)
{
  if (!has_magic(v, &module_magic)) fatal("a module was expected");
  return (struct module *) Field(v, 1);
}

value loc_prim(const char *kind)
{
  return abstract_pair(&loc_prim_magic, kind);
}

const char *loc_prim_kind(value v)
{
  return has_magic(v, &loc_prim_magic) ? (const char *) Field(v, 1) : NULL;
}

value prim_at_use(value prim)
{
  return abstract_pair(&prim_at_use_magic, (void *) prim);
}

value prim_at_use_function(value v)
{
  return has_magic(v, &prim_at_use_magic) ? Field(v, 1) : 0;
}
