/* See ast.h. */

#include <string.h>

#include "ast.h"
#include "util.h"

#define NODE_NAME(name) #name,
const char *node_kind_name[] = { NODE_KINDS(NODE_NAME) };
#undef NODE_NAME

struct node *new_node(enum node_kind kind)
{
  struct node *n = xmalloc(sizeof *n);
  n->kind = kind;
  return n;
}

void list_push(struct list *l, struct node *n)
{
  if (l->length == l->size) {
    int size = l->size == 0 ? 4 : 2 * l->size;
    struct node **items = xmalloc(size * sizeof *items);
    if (l->length > 0) memcpy(items, l->items, l->length * sizeof *items);
    l->items = items;     /* (the old array is not freed) */
    l->size = size;
  }
  l->items[l->length++] = n;
}

void strings_push(struct strings *s, const char *item)
{
  if (s->length == s->size) {
    int size = s->size == 0 ? 4 : 2 * s->size;
    const char **items = xmalloc(size * sizeof *items);
    if (s->length > 0) memcpy(items, s->items, s->length * sizeof *items);
    s->items = items;
    s->size = size;
  }
  s->items[s->length++] = item;
}

/* -- Walking the tree -------------------------------------------------------- */

static void push_node(struct pointers *out, struct node *n)
{
  if (n != NULL) push(out, n);
}

static void push_list(struct pointers *out, struct list *l)
{
  if (l == NULL) return;
  for (int i = 0; i < l->length; i++) push_node(out, l->items[i]);
}

static void push_named(struct pointers *out, int n, struct named_node *fields)
{
  for (int i = 0; i < n; i++) push_node(out, fields[i].node);
}

