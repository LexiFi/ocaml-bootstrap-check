/* See disambiguate.h. */

#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "disambiguate.h"

/* -- Files and units --------------------------------------------------------- */

static struct table *FILE_UNITS, *UNIT_FILES;

void set_file_units(const char *file, struct strings *units)
{
  if (FILE_UNITS == NULL) FILE_UNITS = new_table();
  table_set(FILE_UNITS, file, units);
}

void set_unit_file(const char *unit, const char *file)
{
  if (UNIT_FILES == NULL) UNIT_FILES = new_table();
  table_set(UNIT_FILES, unit, (void *) file);
}

static const char *find_unit_file(const char *unit)
{
  void *file;
  if (UNIT_FILES != NULL && table_get(UNIT_FILES, unit, &file)) return file;
  return NULL;
}

/* The source file (without extension) of a compilation unit. */
static const char *unit_file(const char *unit)
{
  const char *file = find_unit_file(unit);
  if (file != NULL) return file;
  if (strncmp(unit, "Stdlib__", 8) == 0) {
    /* (as Python's capitalize: the rest in lower case) */
    char *name = copy_string(unit + 8);
    name[0] = toupper((unsigned char) name[0]);
    for (char *p = name + 1; *p; p++) *p = tolower((unsigned char) *p);
    return find_unit_file(name);
  }
  return NULL;
}

/* Can the file `where` is in use the types of `origin` (a file without
   extension): is it the file itself, or one of the units it mentions? */
static int visible_origin(struct loc where, const char *origin)
{
  if (where.file == NULL || origin == NULL) return 0;
  if (strcmp(strip_extension(where.file), origin) == 0) return 1;
  void *units;
  if (FILE_UNITS == NULL || !table_get(FILE_UNITS, where.file, &units))
    return 0;
  struct strings *u = units;
  for (int i = 0; i < u->length; i++) {
    const char *file = find_unit_file(u->items[i]);
    if (file != NULL && strcmp(file, origin) == 0) return 1;
  }
  return 0;
}

static int same_string(const char *a, const char *b)
{
  return a != NULL && b != NULL && strcmp(a, b) == 0;
}

/* -- Hints ------------------------------------------------------------------- */

struct file_hint {
  const char *suffix, *unit, *type;
  int has_repr;
  long tag;
  int arity;
};

/* "NAME:LINE:COLUMN" -> a list of struct file_hint */
static struct table *HINTS;

static const char *hint_key(const char *name, long line, int col)
{
  char buffer[64];
  snprintf(buffer, sizeof buffer, ":%ld:%d", line, col);
  return concat(name, buffer);
}

static int ends_with(const char *s, const char *suffix)
{
  size_t n = strlen(s), m = strlen(suffix);
  return n >= m && strcmp(s + n - m, suffix) == 0;
}

void load_hints(const char *path)
{
  FILE *f = fopen(path, "r");
  if (f == NULL) fatal("cannot open %s", path);
  if (HINTS == NULL) HINTS = new_table();
  char line[4096];
  while (fgets(line, sizeof line, f) != NULL) {
    char *hash = strchr(line, '#');
    if (hash != NULL) *hash = '\0';
    char where[2048], name[512], type[1024], repr[64];
    int n = sscanf(line, "%2047s %511s %1023s %63s", where, name, type, repr);
    if (n <= 0) continue;
    if (n < 3) fatal("%s: bad hint line: %s", path, line);
    /* FILE:LINE:COLUMN */
    char *c2 = strrchr(where, ':');
    *c2 = '\0';
    char *c1 = strrchr(where, ':');
    *c1 = '\0';
    struct file_hint *h = xmalloc(sizeof *h);
    h->suffix = copy_string(where);
    char *dot = strchr(type, '.');
    if (dot == NULL) fatal("%s: bad hint type %s", path, type);
    h->unit = copy_bytes(type, dot - type);
    h->type = copy_string(dot + 1);
    if (n == 4) {
      h->has_repr = 1;
      sscanf(repr, "%ld/%d", &h->tag, &h->arity);
    }
    const char *key = hint_key(copy_string(name), atol(c1 + 1),
                               atoi(c2 + 1));
    void *list;
    if (!table_get(HINTS, key, &list)) {
      list = xmalloc(sizeof(struct pointers));
      table_set(HINTS, key, list);
    }
    push(list, h);
  }
  fclose(f);
}

/* (tag, arity) of a constructor, as the type checker counts: an inline
   record is one argument. */
