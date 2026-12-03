/* The primitives that the compiler translates itself ("%addint", "%field0",
   ...: lambda/translprim.ml, then bytecode instructions), as opposed to
   the functions of the C runtime: a translation of camlpyrun/translprim.py.
   Where the bytecode compiler turns one into a call to the runtime
   (%array_safe_get is caml_array_get, %int32_add is caml_int32_add...), so
   do we; the others are written here, as the bytecode interpreter
   (runtime/interp.c) does them.

   %sequand and %sequor are special-cased by the evaluator when fully
   applied (the second argument is evaluated only if needed), and so are
   %apply and %revapply (for their evaluation order): see compile.c.

   Also here: looking up and calling primitives (see prims.h). */

#include <math.h>
#include <string.h>

#include "prims.h"
#include "compile.h"
#include "util.h"

/* -- Integers ---------------------------------------------------------------- */

/* (Tagged arithmetic wraps around, as in OCaml: we compile with -fwrapv.) */
static value addint(value *a) { return Val_long(Long_val(a[0]) + Long_val(a[1])); }
static value subint(value *a) { return Val_long(Long_val(a[0]) - Long_val(a[1])); }
static value mulint(value *a) { return Val_long(Long_val(a[0]) * Long_val(a[1])); }
static value negint(value *a) { return Val_long(-Long_val(a[0])); }
static value succint(value *a) { return Val_long(Long_val(a[0]) + 1); }
static value predint(value *a) { return Val_long(Long_val(a[0]) - 1); }
static value andint(value *a) { return a[0] & a[1]; }
static value orint(value *a) { return a[0] | a[1]; }
static value xorint(value *a) { return (a[0] ^ a[1]) | 1; }

/* Division rounding toward zero, and remainder with the sign of the
   dividend, as in C. */
static value divint(value *a)
{
  intnat d = Long_val(a[1]);
  if (d == 0) caml_raise_zero_divide();
  return Val_long(Long_val(a[0]) / d);
}

static value modint(value *a)
{
  intnat d = Long_val(a[1]);
  if (d == 0) caml_raise_zero_divide();
  return Val_long(Long_val(a[0]) % d);
}

/* Shifts, on the tagged values, as interp.c does. */
static value lslint(value *a)
{
  return (value) ((((intnat) a[0] - 1) << Long_val(a[1])) + 1);
}

static value lsrint(value *a)
{
  return (value) ((((uintnat) a[0]) >> Long_val(a[1])) | 1);
}

static value asrint(value *a)
{
  return (value) ((((intnat) a[0]) >> Long_val(a[1])) | 1);
}

/* -- Floats ------------------------------------------------------------------ */

static value float_value(double d) { return caml_copy_double(d); }

static value addfloat(value *a) { return float_value(Double_val(a[0]) + Double_val(a[1])); }
static value subfloat(value *a) { return float_value(Double_val(a[0]) - Double_val(a[1])); }
static value mulfloat(value *a) { return float_value(Double_val(a[0]) * Double_val(a[1])); }
static value divfloat(value *a) { return float_value(Double_val(a[0]) / Double_val(a[1])); }
static value negfloat(value *a) { return float_value(-Double_val(a[0])); }
static value absfloat(value *a) { return float_value(fabs(Double_val(a[0]))); }
static value floatofint(value *a) { return float_value((double) Long_val(a[0])); }
static value intoffloat(value *a) { return Val_long((intnat) Double_val(a[0])); }

/* -- Comparisons, booleans --------------------------------------------------- */

static value eq(value *a) { return Val_bool(a[0] == a[1]); }
static value noteq(value *a) { return Val_bool(a[0] != a[1]); }
static value boolnot(value *a) { return Val_bool(!Bool_val(a[0])); }
static value sequand(value *a) { return Val_bool(Bool_val(a[0]) && Bool_val(a[1])); }
static value sequor(value *a) { return Val_bool(Bool_val(a[0]) || Bool_val(a[1])); }

/* -- Blocks, strings, arrays ------------------------------------------------- */

static void check_index(mlsize_t size, value i)
{
  if (Long_val(i) < 0 || (uintnat) Long_val(i) >= size)
    caml_array_bound_error();
}

