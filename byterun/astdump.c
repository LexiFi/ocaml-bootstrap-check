/* astdump FILE: parse FILE (.ml or .mli) and print its items, one per line,
   in the canonical text form of compare_parser.py (see its docstring), to
   compare this parser with camlpyrun's. Each kind of node prints its
   fields in the order of its class in camlpyrun/syntax.py. */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "parser.h"

static void dump_node(struct node *n);

/* -- Values ------------------------------------------------------------------ */

static void escaped(const char *s, size_t length)
{
  for (size_t i = 0; i < length; i++) {
    unsigned char c = s[i];
    if (c >= '!' && c <= '~' && c != '\\') putchar(c);
    else printf("\\%02x", c);
  }
}

static void dump_string(const char *s)
{
  if (s == NULL) { printf("None"); return; }
  putchar('"');
  escaped(s, strlen(s));
  putchar('"');
}

static void dump_bool(int b) { printf(b ? "True" : "False"); }

/* A tuple ("(...)") or list ("[...]") of strings; NULL is None. */
static void dump_strings(struct strings *s, const char *brackets)
{
  if (s == NULL) { printf("None"); return; }
  putchar(brackets[0]);
  for (int i = 0; i < s->length; i++) {
    if (i) putchar(',');
    dump_string(s->items[i]);
  }
  putchar(brackets[1]);
}

/* A location: (file, line, column), and the end column for identifiers. */
static void dump_loc(struct loc loc, int with_end)
{
  if (loc.file == NULL) { printf("None"); return; }
  putchar('(');
  dump_string(loc.file);
  printf(",%ld,%d", loc.line, loc.col);
  if (with_end) printf(",%d", loc.end_col);
  putchar(')');
}

static void dump_list(struct list l)
{
  putchar('[');
  for (int i = 0; i < l.length; i++) {
    if (i) putchar(',');
    dump_node(l.items[i]);
  }
  putchar(']');
}

static void dump_optional_list(struct list *l)
{
  if (l == NULL) printf("None");
  else dump_list(*l);
}

static void dump_constant(struct constant c)
{
  switch (c.kind) {
  case CONST_INT: printf("%ld", c.i); break;
  case CONST_FLOAT: {
    unsigned long bits;
    memcpy(&bits, &c.f, sizeof bits);
    printf("F%016lx", bits);
    break;
  }
  case CONST_STRING:
    printf("b\"");
    escaped(c.s.data, c.s.length);
    putchar('"');
    break;
  case CONST_INT32: printf("Int32(%ld)", c.i); break;
  case CONST_INT64: printf("Int64(%ld)", c.i); break;
  case CONST_NATIVEINT: printf("Nativeint(%ld)", c.i); break;
  }
}

/* [(name, node), ...] */
static void dump_named_nodes(int n, struct named_node *items)
{
  putchar('[');
  for (int i = 0; i < n; i++) {
    if (i) putchar(',');
    putchar('(');
    dump_string(items[i].name);
    putchar(',');
    dump_node(items[i].node);
    putchar(')');
  }
  putchar(']');
}

static int compare_strings(const void *a, const void *b)
{
  return strcmp(*(const char **) a, *(const char **) b);
}

/* A frozenset of names, sorted (byte order, as Python's on latin-1). */
static void dump_name_set(struct strings s)
{
  const char **sorted = malloc((s.length + 1) * sizeof *sorted);
  memcpy(sorted, s.items, s.length * sizeof *sorted);
  qsort(sorted, s.length, sizeof *sorted, compare_strings);
  putchar('{');
  for (int i = 0; i < s.length; i++) {
    if (i) putchar(',');
    dump_string(sorted[i]);
  }
  putchar('}');
}

/* -- Nodes -------------------------------------------------------------- */

/* Name(field=value,...): `field` starts each field (after the first). */
static int first_field;

static void field(const char *name)
{
  if (!first_field) putchar(',');
  first_field = 0;
  printf("%s=", name);
}