void node_children(struct node *n, struct pointers *out)
{
  switch (n->kind) {
  case NK_Construct: push_node(out, n->construct.arg); break;
  case NK_Tuple: push_list(out, &n->tuple.items); break;
  case NK_Variant: push_node(out, n->variant.arg); break;
  case NK_Record:
    push_named(out, n->record.n_fields, n->record.fields);
    push_node(out, n->record.base);
    break;
  case NK_Field: push_node(out, n->field.expr); break;
  case NK_SetField:
    push_node(out, n->set_field.expr);
    push_node(out, n->set_field.value);
    break;
  case NK_Array: push_list(out, &n->array.items); break;
  case NK_While:
    push_node(out, n->while_.cond);
    push_node(out, n->while_.body);
    break;
  case NK_For:
    push_node(out, n->for_.start);
    push_node(out, n->for_.stop);
    push_node(out, n->for_.body);
    break;
  case NK_Assert: push_node(out, n->assert_.cond); break;
  case NK_Lazy: push_node(out, n->lazy.expr); break;
  case NK_Apply:
    push_node(out, n->apply.func);
    push_list(out, &n->apply.args);
    break;
  case NK_Param:
    push_node(out, n->param.pat);
    push_node(out, n->param.default_);
    break;
  case NK_Fun:
    push_list(out, &n->fun.params);
    push_node(out, n->fun.body);
    break;
  case NK_Binding:
    push_node(out, n->binding.pat);
    push_node(out, n->binding.expr);
    break;
  case NK_Let:
    push_list(out, &n->let.bindings);
    push_node(out, n->let.body);
    break;
  case NK_Case:
    push_node(out, n->case_.pat);
    push_node(out, n->case_.guard);
    push_node(out, n->case_.body);
    break;
  case NK_Match:
    push_node(out, n->match.scrutinee);
    push_list(out, &n->match.cases);
    push_list(out, n->match.exn_cases);
    break;
  case NK_Try:
    push_node(out, n->try_.body);
    push_list(out, &n->try_.cases);
    break;
  case NK_LetModule:
    push_node(out, n->let_module.mexpr);
    push_node(out, n->let_module.body);
    break;
  case NK_LetOpen:
    push_node(out, n->let_open.mexpr);
    push_node(out, n->let_open.body);
    break;
  case NK_Pack: push_node(out, n->pack.mexpr); break;
  case NK_Object: push_list(out, &n->object.vals); break;
  case NK_AtomicLoc: push_node(out, n->atomic_loc.expr); break;
  case NK_LetException:
    push_node(out, n->let_exception.decl);
    push_node(out, n->let_exception.body);
    break;
  case NK_If:
    push_node(out, n->if_.cond);
    push_node(out, n->if_.then_);
    push_node(out, n->if_.else_);
    break;
  case NK_Sequence:
    push_node(out, n->sequence.first);
    push_node(out, n->sequence.second);
    break;
  case NK_PTuple: push_list(out, &n->ptuple.items); break;
  case NK_PConstruct: push_node(out, n->pconstruct.arg); break;
  case NK_PVariant: push_node(out, n->pvariant.arg); break;
  case NK_PRecord:
    push_named(out, n->precord.n_fields, n->precord.fields);
    break;
  case NK_PArray: push_list(out, &n->parray.items); break;
  case NK_PLazy: push_node(out, n->plazy.pat); break;
  case NK_PException: push_node(out, n->pexception.pat); break;
  case NK_PLocalOpen:
    push_node(out, n->plocal_open.mexpr);
    push_node(out, n->plocal_open.pat);
    break;
  case NK_PAlias: push_node(out, n->palias.pat); break;
  case NK_POr:
    push_node(out, n->por.left);
    push_node(out, n->por.right);
    break;
  case NK_ConstructorDecl: push_list(out, n->constructor_decl.record); break;
  case NK_TypeDecl:
    push_list(out, n->type_decl.constructors);
    push_list(out, n->type_decl.fields);
    break;
  case NK_MStruct: push_list(out, &n->mstruct.items); break;
  case NK_MFunctor:
    push_node(out, n->mfunctor.mtype);
    push_node(out, n->mfunctor.body);
    break;
  case NK_MApply:
    push_node(out, n->mapply.func);
    push_node(out, n->mapply.arg);
    break;
  case NK_MConstraint:
    push_node(out, n->mconstraint.mexpr);
    push_node(out, n->mconstraint.mtype);
    break;
  case NK_MUnpack: push_node(out, n->munpack.expr); break;
  case NK_MTSig: push_list(out, &n->mtsig.items); break;
  case NK_MTFunctor:
    push_node(out, n->mtfunctor.param_type);
    push_node(out, n->mtfunctor.result);
    break;
  case NK_MTWith: push_node(out, n->mtwith.mtype); break;
  case NK_MTTypeOf: push_node(out, n->mttypeof.mexpr); break;
  case NK_SigType: push_list(out, &n->sig_type.decls); break;
  case NK_SigException: push_node(out, n->sig_exception.decl); break;
  case NK_SigTypeExtension: push_list(out, &n->sig_type_extension.decls); break;
  case NK_SigModule: push_node(out, n->sig_module.mtype); break;
  case NK_SigModuleType: push_node(out, n->sig_module_type.mtype); break;
  case NK_SigInclude: push_node(out, n->sig_include.mtype); break;
  case NK_SType: push_list(out, &n->s_type.decls); break;
  case NK_SException: push_node(out, n->s_exception.decl); break;
  case NK_SModule: push_node(out, n->s_module.mexpr); break;
  case NK_SModuleType: push_node(out, n->s_module_type.mtype); break;
  case NK_SRecModules:
    for (int i = 0; i < n->s_rec_modules.n_bindings; i++) {
      push_node(out, n->s_rec_modules.bindings[i].mtype);
      push_node(out, n->s_rec_modules.bindings[i].mexpr);
    }
    break;
  case NK_SOpen: push_node(out, n->s_open.mexpr); break;
  case NK_SInclude: push_node(out, n->s_include.mexpr); break;
  case NK_STypeExtension: push_list(out, &n->s_type_extension.decls); break;
  case NK_SLet: push_list(out, &n->s_let.bindings); break;
  case NK_SEval: push_node(out, n->s_eval.expr); break;
  default: break;        /* no children */
  }
}