static value field0(value *a) { return get_field(a[0], 0); }
static value field1(value *a) { return get_field(a[0], 1); }
static value makemutable(value *a) { return make_block(0, 1, a); }
static value setfield0(value *a) { set_field(a[0], 0, a[1]); return Val_unit; }
static value incr(value *a) { Field(a[0], 0) = Val_long(Long_val(Field(a[0], 0)) + 1); return Val_unit; }
static value decr(value *a) { Field(a[0], 0) = Val_long(Long_val(Field(a[0], 0)) - 1); return Val_unit; }
static value obj_is_int(value *a) { return Val_bool(Is_long(a[0])); }
static value obj_field(value *a) { return get_field(a[0], Long_val(a[1])); }
static value obj_size(value *a) { return Val_long(Wosize_val(a[0])); }
static value obj_set_field(value *a) { set_field(a[0], Long_val(a[1]), a[2]); return Val_unit; }
static value array_length(value *a) { return Val_long(Wosize_val(a[0])); }
static value array_unsafe_get(value *a) { return get_field(a[0], Long_val(a[1])); }
static value array_unsafe_set(value *a) { set_field(a[0], Long_val(a[1]), a[2]); return Val_unit; }
static value string_length(value *a) { return Val_long(caml_string_length(a[0])); }
static value string_unsafe_get(value *a) { return Val_int(Byte_u(a[0], Long_val(a[1]))); }
static value bytes_unsafe_set(value *a) { Byte_u(a[0], Long_val(a[1])) = Int_val(a[2]); return Val_unit; }

/* -- Exceptions, application ------------------------------------------------- */

static value raise_(value *a) { raise_exception(a[0]); }

/* Fun.todo () (%todo, OCaml >= 5.6): raises Todo (file, line) of the call.
   The location is not known here ("", line 0); the compiler does not call
   it. */
static value todo(value *a)
{
  value fields[2] = { ocaml_string(""), Val_long(0) };
  raise_predefined(EXN_TODO, make_block(0, 2, fields));
}

static value apply_(value *a) { return apply(a[0], 1, &a[1], NULL); }
static value revapply(value *a) { return apply(a[1], 1, &a[0], NULL); }
static value lazy_force_(value *a) { return lazy_force(a[0]); }

/* -- Atomics (one domain: plain operations) ---------------------------------- */

static value prim_atomic_load(value *a) { return Field(a[0], 0); }

static value prim_atomic_exchange(value *a)
{
  value old = Field(a[0], 0);
  Field(a[0], 0) = a[1];
  return old;
}

static value prim_atomic_cas(value *a)
{
  if (Field(a[0], 0) != a[1]) return Val_false;
  Field(a[0], 0) = a[2];
  return Val_true;
}

static value prim_atomic_fetch_add(value *a)
{
  value old = Field(a[0], 0);
  Field(a[0], 0) = Val_long(Long_val(old) + Long_val(a[1]));
  return old;
}

/* [%atomic.loc r.f] is [r; index of f]. */
#define LOC_BLOCK(loc) Field(loc, 0)
#define LOC_INDEX(loc) Long_val(Field(loc, 1))

static value atomic_load_loc(value *a)
{
  return Field(LOC_BLOCK(a[0]), LOC_INDEX(a[0]));
}

static value atomic_exchange_loc(value *a)
{
  value old = Field(LOC_BLOCK(a[0]), LOC_INDEX(a[0]));
  Field(LOC_BLOCK(a[0]), LOC_INDEX(a[0])) = a[1];
  return old;
}

static value atomic_cas_loc(value *a)
{
  if (Field(LOC_BLOCK(a[0]), LOC_INDEX(a[0])) != a[1]) return Val_false;
  Field(LOC_BLOCK(a[0]), LOC_INDEX(a[0])) = a[2];
  return Val_true;
}

static value atomic_fetch_add_loc(value *a)
{
  value old = Field(LOC_BLOCK(a[0]), LOC_INDEX(a[0]));
  Field(LOC_BLOCK(a[0]), LOC_INDEX(a[0])) =
    Val_long(Long_val(old) + Long_val(a[1]));
  return old;
}

/* (OCaml >= 5.6: Atomic.Array; the location of a.(i)) */
static value atomic_unsafe_index(value *a) { return make_block(0, 2, a); }

static value check_array_bound(value *a)
{
  check_index(Wosize_val(a[0]), a[1]);
  return Val_unit;
}

/* -- Constants of the platform (a 64-bit Unix, bytecode) --------------------- */