static void dump_node(struct node *n)
{
  if (n == NULL) { printf("None"); return; }
  printf("%s(", node_kind_name[n->kind]);
  first_field = 1;
  switch (n->kind) {
  case NK_Const:
    field("value"); dump_constant(n->const_.value);
    break;
  case NK_Var:
    field("name"); dump_string(n->var.name);
    field("path"); dump_strings(n->var.path, "()");
    field("loc"); dump_loc(n->var.loc, 1);
    break;
  case NK_Construct:
    field("name"); dump_string(n->construct.name);
    field("arg"); dump_node(n->construct.arg);
    field("where"); dump_loc(n->construct.where, 0);
    field("annot"); dump_strings(n->construct.annot, "()");
    field("applied_in"); dump_string(n->construct.applied_in);
    break;
  case NK_Tuple:
    field("items"); dump_list(n->tuple.items);
    break;
  case NK_Variant:
    field("tag"); dump_string(n->variant.tag);
    field("arg"); dump_node(n->variant.arg);
    break;
  case NK_Record:
    field("fields"); dump_named_nodes(n->record.n_fields, n->record.fields);
    field("base"); dump_node(n->record.base);
    break;
  case NK_Field:
    field("expr"); dump_node(n->field.expr);
    field("name"); dump_string(n->field.name);
    field("where"); dump_loc(n->field.where, 0);
    break;
  case NK_SetField:
    field("expr"); dump_node(n->set_field.expr);
    field("name"); dump_string(n->set_field.name);
    field("value"); dump_node(n->set_field.value);
    break;
  case NK_Array:
    field("items"); dump_list(n->array.items);
    break;
  case NK_While:
    field("cond"); dump_node(n->while_.cond);
    field("body"); dump_node(n->while_.body);
    break;
  case NK_For:
    field("var"); dump_string(n->for_.var);
    field("start"); dump_node(n->for_.start);
    field("stop"); dump_node(n->for_.stop);
    field("upward"); dump_bool(n->for_.upward);
    field("body"); dump_node(n->for_.body);
    break;
  case NK_Assert:
    field("cond"); dump_node(n->assert_.cond);
    field("keyword_loc"); dump_loc(n->assert_.keyword_loc, 0);
    break;
  case NK_Lazy:
    field("expr"); dump_node(n->lazy.expr);
    break;
  case NK_Apply:
    field("func"); dump_node(n->apply.func);
    field("args"); dump_list(n->apply.args);
    field("labels"); dump_strings(n->apply.labels, "[]");
    break;
  case NK_Param:
    field("label"); dump_string(n->param.label);
    field("optional"); dump_bool(n->param.optional);
    field("pat"); dump_node(n->param.pat);
    field("default"); dump_node(n->param.default_);
    break;
  case NK_Fun:
    field("params"); dump_list(n->fun.params);
    field("body"); dump_node(n->fun.body);
    break;
  case NK_Binding:
    field("pat"); dump_node(n->binding.pat);
    field("expr"); dump_node(n->binding.expr);
    break;
  case NK_Let:
    field("rec"); dump_bool(n->let.rec);
    field("bindings"); dump_list(n->let.bindings);
    field("body"); dump_node(n->let.body);
    field("loc"); dump_loc(n->let.loc, 0);
    break;
  case NK_Case:
    field("pat"); dump_node(n->case_.pat);
    field("guard"); dump_node(n->case_.guard);
    field("body"); dump_node(n->case_.body);
    break;
  case NK_Match:
    field("scrutinee"); dump_node(n->match.scrutinee);
    field("cases"); dump_list(n->match.cases);
    field("loc"); dump_loc(n->match.loc, 0);
    field("exn_cases"); dump_optional_list(n->match.exn_cases);
    break;
  case NK_Try:
    field("body"); dump_node(n->try_.body);
    field("cases"); dump_list(n->try_.cases);
    break;
  case NK_LetModule:
    field("name"); dump_string(n->let_module.name);
    field("mexpr"); dump_node(n->let_module.mexpr);
    field("body"); dump_node(n->let_module.body);
    break;
  case NK_LetOpen:
    field("mexpr"); dump_node(n->let_open.mexpr);
    field("body"); dump_node(n->let_open.body);
    break;
  case NK_Pack:
    field("mexpr"); dump_node(n->pack.mexpr);
    break;
  case NK_Object:
    field("vals"); dump_list(n->object.vals);
    break;
  case NK_ExtensionConstructor:
    field("name"); dump_string(n->extension_constructor.name);
    break;
  case NK_AtomicLoc:
    field("expr"); dump_node(n->atomic_loc.expr);
    field("field"); dump_string(n->atomic_loc.field);
    break;
  case NK_LetException:
    field("decl"); dump_node(n->let_exception.decl);
    field("body"); dump_node(n->let_exception.body);
    break;
  case NK_If:
    field("cond"); dump_node(n->if_.cond);
    field("then_"); dump_node(n->if_.then_);
    field("else_"); dump_node(n->if_.else_);
    break;
  case NK_Sequence:
    field("first"); dump_node(n->sequence.first);
    field("second"); dump_node(n->sequence.second);
    break;

  case NK_PAny:
    field("loc"); dump_loc(n->pany.loc, 0);
    break;
  case NK_PVar:
    field("name"); dump_string(n->pvar.name);
    field("loc"); dump_loc(n->pvar.loc, 0);
    field("annot"); dump_strings(n->pvar.annot, "()");
    break;
  case NK_PConst:
    field("value"); dump_constant(n->pconst.value);
    field("loc"); dump_loc(n->pconst.loc, 0);
    break;
  case NK_PRange:
    field("low"); printf("%ld", n->prange.low);
    field("high"); printf("%ld", n->prange.high);
    field("loc"); dump_loc(n->prange.loc, 0);
    break;
  case NK_PTuple:
    field("items"); dump_list(n->ptuple.items);
    field("loc"); dump_loc(n->ptuple.loc, 0);
    break;
  case NK_PConstruct:
    field("name"); dump_string(n->pconstruct.name);
    field("arg"); dump_node(n->pconstruct.arg);
    field("loc"); dump_loc(n->pconstruct.loc, 0);
    field("siblings");
    if (n->pconstruct.siblings_kind == SIBLINGS_NONE) printf("None");
    else if (n->pconstruct.siblings_kind == SIBLINGS_EXCEPTION)
      dump_string("exception");
    else dump_name_set(n->pconstruct.siblings);
    field("annot"); dump_strings(n->pconstruct.annot, "()");
    field("where"); dump_loc(n->pconstruct.where, 0);
    break;
  case NK_PVariant:
    field("tag"); dump_string(n->pvariant.tag);
    field("arg"); dump_node(n->pvariant.arg);
    field("loc"); dump_loc(n->pvariant.loc, 0);
    break;
  case NK_PRecord:
    field("fields"); dump_named_nodes(n->precord.n_fields, n->precord.fields);
    field("loc"); dump_loc(n->precord.loc, 0);
    break;
  case NK_PArray:
    field("items"); dump_list(n->parray.items);
    field("loc"); dump_loc(n->parray.loc, 0);
    break;
  case NK_PLazy:
    field("pat"); dump_node(n->plazy.pat);
    field("loc"); dump_loc(n->plazy.loc, 0);
    break;
  case NK_PException:
    field("pat"); dump_node(n->pexception.pat);
    field("loc"); dump_loc(n->pexception.loc, 0);
    break;
  case NK_PUnpack:
    field("name"); dump_string(n->punpack.name);
    field("loc"); dump_loc(n->punpack.loc, 0);
    break;
  case NK_PLocalOpen:
    field("mexpr"); dump_node(n->plocal_open.mexpr);
    field("pat"); dump_node(n->plocal_open.pat);
    field("loc"); dump_loc(n->plocal_open.loc, 0);
    break;
  case NK_PType:
    field("names"); dump_strings(n->ptype.names, "()");
    field("loc"); dump_loc(n->ptype.loc, 0);
    break;
  case NK_PAlias:
    field("pat"); dump_node(n->palias.pat);
    field("name"); dump_string(n->palias.name);
    field("loc"); dump_loc(n->palias.loc, 0);
    break;
  case NK_POr:
    field("left"); dump_node(n->por.left);
    field("right"); dump_node(n->por.right);
    field("loc"); dump_loc(n->por.loc, 0);
    break;

  case NK_ConstructorDecl:
    field("name"); dump_string(n->constructor_decl.name);
    field("arity"); printf("%d", n->constructor_decl.arity);
    field("record"); dump_optional_list(n->constructor_decl.record);
    field("arg_types");
    if (n->constructor_decl.n_arg_types < 0) {
      printf("None");
    } else {
      putchar('[');
      for (int i = 0; i < n->constructor_decl.n_arg_types; i++) {
        if (i) putchar(',');
        dump_strings(n->constructor_decl.arg_types[i], "()");
      }
      putchar(']');
    }
    break;
  case NK_FieldDecl:
    field("name"); dump_string(n->field_decl.name);
    field("mutable"); dump_bool(n->field_decl.mutable_);
    field("is_float"); dump_bool(n->field_decl.is_float);
    field("type_path"); dump_strings(n->field_decl.type_path, "()");
    break;
  case NK_TypeDecl:
    field("name"); dump_string(n->type_decl.name);
    field("constructors"); dump_optional_list(n->type_decl.constructors);
    field("fields"); dump_optional_list(n->type_decl.fields);
    field("variant");
    if (n->type_decl.variant == NULL) {
      printf("None");
    } else {
      struct variant_info *v = n->type_decl.variant;
      putchar('(');
      dump_strings(&v->tags, "[]");
      printf(",[");
      for (int i = 0; i < v->n_includes; i++) {
        if (i) putchar(',');
        dump_strings(v->includes[i], "()");
      }
      printf("])");
    }
    field("unboxed"); dump_bool(n->type_decl.unboxed);
    field("file"); dump_string(n->type_decl.file);
    break;

  case NK_MStruct:
    field("items"); dump_list(n->mstruct.items);
    break;
  case NK_MPath:
    field("names"); dump_strings(n->mpath.names, "()");
    break;
  case NK_MFunctor:
    field("param"); dump_string(n->mfunctor.param);
    field("mtype"); dump_node(n->mfunctor.mtype);
    field("body"); dump_node(n->mfunctor.body);
    break;
  case NK_MApply:
    field("func"); dump_node(n->mapply.func);
    field("arg"); dump_node(n->mapply.arg);
    break;
  case NK_MConstraint:
    field("mexpr"); dump_node(n->mconstraint.mexpr);
    field("mtype"); dump_node(n->mconstraint.mtype);
    break;
  case NK_MUnpack:
    field("expr"); dump_node(n->munpack.expr);
    break;

  case NK_MTSig:
    field("items"); dump_list(n->mtsig.items);
    break;
  case NK_MTPath:
    field("names"); dump_strings(n->mtpath.names, "()");
    break;
  case NK_MTFunctor:
    field("param"); dump_string(n->mtfunctor.param);
    field("param_type"); dump_node(n->mtfunctor.param_type);
    field("result"); dump_node(n->mtfunctor.result);
    break;
  case NK_MTWith:
    field("mtype"); dump_node(n->mtwith.mtype);
    field("modules");
    putchar('[');
    for (int i = 0; i < n->mtwith.n_modules; i++) {
      if (i) putchar(',');
      putchar('(');
      dump_strings(n->mtwith.modules[i].path, "()");
      putchar(',');
      dump_bool(n->mtwith.modules[i].destructive);
      putchar(')');
    }
    putchar(']');
    break;
  case NK_MTTypeOf:
    field("mexpr"); dump_node(n->mttypeof.mexpr);
    break;
  case NK_MTAlias:
    field("names"); dump_strings(n->mtalias.names, "()");
    break;

  case NK_SigValue:
    field("name"); dump_string(n->sig_value.name);
    break;
  case NK_SigType:
    field("decls"); dump_list(n->sig_type.decls);
    break;
  case NK_SigException:
    field("decl"); dump_node(n->sig_exception.decl);
    break;
  case NK_SigTypeExtension:
    field("decls"); dump_list(n->sig_type_extension.decls);
    break;
  case NK_SigModule:
    field("name"); dump_string(n->sig_module.name);
    field("mtype"); dump_node(n->sig_module.mtype);
    break;
  case NK_SigModuleType:
    field("name"); dump_string(n->sig_module_type.name);
    field("mtype"); dump_node(n->sig_module_type.mtype);
    break;
  case NK_SigInclude:
    field("mtype"); dump_node(n->sig_include.mtype);
    break;
  case NK_SigOpen:
    field("names"); dump_strings(n->sig_open.names, "()");
    break;

  case NK_SType:
    field("decls"); dump_list(n->s_type.decls);
    break;
  case NK_SException:
    field("decl"); dump_node(n->s_exception.decl);
    field("alias"); dump_string(n->s_exception.alias);
    break;
  case NK_SExternal:
    field("name"); dump_string(n->s_external.name);
    field("params");
    putchar('[');
    for (int i = 0; i < n->s_external.n_params; i++) {
      if (i) putchar(',');
      putchar('(');
      dump_string(n->s_external.params[i].label);
      putchar(',');
      dump_bool(n->s_external.params[i].optional);
      putchar(')');
    }
    putchar(']');
    field("prim"); dump_string(n->s_external.prim);
    break;
  case NK_SModule:
    field("name"); dump_string(n->s_module.name);
    field("mexpr"); dump_node(n->s_module.mexpr);
    break;
  case NK_SModuleType:
    field("name"); dump_string(n->s_module_type.name);
    field("mtype"); dump_node(n->s_module_type.mtype);
    break;
  case NK_SRecModules:
    field("bindings");
    putchar('[');
    for (int i = 0; i < n->s_rec_modules.n_bindings; i++) {
      if (i) putchar(',');
      putchar('(');
      dump_string(n->s_rec_modules.bindings[i].name);
      putchar(',');
      dump_node(n->s_rec_modules.bindings[i].mtype);
      putchar(',');
      dump_node(n->s_rec_modules.bindings[i].mexpr);
      putchar(')');
    }
    putchar(']');
    break;
  case NK_SOpen:
    field("mexpr"); dump_node(n->s_open.mexpr);
    break;
  case NK_SInclude:
    field("mexpr"); dump_node(n->s_include.mexpr);
    break;
  case NK_STypeExtension:
    field("decls"); dump_list(n->s_type_extension.decls);
    break;
  case NK_SLet:
    field("rec"); dump_bool(n->s_let.rec);
    field("bindings"); dump_list(n->s_let.bindings);
    break;
  case NK_SEval:
    field("expr"); dump_node(n->s_eval.expr);
    break;
  }
  putchar(')');
  /* (the fields of the enclosing node go on) */
  first_field = 0;
}

static char *read_file(const char *path, size_t *length)
{
  FILE *f = fopen(path, "rb");
  if (f == NULL) { perror(path); exit(2); }
  fseek(f, 0, SEEK_END);
  long n = ftell(f);
  fseek(f, 0, SEEK_SET);
  char *text = malloc(n + 1);
  if (text == NULL || fread(text, 1, n, f) != (size_t) n) {
    perror(path);
    exit(2);
  }
  fclose(f);
  text[n] = '\0';
  *length = n;
  return text;
}

int main(int argc, char **argv)
{
  for (int i = 1; i < argc; i++) {
    size_t length;
    char *text = read_file(argv[i], &length);
    size_t n = strlen(argv[i]);
    int interface = n >= 4 && strcmp(argv[i] + n - 4, ".mli") == 0;
    struct list items = interface ? parse_interface(text, length, argv[i])
      : parse_implementation(text, length, argv[i]);
    for (int k = 0; k < items.length; k++) {
      dump_node(items.items[k]);
      putchar('\n');
    }
  }
  return 0;
}
