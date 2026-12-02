/* Dependencies between compilation units: a translation of
   camlpyrun/deps.py.

   ocamlc links a unit of a library only if the program uses it. A unit
   uses another one when its code refers to one of its components (module
   aliases, like `module List = Stdlib__List` in stdlib.ml, don't count).
   We approximate this by collecting the module names that appear at the
   head of paths in the code: `List.map`, `Foo.C`, `r.M.f`, `open M`,
   `F(X)`... (types are dropped by the parser, so type paths don't count,
   as in OCaml). Local module names are collected too, which can only add
   dependencies.

   A module alias `module L = List` does not count by itself (as with
   -no-alias-deps, which the standard library is compiled with), but uses
   of L count as uses of List. */

#include <string.h>

#include "driver.h"

static void add(struct table *names, const char *name)
{
  table_set(names, name, NULL);
}

/* The module of a dotted name ("M.C": M), if any. */
static void add_dotted(struct table *names, const char *name)
{
  const char *dot = strchr(name, '.');
  if (dot != NULL) add(names, copy_bytes(name, dot - name));
}

struct strings *free_module_names(struct list *items)
{
  struct table *names = new_table(), *aliases = new_table();
  struct pointers stack = {0};
  for (int i = 0; i < items->length; i++) push(&stack, items->items[i]);
  while (stack.length > 0) {
    struct node *n = stack.items[--stack.length];
    switch (n->kind) {
    case NK_SModule:
      if (n->s_module.mexpr->kind == NK_MPath) {
        table_set(aliases, n->s_module.name,
                  (void *) n->s_module.mexpr->mpath.names->items[0]);
        continue;
      }
      break;
    case NK_Var:
      if (n->var.path != NULL) add(names, n->var.path->items[0]);
      break;
    case NK_Construct: add_dotted(names, n->construct.name); break;
    case NK_PConstruct: add_dotted(names, n->pconstruct.name); break;
    case NK_Field: add_dotted(names, n->field.name); break;
    case NK_SetField: add_dotted(names, n->set_field.name); break;
    case NK_Record:
      for (int i = 0; i < n->record.n_fields; i++)
        add_dotted(names, n->record.fields[i].name);
      break;
    case NK_PRecord:
      for (int i = 0; i < n->precord.n_fields; i++)
        add_dotted(names, n->precord.fields[i].name);
      break;
    case NK_MPath: add(names, n->mpath.names->items[0]); break;
    case NK_SException:
      if (n->s_exception.alias != NULL)
        add_dotted(names, n->s_exception.alias);
      break;
    default: break;
    }
    node_children(n, &stack);
  }
  /* the aliases, resolved */
  struct table *resolved = new_table();
  for (int i = 0; i < table_length(names); i++) {
    const char *name = table_key(names, i);
    struct table *seen = new_table();
    void *target;
    while (!table_has(seen, name) && table_get(aliases, name, &target)) {
      add(seen, name);
      name = target;
    }
    add(resolved, name);
  }
  struct strings *result = xmalloc(sizeof *result);
  for (int i = 0; i < table_length(resolved); i++)
    strings_push(result, table_key(resolved, i));
  return result;
}