static int representation_arity(struct constructor *c)
{
  return c->record != NULL ? 1 : c->arity;
}

/* The constructor `name` used at `where`, if there is a hint for it, else
   NULL. */
static struct constructor *hinted_constructor(const char *name,
                                              struct loc where)
{
  if (HINTS == NULL || where.file == NULL) return NULL;
  const char *s = short_name(name);
  void *list;
  char buffer[64];
  snprintf(buffer, sizeof buffer, ":%ld:%d", where.line, where.col);
  if (!table_get(HINTS, concat(s, buffer), &list)) return NULL;
  struct pointers *hints = list;
  for (int i = 0; i < hints->length; i++) {
    struct file_hint *h = hints->items[i];
    if (!ends_with(where.file, h->suffix)) continue;
    const char *origin = unit_file(h->unit);
    const char *dot_type = concat(".", h->type);
    struct pointers *all = all_named(ALL_CONSTRUCTORS, s);
    struct constructor *found = NULL;
    int distinct = 1;
    for (int j = 0; j < all->length; j++) {
      struct constructor *x = all->items[j];
      if (!same_string(x->origin, origin) || x->type_info == NULL) continue;
      if (strcmp(x->type_info->name, h->type) != 0
          && !ends_with(x->type_info->name, dot_type))
        continue;
      if (h->has_repr && (x->tag != h->tag
                          || representation_arity(x) != h->arity))
        continue;
      if (found != NULL && (found->tag != x->tag || found->arity != x->arity))
        distinct = 0;
      found = x;
    }
    if (found == NULL || !distinct)
      fatal("hint %s.%s for %s: no single candidate (in %s)", h->unit,
            h->type, name, origin == NULL ? "?" : origin);
    return found;
  }
  return NULL;
}

/* -- Constructors ------------------------------------------------------------ */

/* Does the constructor c have the type described by the hint (not
   EXCEPTION_HINT)? */
static int has_type(struct constructor *c, struct hint *hint)
{
  struct type_info *t = c->type_info;
  if (t == NULL) return 0;
  if (hint->kind == HINT_NAMES) {
    for (int i = 0; i < hint->names.length; i++)
      if (!table_has(t->constructors, hint->names.items[i])) return 0;
    return 1;
  }
  return t == hint->type;
}

/* The constructor `short` would be used with: its expected type (hint)
   and its written arity. */
struct use {
  const char *short_;
  struct hint *hint;
  int arity;
};

/* Does the hint describe a variant type with this constructor? (Not if it
   is only the name itself, e.g. the siblings of Error in `function Error
   e -> ... | _ -> ...`) */
static int variant_fits(struct use *u)
{
  struct hint *hint = u->hint;
  if (hint->kind == HINT_NAMES) {
    int only_itself = 1;
    for (int i = 0; i < hint->names.length; i++)
      if (strcmp(hint->names.items[i], u->short_) != 0) only_itself = 0;
    if (only_itself) return 0;
  }
  struct pointers *all = all_named(ALL_CONSTRUCTORS, u->short_);
  for (int i = 0; i < all->length; i++) {
    struct constructor *y = all->items[i];
    if (y->slot == 0 && has_type(y, hint)) return 1;
  }
  return 0;
}

static int fits(struct use *u, struct constructor *x, int exact)
{
  if (u->hint == &EXCEPTION_HINT) {
    if (x->slot == 0) return 0;
  } else if (u->hint != NULL) {
    if (x->slot == 0) {
      if (!has_type(x, u->hint)) return 0;
    } else if (variant_fits(u)) {
      /* Exceptions and other extension constructors have no type_info:
         they fit a hint unless a variant type does */
      return 0;
    }
  }
  int arity = u->arity;
  if (arity == ARITY_UNKNOWN) return 1;
  if (arity == 0 || x->arity == 0) return arity == x->arity;
  /* (inexact: a constructor with one argument given a tuple) */
  return x->arity == arity || arity == -1 || (!exact && x->arity == 1);
}

/* The groups of candidates, in order (see the docstring of
   disambiguate.py). */
enum group { SAME_FILE, MENTIONED, OF_UNIT, EVERYWHERE };

static int in_group(enum group g, struct constructor *x, struct constructor *c,
                    struct loc where, const char *origin)
{
  switch (g) {
  case SAME_FILE:
    return c != NULL && c->origin != NULL && same_string(x->origin, c->origin);
  case MENTIONED:
    return visible_origin(where, x->origin);
  case OF_UNIT:
    return visible_origin(where, x->origin) && origin != NULL
      && same_string(x->origin, origin);
  case EVERYWHERE:
    return 1;
  }
  return 0;
}