static value word_size(value *a) { return Val_long(64); }
static value int_size(value *a) { return Val_long(63); }
static value max_wosize(value *a) { return Val_long(((intnat) 1 << 54) - 1); }
static value zero(value *a) { return Val_long(0); }
static value one(value *a) { return Val_long(1); }      /* Bytecode, Unix */

static value identity(value *a) { return a[0]; }
static value ignore(value *a) { return Val_unit; }

/* -- The table --------------------------------------------------------------- */

/* Each % primitive: its arity, and either its function here, or the
   function of the runtime that the bytecode compiler calls for it. */
static const struct {
  const char *name;
  int arity;
  value (*fn)(value *);
  const char *runtime;
  enum prim_special special;
} TRANSLATED[] = {
  /* Integers */
  {"%addint", 2, addint}, {"%subint", 2, subint}, {"%mulint", 2, mulint},
  {"%divint", 2, divint}, {"%modint", 2, modint}, {"%negint", 1, negint},
  {"%andint", 2, andint}, {"%orint", 2, orint}, {"%xorint", 2, xorint},
  {"%lslint", 2, lslint}, {"%lsrint", 2, lsrint}, {"%asrint", 2, asrint},
  {"%succint", 1, succint}, {"%predint", 1, predint},
  /* Floats */
  {"%addfloat", 2, addfloat}, {"%subfloat", 2, subfloat},
  {"%mulfloat", 2, mulfloat}, {"%divfloat", 2, divfloat},
  {"%negfloat", 1, negfloat}, {"%absfloat", 1, absfloat},
  {"%floatofint", 1, floatofint}, {"%intoffloat", 1, intoffloat},
  /* Comparisons */
  {"%equal", 2, NULL, "caml_equal"},
  {"%notequal", 2, NULL, "caml_notequal"},
  {"%lessthan", 2, NULL, "caml_lessthan"},
  {"%lessequal", 2, NULL, "caml_lessequal"},
  {"%greaterthan", 2, NULL, "caml_greaterthan"},
  {"%greaterequal", 2, NULL, "caml_greaterequal"},
  {"%compare", 2, NULL, "caml_compare"},
  {"%eq", 2, eq}, {"%noteq", 2, noteq},
  /* Booleans */
  {"%boolnot", 1, boolnot},
  {"%sequand", 2, sequand, NULL, PRIM_SEQUAND},
  {"%sequor", 2, sequor, NULL, PRIM_SEQUOR},
  /* Blocks */
  {"%field0", 1, field0}, {"%field1", 1, field1},
  {"%makemutable", 1, makemutable}, {"%setfield0", 2, setfield0},
  {"%incr", 1, incr}, {"%decr", 1, decr},
  {"%obj_is_int", 1, obj_is_int}, {"%obj_field", 2, obj_field},
  {"%obj_size", 1, obj_size}, {"%obj_set_field", 3, obj_set_field},
  /* Arrays */
  {"%array_length", 1, array_length},
  {"%array_safe_get", 2, NULL, "caml_array_get"},
  {"%array_safe_set", 3, NULL, "caml_array_set"},
  {"%array_unsafe_get", 2, array_unsafe_get},
  {"%array_unsafe_set", 3, array_unsafe_set},
  {"%floatarray_length", 1, array_length},
  {"%floatarray_safe_get", 2, NULL, "caml_floatarray_get"},
  {"%floatarray_safe_set", 3, NULL, "caml_floatarray_set"},
  {"%floatarray_unsafe_get", 2, array_unsafe_get},
  {"%floatarray_unsafe_set", 3, array_unsafe_set},
  /* Strings and bytes */
  {"%string_length", 1, string_length},
  {"%string_safe_get", 2, NULL, "caml_string_get"},
  {"%string_unsafe_get", 2, string_unsafe_get},
  {"%bytes_length", 1, string_length},
  {"%bytes_safe_get", 2, NULL, "caml_bytes_get"},
  {"%bytes_safe_set", 3, NULL, "caml_bytes_set"},
  {"%bytes_unsafe_get", 2, string_unsafe_get},
  {"%bytes_unsafe_set", 3, bytes_unsafe_set},
  {"%bytes_to_string", 1, identity},        /* no copy, as in OCaml */
  {"%bytes_of_string", 1, identity},
  /* Binary access to strings and bytes */
  {"%caml_string_get16", 2, NULL, "caml_string_get16"},
  {"%caml_string_get16u", 2, NULL, "caml_string_get16"},
  {"%caml_string_get32", 2, NULL, "caml_string_get32"},
  {"%caml_string_get32u", 2, NULL, "caml_string_get32"},
  {"%caml_string_get64", 2, NULL, "caml_string_get64"},
  {"%caml_string_get64u", 2, NULL, "caml_string_get64"},
  {"%caml_bytes_get16", 2, NULL, "caml_bytes_get16"},
  {"%caml_bytes_get16u", 2, NULL, "caml_bytes_get16"},
  {"%caml_bytes_get32", 2, NULL, "caml_bytes_get32"},
  {"%caml_bytes_get32u", 2, NULL, "caml_bytes_get32"},
  {"%caml_bytes_get64", 2, NULL, "caml_bytes_get64"},
  {"%caml_bytes_get64u", 2, NULL, "caml_bytes_get64"},
  {"%caml_bytes_set16", 3, NULL, "caml_bytes_set16"},
  {"%caml_bytes_set16u", 3, NULL, "caml_bytes_set16"},
  {"%caml_bytes_set32", 3, NULL, "caml_bytes_set32"},
  {"%caml_bytes_set32u", 3, NULL, "caml_bytes_set32"},
  {"%caml_bytes_set64", 3, NULL, "caml_bytes_set64"},
  {"%caml_bytes_set64u", 3, NULL, "caml_bytes_set64"},
  {"%bswap16", 1, NULL, "caml_bswap16"},
  {"%bswap_int32", 1, NULL, "caml_int32_bswap"},
  {"%bswap_int64", 1, NULL, "caml_int64_bswap"},
  {"%bswap_native", 1, NULL, "caml_nativeint_bswap"},
  /* Bigarrays */
  {"%caml_ba_ref_1", 2, NULL, "caml_ba_get_1"},
  {"%caml_ba_unsafe_ref_1", 2, NULL, "caml_ba_get_1"},
  {"%caml_ba_ref_2", 3, NULL, "caml_ba_get_2"},
  {"%caml_ba_unsafe_ref_2", 3, NULL, "caml_ba_get_2"},
  {"%caml_ba_ref_3", 4, NULL, "caml_ba_get_3"},
  {"%caml_ba_unsafe_ref_3", 4, NULL, "caml_ba_get_3"},
  {"%caml_ba_set_1", 3, NULL, "caml_ba_set_1"},
  {"%caml_ba_unsafe_set_1", 3, NULL, "caml_ba_set_1"},
  {"%caml_ba_set_2", 4, NULL, "caml_ba_set_2"},
  {"%caml_ba_unsafe_set_2", 4, NULL, "caml_ba_set_2"},
  {"%caml_ba_set_3", 5, NULL, "caml_ba_set_3"},
  {"%caml_ba_unsafe_set_3", 5, NULL, "caml_ba_set_3"},
  {"%caml_ba_dim_1", 1, NULL, "caml_ba_dim_1"},
  {"%caml_ba_dim_2", 1, NULL, "caml_ba_dim_2"},
  {"%caml_ba_dim_3", 1, NULL, "caml_ba_dim_3"},
  /* Lazy values */
  {"%lazy_force", 1, lazy_force_},
  /* Exceptions */
  {"%raise", 1, raise_}, {"%todo", 1, todo}, {"%reraise", 1, raise_},
  {"%raise_notrace", 1, raise_}, {"%raise_with_backtrace", 2, raise_},
  /* Application */
  {"%apply", 2, apply_, NULL, PRIM_APPLY},
  {"%revapply", 2, revapply, NULL, PRIM_REVAPPLY},
  /* Atomics, domains */
  {"%atomic_load", 1, prim_atomic_load},
  {"%atomic_exchange", 2, prim_atomic_exchange},
  {"%atomic_cas", 3, prim_atomic_cas},
  {"%atomic_fetch_add", 2, prim_atomic_fetch_add},
  {"%atomic_load_loc", 1, atomic_load_loc},
  {"%atomic_exchange_loc", 2, atomic_exchange_loc},
  {"%atomic_cas_loc", 3, atomic_cas_loc},
  {"%atomic_fetch_add_loc", 2, atomic_fetch_add_loc},
  {"%atomic_unsafe_index", 2, atomic_unsafe_index},
  {"%check_array_bound", 2, check_array_bound},
  {"%dls_get", 1, NULL, "caml_domain_dls_get"},
  {"%poll", 1, ignore},
  /* The system */
  {"%sys_argv", 1, NULL, "caml_sys_argv"},
  {"%standard_library_default", 1, NULL,
   "caml_sys_const_standard_library_default"},
  {"%word_size", 1, word_size}, {"%int_size", 1, int_size},
  {"%max_wosize", 1, max_wosize}, {"%big_endian", 1, zero},
  {"%ostype_unix", 1, one}, {"%ostype_win32", 1, zero},
  {"%ostype_cygwin", 1, zero}, {"%backend_type", 1, one},
  /* Misc */
  {"%identity", 1, identity}, {"%opaque", 1, identity},
  {"%ignore", 1, ignore},
  {NULL}
};

