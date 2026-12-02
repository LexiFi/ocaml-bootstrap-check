/* See modules.h. Values are compiled and evaluated by compile.c; the
   environments and type declarations are those of env.c. */

#include <stdio.h>
#include <string.h>

#include "modules.h"
#include "compile.h"
#include "disambiguate.h"
#include "prims.h"

struct module *new_module(enum module_kind kind, struct table *vars)
{
  struct module *m = xmalloc(sizeof *m);
  m->kind = kind;
  m->vars = vars;
  return m;
}

struct module *lazy_module(struct module *(*compute)(void *), void *data)
{
  struct module *m = new_module(MOD_LAZY, NULL);
  m->compute = compute;
  m->data = data;
  return m;
}

struct module *resolve_module(struct module *m)
{
  if (m == NULL || m->kind != MOD_LAZY) return m;
  if (m->resolved == NULL) {
    m->resolved = m->compute(m->data);
    m->compute = NULL;
  }
  return m->resolved;
}

/* An environment of one entry. */
static struct env *env1(const char *key, void *v, struct env *parent)
{
  struct table *vars = new_table();
  table_set(vars, key, v);
  return new_env(vars, parent);
}

static const char *subpath(const char *path, const char *name)
{
  return path == NULL ? NULL : concat(concat(path, "."), name);
}

static struct module *eval_module_type(struct node *mtype, struct env *env);

/* -- Structures -------------------------------------------------------------- */

/* The value of `external name : type = "prim"`, where the type has the
   given parameters ((label, optional) pairs). */
static value make_external(const char *prim, int n,
                           struct external_param *params)
{
  if (n == 0) {
    if (strncmp(prim, "%loc_", 5) == 0) return loc_prim(prim + 5);
    /* e.g. `external argv : string array = "%sys_argv"`: ocamlc compiles
       each use as a call with argument (), which here always gives the
       same value. */
    value unit = Val_unit;
    value p = lookup_primitive(prim, 1);
    return call_prim((struct prim *) closure_function(p), &unit);
  }
  value p = lookup_primitive(prim, n);
  int labelled = 0;
  for (int i = 0; i < n; i++)
    if (params[i].label[0] != '\0') labelled = 1;
  if (!labelled) return p;
  /* With labels: a closure calling the primitive,
     fun ~l0:x0 ... -> p x0 ... */
  struct list *fun_params = xmalloc(sizeof *fun_params);
  struct node *body = new_node(NK_Apply);
  body->apply.func = new_node(NK_Const);
  body->apply.func->const_.shared.state = SHARED_VALUE;
  body->apply.func->const_.shared.value = p;
  for (int i = 0; i < n; i++) {
    char name[32];
    snprintf(name, sizeof name, "x%d", i);
    struct node *pvar = new_node(NK_PVar);
    pvar->pvar.name = copy_string(name);
    struct node *param = new_node(NK_Param);
    param->param.label = params[i].label;
    param->param.optional = params[i].optional;
    param->param.pat = pvar;
    list_push(fun_params, param);
    struct node *var = new_node(NK_Var);
    var->var.name = pvar->pvar.name;
    list_push(&body->apply.args, var);
  }
  return function(fun_params, body, new_env(new_table(), NULL));
}

/* `module rec M1 : S1 = me1 and ...`: each Mi is first bound to an empty
   module, filled in once me_i is evaluated (code that runs later finds
   the components; using them too early is an error, like OCaml's
   Undefined_recursive_module). */
static struct env *eval_rec_modules(int n, struct rec_module *bindings,
                                    struct env *env, const char *path)
{
  struct table *placeholders = new_table();
  for (int i = 0; i < n; i++)
    table_set(placeholders, concat(MODULE, bindings[i].name),
              new_module(MOD_STRUCT, new_table()));
  env = new_env(placeholders, env);
  for (int i = 0; i < n; i++) {
    struct module *m = coerce(
      eval_module_expr(bindings[i].mexpr, env, subpath(path, bindings[i].name)),
      eval_module_type(bindings[i].mtype, env));
    struct module *placeholder = table_value(placeholders, i);
    table_update(placeholder->vars, m->vars);
  }
  return env;
}

