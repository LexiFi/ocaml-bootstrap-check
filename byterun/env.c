/* See env.h. */

#include <stdio.h>
#include <string.h>

#include "env.h"
#include "modules.h"

int has_prefix(const char *key, const char *ns)
{
  return strncmp(key, ns, strlen(ns)) == 0;
}

/* The key `ns name`, in `buffer` if it fits (lookups are frequent, and
   their keys are not kept). */
static const char *make_key(char *buffer, size_t size, const char *ns,
                            const char *name)
{
  size_t n = strlen(ns), m = strlen(name);
  if (n + m + 1 > size) return concat(ns, name);
  memcpy(buffer, ns, n);
  memcpy(buffer + n, name, m + 1);
  return buffer;
}

const char *short_name(const char *name)
{
  const char *dot = strrchr(name, '.');
  return dot == NULL ? name : dot + 1;
}

char *strip_extension(const char *path)
{
  const char *base = strrchr(path, '/');
  base = base == NULL ? path : base + 1;
  while (*base == '.') base++;          /* (".foo" has no extension) */
  const char *dot = strrchr(base, '.');
  if (dot == NULL) return copy_string(path);
  return copy_bytes(path, dot - path);
}

char *join_path(struct strings *names)
{
  char *s = copy_string(names->items[0]);
  for (int i = 1; i < names->length; i++)
    s = concat(concat(s, "."), names->items[i]);
  return s;
}

/* -- Environments ------------------------------------------------------------ */

struct env *new_env(struct table *vars, struct env *parent)
{
  struct env *env = xmalloc(sizeof *env);
  env->vars = vars;
  env->parent = parent;
  return env;
}

int env_find(struct env *env, const char *key, void **result)
{
  while (env != NULL) {
    if (table_get(env->vars, key, result)) return 1;
    if (env->cache != NULL) {
      if (table_get(env->cache, key, result)) return 1;
      if (!env_find(env->parent, key, result)) return 0;
      table_set(env->cache, copy_string(key), *result);
      return 1;
    }
    env = env->parent;
  }
  return 0;
}

void *env_lookup(struct env *env, const char *key)
{
  void *result;
  if (!env_find(env, key, &result)) fatal("Unbound value %s", key);
  return result;
}

int env_find_in(struct env *env, const char *ns, const char *name,
                void **result)
{
  const char *dot = strrchr(name, '.');
  if (dot != NULL) {
    /* "M.N.x": the module M.N, then its component x */
    struct strings path = {0};
    const char *start = name;
    for (const char *p = name; p <= dot; p++)
      if (*p == '.') {
        strings_push(&path, copy_bytes(start, p - start));
        start = p + 1;
      }
    struct module *m = find_module_path(env, path.items, path.length);
    return m != NULL && find_component(m, ns, dot + 1, result);
  }
  char buffer[256];
  return env_find(env, make_key(buffer, sizeof buffer, ns, name), result);
}

void *env_lookup_in(struct env *env, const char *ns, const char *name)
{
  void *result;
  if (!env_find_in(env, ns, name, &result))
    fatal("Unbound %s%s", ns, name);
  return result;
}

struct module *find_module_path(struct env *env, const char **names, int n)
{
  void *m;
  if (!env_find_in(env, MODULE, names[0], &m)) return NULL;
  m = resolve_module(m);
  for (int i = 1; i < n; i++) {
    if (!find_component(m, MODULE, names[i], &m)) return NULL;
    m = resolve_module(m);
  }
  return m;
}

struct module *module_path(struct env *env, const char **names, int n)
{
  struct module *m = find_module_path(env, names, n);
  if (m == NULL) {
    struct strings s = { n, n, names };
    fatal("Unbound module %s", join_path(&s));
  }
  return m;
}

int find_component(struct module *m, const char *ns, const char *name,
                   void **result)
{
  if (m->vars == NULL) return 0;        /* (a functor) */
  char buffer[256];
  return table_get(m->vars, make_key(buffer, sizeof buffer, ns, name),
                   result);
}

void *lookup_component(struct module *m, const char *ns, const char *name)
{
  void *result;
  if (!find_component(m, ns, name, &result))
    fatal("Unbound %s%s in module", ns, name);
  return result;
}

struct alias { struct strings *names; struct env *env; };

static struct module *compute_alias(void *data)
{
  struct alias *a = data;
  return module_path(a->env, a->names->items, a->names->length);
}

struct module *module_alias(struct strings *names, struct env *env)
{
  struct alias *a = xmalloc(sizeof *a);
  a->names = names;
  a->env = env;
  return lazy_module(compute_alias, a);
}

/* -- Declarations: types, constructors, records ------------------------------ */

struct hint EXCEPTION_HINT = { HINT_EXCEPTION, {0}, NULL };

int record_size(struct record_type *r)
{
  return r->offset + r->n;
}