/* A constructor or field `name` not in scope: the last one declared, if
   all those of that name are the same, as far as the representation of
   values goes; else NULL. */
static struct constructor *constructor_out_of_scope(const char *name,
                                                    struct loc where)
{
  struct pointers *all = all_named(ALL_CONSTRUCTORS, short_name(name));
  if (all->length == 0) fatal_at(where, "Unbound constructor %s", name);
  struct constructor *last = all->items[all->length - 1];
  for (int i = 0; i < all->length; i++) {
    struct constructor *x = all->items[i];
    if (x->tag != last->tag || x->arity != last->arity)
      fatal_at(where, "ambiguous constructor %s (out of scope, %d "
               "candidates)", name, all->length);
  }
  return last;
}

/* See `constructor`: `c` is the constructor in scope (or NULL);
   `applied_in`, for `M.f C`, M. */
static struct constructor *resolve_constructor(
  struct env *env, const char *name, struct constructor *c,
  struct hint *hint, int arity, struct loc where, const char *applied_in)
{
  struct use u = { short_name(name), hint, arity };
  struct constructor *x = hinted_constructor(name, where);
  if (x != NULL) return x;
  if ((hint != NULL || arity != ARITY_UNKNOWN)
      && (c == NULL || !fits(&u, c, 0))) {
    /* an exception hidden by a type declared after it */
    void *e;
    if (env_find_in(env, EXCEPTION, name, &e) && e != c && fits(&u, e, 1))
      return e;
    struct pointers *all = all_named(ALL_CONSTRUCTORS, u.short_);
    const char *origin = applied_in == NULL ? NULL : unit_file(applied_in);
    for (enum group g = SAME_FILE; g <= EVERYWHERE; g++)
      for (int exact = 1; exact >= 0; exact--) {
        struct constructor *last = NULL;
        int distinct = 1;
        for (int i = 0; i < all->length; i++) {
          struct constructor *y = all->items[i];
          if (!in_group(g, y, c, where, origin) || !fits(&u, y, exact))
            continue;
          if (last != NULL && (last->tag != y->tag || last->arity != y->arity))
            distinct = 0;
          last = y;
        }
        if (last != NULL && distinct) return last;
      }
  }
  if (c != NULL) return c;
  return constructor_out_of_scope(name, where);
}

struct constructor *constructor(struct env *env, const char *name,
                                struct hint *hint, int arity,
                                struct loc where)
{
  void *c;
  if (!env_find_in(env, CONSTRUCTOR, name, &c)) c = NULL;
  return resolve_constructor(env, name, c, hint, arity, where, NULL);
}

int written_arity(struct node *arg)
{
  if (arg == NULL) return 0;
  switch (arg->kind) {
  case NK_Tuple: return arg->tuple.items.length;
  case NK_PTuple: return arg->ptuple.items.length;
  case NK_Record: case NK_PRecord: case NK_PAny: return -1;
  default: return 1;
  }
}

/* -- Constructors of the nodes of the syntax tree (cached) ------------------- */

/* What the constructor of a node was resolved to, for each hint: it is the
   same as long as the constructor in scope and the candidates (with that
   name) are. */
struct resolution {
  struct hint *hint;
  struct constructor *in_scope;
  int candidates;
  struct constructor *result;
  struct resolution *next;
};

/* The cache of a node: its resolutions, and the last one (`env`, `hint`,
   `generation`, `result`): it is the same in the same environment
   (environments do not change) as long as no variant type was declared
   since (GENERATION). */
struct resolved {
  const char *key;              /* CONSTRUCTOR + name, if unqualified */
  const char *short_;
  int arity;
  struct resolution *resolutions;
  struct env *env;
  struct hint *hint;
  long generation;
  struct constructor *result;
};

