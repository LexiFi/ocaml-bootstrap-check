/* Environments, and the declarations of types they hold: a translation of
   camlpyrun/env.py (see its docstring).

   An environment maps names to what they denote, in several namespaces:
   values (OCaml values), and, distinguished by a prefix of the key,
   constructors (struct constructor), record fields (struct field), types
   (struct type_info), modules and module types (struct module, see
   modules.h). It is a chain of frames, one per item of a structure (or
   `let open`, `let module`...), looked up innermost first, the compilation
   units last (see driver.c).

   The entries of a frame are untyped pointers (an OCaml value is cast to
   one): the prefix of the key says what they are. */

#ifndef BYTERUN_ENV_H
#define BYTERUN_ENV_H

#include "values.h"
#include "util.h"

/* Namespaces other than values are distinguished by a prefix of the key.
   (Prefixes contain a space, so they can't clash with identifiers.) */
#define CONSTRUCTOR "constructor "
#define FIELD "field "
#define MODULE "module "
#define MODTYPE "modtype "
#define TYPE "type "
/* Exceptions are also bound in this namespace, where types declared after
   them (with a constructor of the same name) do not hide them: for
   interfaces (see modules.c, coerce). */
#define EXCEPTION "exception "

/* `key` begins with the namespace prefix `ns`. */
int has_prefix(const char *key, const char *ns);

/* An environment: a frame of entries (`vars`) and its parent. The frame of
   an item of a structure, once evaluated, has a `cache` of what is found
   beyond it (see modules.c, eval_items): the frames it chains to do not
   change any more. */
struct env {
  struct table *vars;
  struct env *parent;
  struct table *cache;
};

struct env *new_env(struct table *vars, struct env *parent);

/* The entry `key` (with its prefix): 1 and *result if found, else 0. */
int env_find(struct env *env, const char *key, void **result);
/* The same, or a fatal error "Unbound value". */
void *env_lookup(struct env *env, const char *key);
/* Look up `name` (possibly qualified: "M.N.x") in a namespace: 0 if it
   (or a module of the path) is unbound. */
int env_find_in(struct env *env, const char *ns, const char *name,
                void **result);
void *env_lookup_in(struct env *env, const char *ns, const char *name);

/* The module `M.N...` given as a sequence of names: NULL if unbound, or a
   fatal error. */
struct module *find_module_path(struct env *env, const char **names, int n);
struct module *module_path(struct env *env, const char **names, int n);
/* The component `ns name` of a module: 0 if it has none. */
int find_component(struct module *m, const char *ns, const char *name,
                   void **result);
void *lookup_component(struct module *m, const char *ns, const char *name);

/* `module M = N.P`: as in OCaml with -no-alias-deps (as the standard
   library is compiled), the path is only looked up when M is used (e.g.
   stdlib.ml has aliases to all the units of the standard library, most of
   which are usually not linked). */
struct module *module_alias(struct strings *names, struct env *env);

/* -- Declarations: types, constructors, records ------------------------------ */

struct type_info;
struct record_type;

/* What the expected type of a constructor is, when known (see
   disambiguate.h): the names of the other constructors of its type; the
   type itself; or that it is an exception. Hints are compared by address:
   each is made once (by a pattern, for its siblings; by a type, for its
   constructor names). */
enum hint_kind { HINT_NAMES, HINT_TYPE, HINT_EXCEPTION };
struct hint {
  enum hint_kind kind;
  struct strings names;         /* HINT_NAMES */
  struct type_info *type;       /* HINT_TYPE */
};
extern struct hint EXCEPTION_HINT;

/* A constructor of a variant type. A constant constructor (arity 0) is the
   int `tag`; the others a block with that tag and one field per argument.
   Constant and non-constant constructors of a type are numbered
   separately, in the order of the type definition: for `type 'a option =
   None | Some of 'a`, None is 0 and Some has tag 0.

   For a constructor with an inline record argument (`C of { ... }`),
   `record` is its record type: the fields are those of the block.

   Exceptions and other constructors of extensible types have a `slot`
   (see values.h) instead of a tag: a constant one is its slot, the others
   [slot; arg1; ...; argn].

   The only constructor (with a single argument) of a type declared
   [@@unboxed] is represented by its argument (`unboxed`). */