/* int32, int64, nativeint: %int32_add, %int64_of_int32... are the
   runtime's caml_int32_add, caml_int64_of_int32... (the bytecode compiler
   calls them). */
static const struct { const char *suffix, *runtime; int arity; } BOXED[] = {
  {"add", "add", 2}, {"sub", "sub", 2}, {"mul", "mul", 2},
  {"div", "div", 2}, {"mod", "mod", 2}, {"neg", "neg", 1},
  {"and", "and", 2}, {"or", "or", 2}, {"xor", "xor", 2},
  {"lsl", "shift_left", 2}, {"lsr", "shift_right_unsigned", 2},
  {"asr", "shift_right", 2}, {"of_int", "of_int", 1},
  {"to_int", "to_int", 1}, {"of_float", "of_float", 1},
  {"to_float", "to_float", 1},
  {NULL}
};
static const char *BOXED_TYPES[] = { "int32", "int64", "nativeint", NULL };

/* Conversions between them: the runtime has each in one direction. */
static const struct { const char *name, *runtime; } CONVERSIONS[] = {
  {"%int64_of_int32", "caml_int64_of_int32"},
  {"%int32_to_int64", "caml_int64_of_int32"},
  {"%int64_to_int32", "caml_int64_to_int32"},
  {"%int32_of_int64", "caml_int64_to_int32"},
  {"%int64_of_nativeint", "caml_int64_of_nativeint"},
  {"%nativeint_to_int64", "caml_int64_of_nativeint"},
  {"%int64_to_nativeint", "caml_int64_to_nativeint"},
  {"%nativeint_of_int64", "caml_int64_to_nativeint"},
  {"%nativeint_of_int32", "caml_nativeint_of_int32"},
  {"%int32_to_nativeint", "caml_nativeint_of_int32"},
  {"%nativeint_to_int32", "caml_nativeint_to_int32"},
  {"%int32_of_nativeint", "caml_nativeint_to_int32"},
  {NULL}
};

