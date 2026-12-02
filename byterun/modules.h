/* Structures and modules: a translation of camlpyrun/modules.py (see its
   docstring). Evaluating the items of a structure into an environment and
   the components of a module, module expressions (paths, functors and
   their applications, constraints), module types and signatures, and the
   coercion of a module to a signature (which keeps only the components
   the signature lists). */

#ifndef BYTERUN_MODULES_H
#define BYTERUN_MODULES_H

#include "env.h"

/* What camlpyrun has as five classes:

   - MOD_STRUCT (Module): a module, its components in `vars`, with the
     same keys as environments: "x" for a value, "module M"...
   - MOD_SIGNATURE (Signature): what matters at run time of a module type
     `sig ... end`: the components a module of that type has (coercing a
     module to it hides the others). `vars` maps component keys to: for a
     submodule, its signature (MOD_SIGNATURE, MOD_FUNCTOR_SIG, or NULL if
     unrestricted); for a module type, its signature; for other
     components, NULL. Like a module, it has `vars`, so that paths like
     `M.S` can be looked up in a signature being evaluated.
   - MOD_FUNCTOR_SIG (FunctorSig): the module type of a functor: the
     signatures of its parameter and its result (each possibly NULL:
     unrestricted).
   - MOD_FUNCTOR (Functor): parameter name (NULL for a generative
     functor), signature of the parameter, body (a module expression),
     environment. `body_path` names exceptions defined in the body (e.g.
     "Foo.F(X)"). Coercing a functor to a functor type adds signatures by
     which its argument (`arg_sigs`) and result (`result_sigs`) are
     coerced.
   - MOD_LAZY (env.LazyModule): a module computed when first used, by
     `compute(data)`. */
enum module_kind {
  MOD_STRUCT, MOD_SIGNATURE, MOD_FUNCTOR_SIG, MOD_FUNCTOR, MOD_LAZY
};

struct module {
  enum module_kind kind;
  struct table *vars;                   /* STRUCT, SIGNATURE */
  struct module *param_sig;             /* FUNCTOR, FUNCTOR_SIG */
  struct module *result_sig;            /* FUNCTOR_SIG */
  const char *param;                    /* FUNCTOR */
  struct node *body;
  struct env *env;
  const char *body_path;
  struct pointers arg_sigs, result_sigs;
  struct module *(*compute)(void *data);        /* LAZY */
  void *data;
  struct module *resolved;
};

struct module *new_module(enum module_kind kind, struct table *vars);
struct module *lazy_module(struct module *(*compute)(void *), void *data);
/* The module itself, or, for a lazy one, the module it computes. */
struct module *resolve_module(struct module *m);

/* Evaluate the items of a structure in turn; return the final environment,
   and the components of the structure in *exports (if not NULL). */
struct env *eval_items(struct list *items, struct env *env, const char *path,
                       struct table **exports);

/* The value of a module expression. `path` is the path of the module, if
   it is bound to a name (used to name exceptions, as in ocamlc: e.g.
   "Foo.M", or "Foo.F(X)" in the body of functor F). */
struct module *eval_module_expr(struct node *mexpr, struct env *env,
                                const char *path);

/* The signature of `sig items end`. */
struct module *eval_signature(struct list *items, struct env *env);

/* The module of a compilation unit that has an interface (.mli) but no
   implementation, such as Parsetree: it only defines types, whose
   constructors and fields the units using it need (and module types). */
struct module *interface_module(struct list *items, struct env *env);

/* Coerce a module or functor to a module type (NULL: no restriction):
   keep only the components the signature lists (recursively). */
struct module *coerce(struct module *m, struct module *sig);

#endif