struct constructor {
  const char *name;
  long tag;
  int arity;
  struct record_type *record;
  value slot;                   /* 0: none */
  int unboxed;
  struct type_info *type_info;  /* for variant types */
  int n_arg_types;              /* -1: unknown */
  struct strings **arg_types;   /* paths of the types of the arguments */
  struct env *env;              /* where arg_types are looked up */
  const char *origin;           /* the file declaring it (no extension) */
};

/* A record type: its fields in order. Records are blocks with tag 0 and
   one field per record field, in the order of the definition. (Inline
   records of extension constructors are stored after the slot, hence
   `offset`.)

   As in OCaml, a record whose fields are all floats is a float array, and
   a record with a single field declared [@@unboxed] is the value of its
   field. */
struct record_type {
  int n;                        /* the number of fields */
  const char **names;
  int *mutable_;
  struct strings **type_paths;
  struct env *env;              /* where the field types are looked up */
  struct table *positions;      /* name -> index in the block (as a long) */
  int offset;
  int float_;
  int unboxed;
};

/* The number of fields of the blocks of a record type. */
int record_size(struct record_type *r);
/* The index of the field `name` (possibly qualified: "M.f") in the block,
   or -1. */
int field_position(struct record_type *r, const char *name);
/* The same, or a fatal error. */
int field_index(struct record_type *r, const char *name);
/* Does the record type have a field `name` (unqualified)? */
int has_field(struct record_type *r, const char *name);
/* The type of a field, if known (else NULL). */
struct type_info *field_type(struct record_type *r, const char *name);

/* A record field: its record type and position. */
struct field {
  struct record_type *record;
  int index;
};

/* What we know of a type t (in the TYPE namespace): its constructors, if
   it is a variant type (to disambiguate constructor names); for `#t`
   patterns, the polymorphic variant tags it has directly, and the types
   it includes or is an abbreviation of (paths looked up in `env`). */
struct type_info {
  const char *name;
  struct record_type *record;           /* of a record type */
  struct table *constructors;           /* name -> struct constructor */
  struct strings tags;
  int n_includes;
  struct strings **includes;
  struct env *env;
  struct hint name_set;                 /* see constructor_names */
  int name_set_made;
  struct hint as_hint;                  /* HINT_TYPE, itself */
};

/* The names of its constructors (once declared), as a hint. */
struct hint *constructor_names(struct type_info *t);
/* The type itself, or the one it abbreviates. */
struct type_info *resolve_type(struct type_info *t);
/* Is the polymorphic variant tag (its hash) one of the type's? */
int type_has_tag(struct type_info *t, value tag);

/* All the constructors and fields declared so far, by name: lists
   (struct pointers *) of struct constructor and struct field (see
   disambiguate.h). */
extern struct table *ALL_CONSTRUCTORS, *ALL_FIELDS;
/* Incremented when a constructor is added to ALL_CONSTRUCTORS (see
   disambiguate.c, node_constructor). */
extern long GENERATION;
struct pointers *all_named(struct table *registry, const char *name);

/* Bring the constructors and fields of type declarations (TypeDecl nodes)
   in scope; return the new environment. `path`: that of the structure
   declaring them (e.g. "Clflags.Compiler_pass"), if known. */
struct env *declare_types(struct list *decls, struct env *env,
                          const char *path);
/* Exceptions and `type t += ...` (ConstructorDecl nodes): each constructor
   gets a fresh slot, named after its full path (e.g. "Foo.Not_here") if
   `path` is given (as for items of a structure), else after its name (as
   for `let exception`). */
struct env *declare_extension_constructors(struct list *decls,
                                           struct env *env, const char *path);

/* The initial environment of a program linked with the real standard
   library: the predefined constructors (Predef in the compiler), then the
   compilation units (`units`: MODULE + name -> module). */
struct env *predefined_env(struct table *units);

/* The name after the last dot: "M.N.x" -> "x". */
const char *short_name(const char *name);
/* A path without the extension of its file name (Python's splitext). */
char *strip_extension(const char *path);
/* names joined with dots. */
char *join_path(struct strings *names);

#endif