struct env *eval_items(struct list *items, struct env *env, const char *path,
                       struct table **exports_result)
{
  struct table *exports = new_table();
  for (int i = 0; i < items->length; i++) {
    struct node *item = items->items[i];
    int exported = 1;
    switch (item->kind) {
    case NK_SLet:
      env = eval_let(item->s_let.rec, &item->s_let.bindings, env);
      break;
    case NK_SEval:
      eval_expr(item->s_eval.expr, env);
      continue;
    case NK_SType:
      env = declare_types(&item->s_type.decls, env, path);
      break;
    case NK_SException: {
      struct node *decl = item->s_exception.decl;
      if (item->s_exception.alias == NULL) {
        struct list decls = {0};
        list_push(&decls, decl);
        env = declare_extension_constructors(&decls, env, path);
      } else {
        struct loc none = {0};
        struct constructor *c = constructor(env, item->s_exception.alias, NULL,
                                            ARITY_UNKNOWN, none);
        struct table *vars = new_table();
        table_set(vars, concat(CONSTRUCTOR, decl->constructor_decl.name), c);
        table_set(vars, concat(EXCEPTION, decl->constructor_decl.name), c);
        env = new_env(vars, env);
      }
      break;
    }
    case NK_STypeExtension:
      env = declare_extension_constructors(&item->s_type_extension.decls, env,
                                           path);
      break;
    case NK_SExternal:
      env = env1(item->s_external.name,
                 (void *) make_external(item->s_external.prim,
                                        item->s_external.n_params,
                                        item->s_external.params),
                 env);
      break;
    case NK_SModule: {
      const char *key = concat(MODULE, item->s_module.name);
      struct node *mexpr = item->s_module.mexpr;
      if (mexpr->kind == NK_MPath)
        env = env1(key, module_alias(mexpr->mpath.names, env), env);
      else
        env = env1(key, eval_module_expr(mexpr, env,
                                         subpath(path, item->s_module.name)),
                   env);
      break;
    }
    case NK_SModuleType: {
      struct node *mtype = item->s_module_type.mtype;
      env = env1(concat(MODTYPE, item->s_module_type.name),
                 mtype == NULL ? NULL : eval_module_type(mtype, env), env);
      break;
    }
    case NK_SRecModules:
      env = eval_rec_modules(item->s_rec_modules.n_bindings,
                             item->s_rec_modules.bindings, env, path);
      break;
    case NK_SOpen:
      env = new_env(eval_module_expr(item->s_open.mexpr, env, NULL)->vars,
                    env);
      exported = 0;
      break;
    case NK_SInclude:
      env = new_env(eval_module_expr(item->s_include.mexpr, env, NULL)->vars,
                    env);
      break;
    default:
      fatal("cannot evaluate %s", node_kind_name[item->kind]);
    }
    if (exported) table_update(exports, env->vars);
    if (env->cache == NULL && env->parent != NULL) env->cache = new_table();
  }
  if (exports_result != NULL) *exports_result = exports;
  return env;
}

/* -- Module expressions ------------------------------------------------------ */

static struct module *apply_functor(struct module *f, struct module *arg)
{
  if (f->kind != MOD_FUNCTOR)
    fatal("applying a module that is not a functor");
  struct env *env = f->env;
  if (f->param != NULL) {
    for (int i = 0; i < f->arg_sigs.length; i++)
      arg = coerce(arg, f->arg_sigs.items[i]);
    arg = coerce(arg, f->param_sig);
    if (strcmp(f->param, "_") != 0)
      env = env1(concat(MODULE, f->param), arg, env);
  }
  struct module *result = eval_module_expr(f->body, env, f->body_path);
  for (int i = 0; i < f->result_sigs.length; i++)
    result = coerce(result, f->result_sigs.items[i]);
  return result;
}