/* The runtime function for %T_op or a conversion, or NULL. */
static const char *boxed_primitive(const char *name, int *arity)
{
  *arity = 1;
  for (int i = 0; CONVERSIONS[i].name != NULL; i++)
    if (strcmp(name, CONVERSIONS[i].name) == 0) return CONVERSIONS[i].runtime;
  for (int t = 0; BOXED_TYPES[t] != NULL; t++) {
    const char *type = BOXED_TYPES[t];
    size_t n = strlen(type);
    if (name[0] != '%' || strncmp(name + 1, type, n) != 0 || name[n + 1] != '_')
      continue;
    for (int i = 0; BOXED[i].suffix != NULL; i++)
      if (strcmp(name + n + 2, BOXED[i].suffix) == 0) {
        *arity = BOXED[i].arity;
        return concat(concat(concat("caml_", type), "_"), BOXED[i].runtime);
      }
  }
  return NULL;
}

int translated_primitive(const char *name, int *arity,
                         value (**fn)(value *), c_primitive *c_fn,
                         enum prim_special *special)
{
  *fn = NULL;
  *c_fn = NULL;
  *special = PRIM_ORDINARY;
  for (int i = 0; TRANSLATED[i].name != NULL; i++)
    if (strcmp(TRANSLATED[i].name, name) == 0) {
      *arity = TRANSLATED[i].arity;
      *fn = TRANSLATED[i].fn;
      *special = TRANSLATED[i].special;
      if (TRANSLATED[i].runtime != NULL) {
        *c_fn = find_primitive(TRANSLATED[i].runtime);
        if (*c_fn == NULL) return 0;
      }
      return 1;
    }
  const char *runtime = boxed_primitive(name, arity);
  if (runtime != NULL) {
    *c_fn = find_primitive(runtime);
    return *c_fn != NULL;
  }
  return 0;
}