int field_position(struct record_type *r, const char *name)
{
  void *position;
  if (table_get(r->positions, name, &position)) return (long) position;
  if (table_get(r->positions, short_name(name), &position))
    return (long) position;
  return -1;
}

int field_index(struct record_type *r, const char *name)
{
  int i = field_position(r, name);
  if (i < 0) fatal("no field %s in this record", short_name(name));
  return i;
}

int has_field(struct record_type *r, const char *name)
{
  return table_has(r->positions, name);
}

static struct type_info *find_type(struct env *env, struct strings *path)
{
  void *t;
  if (path == NULL || env == NULL) return NULL;
  if (!env_find_in(env, TYPE, join_path(path), &t) || t == NULL) return NULL;
  return resolve_type(t);
}

struct type_info *field_type(struct record_type *r, const char *name)
{
  const char *s = short_name(name);
  for (int i = 0; i < r->n; i++)
    if (strcmp(r->names[i], s) == 0) return find_type(r->env, r->type_paths[i]);
  fatal("no field %s in this record", s);
}

static struct record_type *new_record_type(struct list *field_decls,
                                           int offset, int unboxed)
{
  struct record_type *r = xmalloc(sizeof *r);
  int n = field_decls->length;
  r->n = n;
  r->names = xmalloc(n * sizeof *r->names);
  r->mutable_ = xmalloc(n * sizeof *r->mutable_);
  r->type_paths = xmalloc(n * sizeof *r->type_paths);
  r->positions = new_table();
  r->offset = offset;
  r->float_ = offset == 0;
  r->unboxed = unboxed;
  for (int i = 0; i < n; i++) {
    struct node *f = field_decls->items[i];
    r->names[i] = f->field_decl.name;
    r->mutable_[i] = f->field_decl.mutable_;
    r->type_paths[i] = f->field_decl.type_path;
    table_set(r->positions, f->field_decl.name, (void *) (long) (i + offset));
    if (!f->field_decl.is_float) r->float_ = 0;
  }
  return r;
}

struct hint *constructor_names(struct type_info *t)
{
  if (!t->name_set_made) {
    t->name_set.kind = HINT_NAMES;
    for (int i = 0; i < table_length(t->constructors); i++)
      strings_push(&t->name_set.names, table_key(t->constructors, i));
    t->name_set_made = 1;
  }
  return &t->name_set;
}

static int seen_before(struct pointers *seen, void *p)
{
  for (int i = 0; i < seen->length; i++)
    if (seen->items[i] == p) return 1;
  return 0;
}

struct type_info *resolve_type(struct type_info *t)
{
  struct pointers seen = {0};
  while (table_length(t->constructors) == 0 && t->n_includes == 1
         && t->tags.length == 0 && !seen_before(&seen, t)) {
    push(&seen, t);
    void *u;
    if (!env_find_in(t->env, TYPE, join_path(t->includes[0]), &u)
        || u == NULL)
      return t;
    t = u;
  }
  return t;
}

/* (`seen`: the types being looked at, which include t.) */
static int has_tag(struct type_info *t, value tag, struct pointers *seen)
{
  for (int i = 0; i < t->tags.length; i++)
    if (caml_hash_variant(t->tags.items[i]) == tag) return 1;
  push(seen, t);
  for (int i = 0; i < t->n_includes; i++) {
    struct type_info *u = env_lookup_in(t->env, TYPE,
                                        join_path(t->includes[i]));
    if (u != NULL && !seen_before(seen, u) && has_tag(u, tag, seen))
      return 1;
  }
  seen->length--;
  return 0;
}

int type_has_tag(struct type_info *t, value tag)
{
  struct pointers seen = {0};
  return has_tag(t, tag, &seen);
}

struct table *ALL_CONSTRUCTORS, *ALL_FIELDS;
long GENERATION;

struct pointers *all_named(struct table *registry, const char *name)
{
  static struct pointers none;
  void *list;
  if (registry != NULL && table_get(registry, name, &list)) return list;
  return &none;
}

static void register_named(struct table **registry, const char *name,
                           void *item)
{
  void *list;
  if (*registry == NULL) *registry = new_table();
  if (!table_get(*registry, name, &list)) {
    list = xmalloc(sizeof(struct pointers));
    table_set(*registry, name, list);
  }
  push(list, item);
}

/* The record type of the inline record argument of the constructor
   declaration `decl`, if it has one (else NULL). Its fields are added to
   `vars`. (EXN_TODO, as in camlpyrun: in OCaml, the fields of an inline record
   are not in scope; resolving `r.x` then needs type information.) */
static struct record_type *inline_record(struct node *decl, int offset,
                                         struct table *vars, int unboxed)
{
  if (decl->constructor_decl.record == NULL) return NULL;
  struct record_type *r = new_record_type(decl->constructor_decl.record,
                                          offset, unboxed);
  for (int i = 0; i < r->n; i++) {
    struct field *f = xmalloc(sizeof *f);
    f->record = r;
    f->index = field_index(r, r->names[i]);
    table_set(vars, concat(FIELD, r->names[i]), f);
  }
  return r;
}