struct module *eval_module_expr(struct node *mexpr, struct env *env,
                                const char *path)
{
  switch (mexpr->kind) {
  case NK_MStruct: {
    struct table *exports;
    eval_items(&mexpr->mstruct.items, env, path, &exports);
    return new_module(MOD_STRUCT, exports);
  }
  case NK_MPath:
    return module_path(env, mexpr->mpath.names->items,
                       mexpr->mpath.names->length);
  case NK_MFunctor: {
    struct module *f = new_module(MOD_FUNCTOR, NULL);
    f->param = mexpr->mfunctor.param;
    if (mexpr->mfunctor.mtype != NULL)
      f->param_sig = eval_module_type(mexpr->mfunctor.mtype, env);
    f->body = mexpr->mfunctor.body;
    f->env = env;
    if (path != NULL && f->param != NULL)
      f->body_path = concat(concat(concat(path, "("), f->param), ")");
    return f;
  }
  case NK_MApply: {
    /* the argument is evaluated first, as in ocamlc */
    struct module *arg = mexpr->mapply.arg == NULL ? NULL
      : eval_module_expr(mexpr->mapply.arg, env, NULL);
    return apply_functor(eval_module_expr(mexpr->mapply.func, env, NULL), arg);
  }
  case NK_MConstraint:
    return coerce(eval_module_expr(mexpr->mconstraint.mexpr, env, path),
                  eval_module_type(mexpr->mconstraint.mtype, env));
  case NK_MUnpack:
    return value_module(eval_expr(mexpr->munpack.expr, env));
  default:
    fatal("cannot evaluate module %s", node_kind_name[mexpr->kind]);
  }
}

/* -- Module types ------------------------------------------------------------ */

/* A copy of a table, without the entry `key`. */
static struct table *table_without(struct table *t, const char *key)
{
  struct table *copy = new_table();
  for (int i = 0; i < table_length(t); i++)
    if (strcmp(table_key(t, i), key) != 0)
      table_set(copy, table_key(t, i), table_value(t, i));
  return copy;
}

/* `sig with module N1.N2 = P` (the submodule is then unrestricted) or
   `sig with module N1.N2 := P` (the submodule is removed). */
static struct module *constrain_module(struct module *sig, const char **names,
                                       int n, int destructive)
{
  if (sig == NULL || sig->kind != MOD_SIGNATURE) return sig;
  const char *key = concat(MODULE, names[0]);
  struct table *vars;
  if (n == 1 && destructive) {
    vars = table_without(sig->vars, key);
  } else {
    vars = new_table();
    table_update(vars, sig->vars);
    void *sub = NULL;
    table_get(vars, key, &sub);
    table_set(vars, key, n > 1 ? constrain_module(sub, names + 1, n - 1,
                                                  destructive)
                               : NULL);
  }
  return new_module(MOD_SIGNATURE, vars);
}

/* The signature of a module value (`module type of M`). */
static struct module *signature_of(struct module *m)
{
  if (m == NULL || m->kind != MOD_STRUCT) return NULL;
  struct table *vars = new_table();
  for (int i = 0; i < table_length(m->vars); i++) {
    const char *key = table_key(m->vars, i);
    table_set(vars, key, has_prefix(key, MODTYPE) ? table_value(m->vars, i)
                                                  : NULL);
  }
  return new_module(MOD_SIGNATURE, vars);
}

/* `module type of struct include M1 include M2 ... end`, e.g. to extend a
   module of the stdlib (OCaml 5.6)? */
static int includes_of_paths(struct list *items)
{
  if (items->length == 0) return 0;
  for (int i = 0; i < items->length; i++) {
    struct node *item = items->items[i];
    if (item->kind != NK_SInclude || item->s_include.mexpr->kind != NK_MPath)
      return 0;
  }
  return 1;
}

/* The signature (or functor signature) of a module type, or NULL (no
   restriction). */