/* -- Looking up and calling primitives --------------------------------------- */

value lookup_primitive(const char *name, int arity)
{
  struct prim *p = new_function(sizeof *p);
  p->header.kind = FUNCTION_PRIM;
  p->name = name;
  p->arity = arity;
  if (name[0] == '%') {
    int table_arity;
    if (!translated_primitive(name, &table_arity, &p->fn, &p->c_fn,
                              &p->special))
      p->error = concat(concat("primitive ", name), " is not implemented");
    else if (table_arity != arity) {
      /* Only an error if called: e.g. bigarray.ml declares primitives
         with dummy types, just so that they are linked. */
      p->error = concat(concat("primitive ", name), " has another arity");
      p->special = PRIM_ORDINARY;
    }
  } else {
    p->c_fn = find_primitive(name);
    if (p->c_fn == NULL)
      p->error = concat(concat("primitive ", name), " is not implemented");
  }
  value f = make_function(&p->header, 2);
  Field(f, CLOSURE_FIELDS) = (value) NULL;      /* (no arguments yet) */
  Field(f, CLOSURE_FIELDS + 1) = 0;
  return f;
}

value call_prim(struct prim *p, value *args)
{
  if (p->error != NULL) fatal("%s", p->error);
  if (p->fn != NULL) return p->fn(args);
  return call_primitive(p->c_fn, p->arity, args);
}

/* -- Lazy values ------------------------------------------------------------- */

value force_lazy_block, fmt_ebb_of_string;

/* A primitive of two arguments that raises the first one: given the
   exception, a function that raises it when applied (see lazy_force). */
static value raise_first(value *a) { raise_exception(a[0]); }


/* As compiled by ocamlc, a forward block gives its value, and a lazy block
   is forced by CamlinternalLazy.force_lazy_block. If CamlinternalLazy is
   not loaded (a program that uses `lazy` without naming Lazy: ocamlc links
   it, but deps.c only sees module names), we do what it does: a forced
   value becomes a Forward block; if forcing raises an exception, forcing
   again raises it again; forcing a value during its own forcing raises
   Undefined. */
value lazy_force(value v)
{
  if (!Is_block(v)) return v;
  tag_t tag = Tag_val(v);
  if (tag == Forward_tag) return Field(v, 0);
  if (force_lazy_block != 0 && (tag == Lazy_tag || tag == Forcing_tag))
    return apply(force_lazy_block, 1, &v, NULL);
  if (tag == Forcing_tag) {
    static value undefined = 0;
    if (undefined == 0) {
      /* (an id of its own: it is not one of the program's) */
      undefined = caml_alloc_small(2, Object_tag);
      Field(undefined, 0) = Val_unit;
      Field(undefined, 1) = Val_long(-1000);
      Field(undefined, 0) = ocaml_string("CamlinternalLazy.Undefined");
    }
    raise_exception(undefined);
  }
  if (tag != Lazy_tag) return v;
  Tag_val(v) = Forcing_tag;
  value closure = Field(v, 0);
  Field(v, 0) = Val_unit;
  value unit = Val_unit;
  struct handler h;
  if (TRY(h)) {
    value result = apply(closure, 1, &unit, NULL);
    end_try(&h);
    Field(v, 0) = result;
    Tag_val(v) = Forward_tag;
    return result;
  }
  end_try(&h);
  value *args = xmalloc(sizeof(value));
  args[0] = h.exn;
  struct prim *raise = new_function(sizeof *raise);
  raise->header.kind = FUNCTION_PRIM;
  raise->name = "raise";
  raise->arity = 2;
  raise->fn = raise_first;
  value raiser = make_function(&raise->header, 2);
  Field(raiser, CLOSURE_FIELDS) = (value) args;
  Field(raiser, CLOSURE_FIELDS + 1) = (value) 1;
  Field(v, 0) = raiser;
  Tag_val(v) = Lazy_tag;
  raise_exception(h.exn);
}