static struct constructor *new_constructor(const char *name, long tag,
                                           int arity)
{
  struct constructor *c = xmalloc(sizeof *c);
  c->name = name;
  c->tag = tag;
  c->arity = arity;
  c->n_arg_types = -1;
  return c;
}

struct env *declare_types(struct list *decls, struct env *env,
                          const char *path)
{
  /* (the path of the types in their unit, e.g. "Compiler_pass.t") */
  const char *prefix = "";
  if (path != NULL && strchr(path, '.') != NULL)
    prefix = concat(strchr(path, '.') + 1, ".");
  struct table *vars = new_table();
  struct env *new = new_env(vars, env);
  for (int d = 0; d < decls->length; d++) {
    struct node *decl = decls->items[d];
    /* (types can be recursive: paths are looked up in the new env) */
    struct type_info *info = xmalloc(sizeof *info);
    info->name = concat(prefix, decl->type_decl.name);
    info->constructors = new_table();
    if (decl->type_decl.variant != NULL) {
      info->tags = decl->type_decl.variant->tags;
      info->n_includes = decl->type_decl.variant->n_includes;
      info->includes = decl->type_decl.variant->includes;
    }
    info->env = new;
    info->as_hint.kind = HINT_TYPE;
    info->as_hint.type = info;
    table_set(vars, concat(TYPE, decl->type_decl.name), info);
    struct list *cs = decl->type_decl.constructors;
    if (cs != NULL) {
      long constant_tag = 0, block_tag = 0;
      for (int i = 0; i < cs->length; i++) {
        struct node *c = cs->items[i];
        int arity = c->constructor_decl.arity;
        long tag = arity == 0 ? constant_tag++ : block_tag++;
        int unboxed = decl->type_decl.unboxed && cs->length == 1
          && arity == 1;
        struct constructor *x = new_constructor(c->constructor_decl.name,
                                                tag, arity);
        x->record = inline_record(c, 0, vars, unboxed);
        x->unboxed = unboxed;
        x->type_info = info;
        x->n_arg_types = c->constructor_decl.n_arg_types;
        x->arg_types = c->constructor_decl.arg_types;
        x->env = new;
        if (decl->type_decl.file != NULL)
          x->origin = strip_extension(decl->type_decl.file);
        table_set(info->constructors, x->name, x);
        table_set(vars, concat(CONSTRUCTOR, x->name), x);
        register_named(&ALL_CONSTRUCTORS, x->name, x);
        GENERATION++;
      }
    }
    struct list *fs = decl->type_decl.fields;
    if (fs != NULL) {
      struct record_type *r = new_record_type(
        fs, 0, decl->type_decl.unboxed && fs->length == 1);
      r->env = new;
      info->record = r;
      for (int i = 0; i < r->n; i++) {
        struct field *f = xmalloc(sizeof *f);
        f->record = r;
        f->index = field_index(r, r->names[i]);
        table_set(vars, concat(FIELD, r->names[i]), f);
        register_named(&ALL_FIELDS, r->names[i], f);
      }
    }
  }
  return new;
}

struct env *declare_extension_constructors(struct list *decls,
                                           struct env *env, const char *path)
{
  struct table *vars = new_table();
  for (int i = 0; i < decls->length; i++) {
    struct node *decl = decls->items[i];
    const char *name = decl->constructor_decl.name;
    struct constructor *c = new_constructor(name, 0,
                                            decl->constructor_decl.arity);
    c->record = inline_record(decl, 1, vars, 0);
    c->slot = exception_slot(path == NULL ? name
                             : concat(concat(path, "."), name));
    table_set(vars, concat(CONSTRUCTOR, name), c);
    table_set(vars, concat(EXCEPTION, name), c);
  }
  return new_env(vars, env);
}

struct env *predefined_env(struct table *units)
{
  static const struct { const char *name; long tag; int arity; } predef[] = {
    {"false", 0, 0}, {"true", 1, 0}, {"()", 0, 0}, {"[]", 0, 0},
    {"::", 0, 2}, {"None", 0, 0}, {"Some", 0, 1},
  };
  struct table *vars = new_table();
  for (size_t i = 0; i < sizeof predef / sizeof predef[0]; i++) {
    struct constructor *c = new_constructor(predef[i].name, predef[i].tag,
                                            predef[i].arity);
    table_set(vars, concat(CONSTRUCTOR, c->name), c);
  }
  for (int e = 0; e < N_PREDEFINED; e++) {
    struct constructor *c = new_constructor(predefined_names[e], 0,
                                            predefined_arities[e]);
    c->slot = predefined_slot(e);
    table_set(vars, concat(CONSTRUCTOR, c->name), c);
  }
  return new_env(vars, new_env(units, NULL));
}