static struct module *eval_module_type(struct node *mtype, struct env *env)
{
  switch (mtype->kind) {
  case NK_MTSig:
    return eval_signature(&mtype->mtsig.items, env);
  case NK_MTPath:
    return env_lookup_in(env, MODTYPE, join_path(mtype->mtpath.names));
  case NK_MTFunctor: {
    struct module *param_sig = NULL;
    if (mtype->mtfunctor.param_type != NULL)
      param_sig = eval_module_type(mtype->mtfunctor.param_type, env);
    const char *param = mtype->mtfunctor.param;
    if (param != NULL && strcmp(param, "_") != 0 && param_sig != NULL
        && param_sig->kind == MOD_SIGNATURE)
      env = env1(concat(MODULE, param), param_sig, env);
    struct module *sig = new_module(MOD_FUNCTOR_SIG, NULL);
    sig->param_sig = param_sig;
    sig->result_sig = eval_module_type(mtype->mtfunctor.result, env);
    return sig;
  }
  case NK_MTWith: {
    struct module *sig = eval_module_type(mtype->mtwith.mtype, env);
    for (int i = 0; i < mtype->mtwith.n_modules; i++) {
      struct with_module *w = &mtype->mtwith.modules[i];
      sig = constrain_module(sig, w->path->items, w->path->length,
                             w->destructive);
    }
    return sig;
  }
  case NK_MTTypeOf: {
    struct node *m = mtype->mttypeof.mexpr;
    if (m->kind == NK_MPath)
      return signature_of(module_path(env, m->mpath.names->items,
                                      m->mpath.names->length));
    if (m->kind == NK_MStruct && includes_of_paths(&m->mstruct.items)) {
      /* the union of the signatures */
      struct table *vars = new_table();
      for (int i = 0; i < m->mstruct.items.length; i++) {
        struct strings *names =
          m->mstruct.items.items[i]->s_include.mexpr->mpath.names;
        struct module *sig = signature_of(module_path(env, names->items,
                                                      names->length));
        if (sig == NULL) return NULL;
        table_update(vars, sig->vars);
      }
      return new_module(MOD_SIGNATURE, vars);
    }
    /* e.g. `module type of struct include F(X) end`: computing it would
       mean evaluating the module (applying F). We don't restrict instead;
       in the compiler sources, such a module type is that of a module
       defined by the same expression. */
    return NULL;
  }
  case NK_MTAlias:
    return NULL;
  default:
    fatal("cannot evaluate module type %s", node_kind_name[mtype->kind]);
  }
}

/* The constructors (and their inline records' fields) of declarations. */
static void add_constructors(struct table *vars, struct list *decls)
{
  if (decls == NULL) return;
  for (int i = 0; i < decls->length; i++) {
    struct node *decl = decls->items[i];
    table_set(vars, concat(CONSTRUCTOR, decl->constructor_decl.name), NULL);
    struct list *record = decl->constructor_decl.record;
    for (int j = 0; record != NULL && j < record->length; j++)
      table_set(vars, concat(FIELD, record->items[j]->field_decl.name), NULL);
  }
}

struct module *eval_signature(struct list *items, struct env *env)
{
  struct table *vars = new_table();
  for (int i = 0; i < items->length; i++) {
    struct node *item = items->items[i];
    switch (item->kind) {
    case NK_SigValue:
      table_set(vars, item->sig_value.name, NULL);
      break;
    case NK_SigType:
      for (int j = 0; j < item->sig_type.decls.length; j++) {
        struct node *decl = item->sig_type.decls.items[j];
        table_set(vars, concat(TYPE, decl->type_decl.name), NULL);
        add_constructors(vars, decl->type_decl.constructors);
        struct list *fields = decl->type_decl.fields;
        for (int k = 0; fields != NULL && k < fields->length; k++)
          table_set(vars, concat(FIELD, fields->items[k]->field_decl.name),
                    NULL);
      }
      break;
    case NK_SigException: {
      struct list decls = {0};
      list_push(&decls, item->sig_exception.decl);
      add_constructors(vars, &decls);
      table_set(vars, concat(EXCEPTION,
                             item->sig_exception.decl->constructor_decl.name),
                NULL);
      break;
    }
    case NK_SigTypeExtension: {
      struct list *decls = &item->sig_type_extension.decls;
      add_constructors(vars, decls);
      for (int j = 0; j < decls->length; j++)
        table_set(vars, concat(EXCEPTION,
                               decls->items[j]->constructor_decl.name), NULL);
      break;
    }
    case NK_SigModule: {
      const char *key = concat(MODULE, item->sig_module.name);
      struct module *sig = eval_module_type(item->sig_module.mtype, env);
      table_set(vars, key, sig);
      if (sig != NULL && sig->kind == MOD_SIGNATURE) env = env1(key, sig, env);
      break;
    }
    case NK_SigModuleType: {
      const char *key = concat(MODTYPE, item->sig_module_type.name);
      struct node *mtype = item->sig_module_type.mtype;
      struct module *sig = mtype == NULL ? NULL : eval_module_type(mtype, env);
      table_set(vars, key, sig);
      env = env1(key, sig, env);
      break;
    }
    case NK_SigInclude: {
      struct module *sig = eval_module_type(item->sig_include.mtype, env);
      if (sig == NULL || sig->kind != MOD_SIGNATURE)
        fatal("include of a non-signature module type");
      table_update(vars, sig->vars);
      env = new_env(sig->vars, env);
      break;
    }
    case NK_SigOpen: {
      struct strings *names = item->sig_open.names;
      env = new_env(module_path(env, names->items, names->length)->vars, env);
      break;
    }
    default:
      fatal("cannot evaluate signature item %s", node_kind_name[item->kind]);
    }
  }
  return new_module(MOD_SIGNATURE, vars);
}