struct constructor *node_constructor(struct node *node, struct node *arg,
                                     struct hint *hint, struct env *env,
                                     struct loc where)
{
  const char *name;
  void **cache;
  const char *applied_in = NULL;
  if (node->kind == NK_Construct) {
    name = node->construct.name;
    cache = &node->construct.cache;
    applied_in = node->construct.applied_in;
  } else {
    name = node->pconstruct.name;
    cache = &node->pconstruct.cache;
  }
  struct resolved *r = *cache;
  if (r == NULL) {
    r = *cache = xmalloc(sizeof *r);
    r->key = strchr(name, '.') == NULL ? concat(CONSTRUCTOR, name) : NULL;
    r->short_ = short_name(name);
    r->arity = written_arity(arg);
    r->generation = -1;
  } else if (r->env == env && r->hint == hint
             && r->generation == GENERATION) {
    return r->result;
  }
  void *c;
  int found = r->key != NULL ? env_find(env, r->key, &c)
                             : env_find_in(env, CONSTRUCTOR, name, &c);
  if (!found) c = NULL;
  int candidates = all_named(ALL_CONSTRUCTORS, r->short_)->length;
  struct resolution *e;
  for (e = r->resolutions; e != NULL; e = e->next)
    if (e->hint == hint) break;
  struct constructor *result;
  if (e != NULL && e->in_scope == c && e->candidates == candidates) {
    result = e->result;
  } else {
    result = resolve_constructor(env, name, c, hint, r->arity, where,
                                 applied_in);
    if (e == NULL) {
      e = xmalloc(sizeof *e);
      e->hint = hint;
      e->next = r->resolutions;
      r->resolutions = e;
    }
    e->in_scope = c;
    e->candidates = candidates;
    e->result = result;
  }
  r->env = env;
  r->hint = hint;
  r->generation = GENERATION;
  r->result = result;
  return result;
}

struct hint *annotation_hint(struct strings *path, struct env *env)
{
  void *t;
  if (!env_find_in(env, TYPE, join_path(path), &t) || t == NULL) return NULL;
  struct type_info *info = resolve_type(t);
  return table_length(info->constructors) > 0 ? constructor_names(info)
                                              : NULL;
}

struct type_info *argument_type(struct constructor *c, int i)
{
  if (c->n_arg_types <= 0 || i >= c->n_arg_types || c->arg_types[i] == NULL
      || c->env == NULL)
    return NULL;
  void *t;
  if (!env_find_in(c->env, TYPE, join_path(c->arg_types[i]), &t) || t == NULL)
    return NULL;
  return resolve_type(t);
}

/* -- Record fields ----------------------------------------------------------- */

/* See `field`; NULL where it would fail (a field out of scope, without a
   single candidate). */
static struct field *find_field(struct env *env, const char *name, long size)
{
  void *f;
  if (!env_find_in(env, FIELD, name, &f)) f = NULL;
  struct field *in_scope = f;
  if (in_scope != NULL && (size < 0 || in_scope->record->unboxed
                           || record_size(in_scope->record) == size))
    return in_scope;
  struct pointers *all = all_named(ALL_FIELDS, short_name(name));
  struct field *last = NULL;
  int distinct = 1;
  for (int i = 0; i < all->length; i++) {
    struct field *x = all->items[i];
    if (size >= 0 && (x->record->unboxed || record_size(x->record) != size))
      continue;
    if (last != NULL && last->index != x->index) distinct = 0;
    last = x;
  }
  if (last != NULL && distinct) return last;
  if (in_scope != NULL) return in_scope;
  /* out of scope: the last one, if all have the same index */
  if (all->length == 0) return NULL;
  last = all->items[all->length - 1];
  for (int i = 0; i < all->length; i++)
    if (((struct field *) all->items[i])->index != last->index) return NULL;
  return last;
}

struct field *field(struct env *env, const char *name, long size)
{
  struct field *f = find_field(env, name, size);
  if (f == NULL) {
    if (all_named(ALL_FIELDS, short_name(name))->length == 0)
      fatal("Unbound field %s", name);
    fatal("ambiguous field %s (out of scope)", name);
  }
  return f;
}

static int record_fits(struct record_type *r, const char **names, int n,
                       int exact, long size)
{
  if (size >= 0 && !r->unboxed && record_size(r) != size) return 0;
  for (int i = 0; i < n; i++)
    if (!has_field(r, short_name(names[i]))) return 0;
  return !exact || r->n == n;
}

struct record_type *record_type(struct env *env, const char **names, int n,
                                int exact, long size)
{
  struct field *f = find_field(env, names[0], -1);
  if (f != NULL && record_fits(f->record, names, n, exact, size))
    return f->record;
  struct pointers *all = all_named(ALL_FIELDS, short_name(names[0]));
  for (int i = all->length - 1; i >= 0; i--) {
    struct field *x = all->items[i];
    if (record_fits(x->record, names, n, exact, size)) return x->record;
  }
  fatal("no record type with fields %s...", names[0]);
}