struct module *interface_module(struct list *items, struct env *env)
{
  struct table *vars = new_table();
  for (int i = 0; i < items->length; i++) {
    struct node *item = items->items[i];
    switch (item->kind) {
    case NK_SigType:
      env = declare_types(&item->sig_type.decls, env, NULL);
      table_update(vars, env->vars);
      break;
    case NK_SigModule: {
      struct node *mtype = item->sig_module.mtype;
      if (mtype->kind != NK_MTSig) break;       /* (only the types) */
      const char *key = concat(MODULE, item->sig_module.name);
      struct module *m = interface_module(&mtype->mtsig.items, env);
      table_set(vars, key, m);
      env = env1(key, m, env);
      break;
    }
    case NK_SigModuleType: {
      const char *key = concat(MODTYPE, item->sig_module_type.name);
      struct node *mtype = item->sig_module_type.mtype;
      struct module *sig = mtype == NULL ? NULL : eval_module_type(mtype, env);
      table_set(vars, key, sig);
      env = env1(key, sig, env);
      break;
    }
    case NK_SigOpen: {
      struct strings *names = item->sig_open.names;
      env = new_env(module_path(env, names->items, names->length)->vars, env);
      break;
    }
    case NK_SigValue: case NK_SigException: case NK_SigTypeExtension:
    case NK_SigInclude:
      break;                                    /* (only the types) */
    default:
      fatal("unsupported item in an interface-only unit: %s",
            node_kind_name[item->kind]);
    }
  }
  return new_module(MOD_STRUCT, vars);
}

struct module *coerce(struct module *m, struct module *sig)
{
  if (sig == NULL) return m;
  if (sig->kind == MOD_FUNCTOR_SIG) {
    if (m == NULL || m->kind != MOD_FUNCTOR) fatal("a functor was expected");
    struct module *f = new_module(MOD_FUNCTOR, NULL);
    *f = *m;
    f->arg_sigs = (struct pointers) {0};
    f->result_sigs = (struct pointers) {0};
    push(&f->arg_sigs, sig->param_sig);
    for (int i = 0; i < m->arg_sigs.length; i++)
      push(&f->arg_sigs, m->arg_sigs.items[i]);
    for (int i = 0; i < m->result_sigs.length; i++)
      push(&f->result_sigs, m->result_sigs.items[i]);
    push(&f->result_sigs, sig->result_sig);
    return f;
  }
  if (m == NULL || m->kind != MOD_STRUCT) fatal("a structure was expected");
  struct table *vars = new_table();
  for (int i = 0; i < table_length(sig->vars); i++) {
    const char *key = table_key(sig->vars, i);
    struct module *sub = table_value(sig->vars, i);
    void *component;
    if (has_prefix(key, MODTYPE) || has_prefix(key, TYPE)) {
      if (!table_get(m->vars, key, &component)) component = sub;
      table_set(vars, key, component);
    } else if (!table_get(m->vars, key, &component)) {
      fatal("the module has no component %s", key);
    } else if (has_prefix(key, MODULE)) {
      if (sub != NULL) component = resolve_module(component);
      table_set(vars, key, coerce(component, sub));
    } else {
      /* an exception, possibly hidden in the structure by a type declared
         after it */
      void *exception;
      const char *exception_key =
        has_prefix(key, CONSTRUCTOR)
        ? concat(EXCEPTION, key + strlen(CONSTRUCTOR)) : NULL;
      if (exception_key != NULL && table_has(sig->vars, exception_key)
          && table_get(m->vars, exception_key, &exception))
        component = exception;
      table_set(vars, key, component);
    }
  }
  return new_module(MOD_STRUCT, vars);
}
