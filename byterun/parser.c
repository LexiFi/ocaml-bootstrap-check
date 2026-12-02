/* See parser.h. A translation of camlpyrun/parser.py: the same functions,
   in the same order, with the same names (methods of Parser take the
   parser as first argument). Python lists of nodes are `struct list`,
   tuples of names `struct strings`, None is NULL. */

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "parser.h"
#include "util.h"

/* -- Token classes ---------------------------------------------------------- */

/* Infix operators: their precedence (higher binds tighter) and whether
   they are right associative. Returns 0 if `k` is not one. */
static int binary_operator(enum token_kind k, int *prec, int *right)
{
  switch (k) {
  case TK_OR: case TK_BARBAR: *prec = 1; *right = 1; return 1;
  case TK_AMPERSAND: case TK_AMPERAMPER: *prec = 2; *right = 1; return 1;
  case TK_INFIXOP0: case TK_EQUAL: case TK_LESS: case TK_GREATER:
    *prec = 3; *right = 0; return 1;
  case TK_INFIXOP1: *prec = 4; *right = 1; return 1;
  case TK_COLONCOLON: *prec = 5; *right = 1; return 1;
  case TK_INFIXOP2: case TK_PLUS: case TK_MINUS: case TK_PLUSDOT:
  case TK_MINUSDOT: case TK_PLUSEQ:
    *prec = 6; *right = 0; return 1;
  case TK_INFIXOP3: case TK_STAR: case TK_PERCENT:
    *prec = 7; *right = 0; return 1;
  case TK_INFIXOP4: *prec = 8; *right = 1; return 1;
  default: return 0;
  }
}

/* Tokens that are operators (OPERATOR_NAMES in parser.py): the name of
   the identifier they stand for, NULL for those whose value is their name
   (INFIXOP0...), and "" if `k` is not an operator. */
static const char *operator_token_name(enum token_kind k)
{
  switch (k) {
  case TK_OR: return "or";
  case TK_BARBAR: return "||";
  case TK_AMPERSAND: return "&";
  case TK_AMPERAMPER: return "&&";
  case TK_EQUAL: return "=";
  case TK_LESS: return "<";
  case TK_GREATER: return ">";
  case TK_PLUS: return "+";
  case TK_MINUS: return "-";
  case TK_PLUSDOT: return "+.";
  case TK_MINUSDOT: return "-.";
  case TK_PLUSEQ: return "+=";
  case TK_STAR: return "*";
  case TK_PERCENT: return "%";
  case TK_COLONEQUAL: return ":=";
  case TK_BANG: return "!";
  case TK_INFIXOP0: case TK_INFIXOP1: case TK_INFIXOP2: case TK_INFIXOP3:
  case TK_INFIXOP4: case TK_PREFIXOP: case TK_HASHOP: case TK_LETOP:
  case TK_ANDOP:
    return NULL;
  default: return "";
  }
}

static int is_operator(enum token_kind k)
{
  const char *name = operator_token_name(k);
  return name == NULL || name[0] != '\0';
}

/* Tokens that can start an argument of an application (a "simple" expr). */
static int is_simple_expr_start(enum token_kind k)
{
  switch (k) {
  case TK_INT: case TK_FLOAT: case TK_CHAR: case TK_STRING: case TK_TRUE:
  case TK_FALSE: case TK_LIDENT: case TK_UIDENT: case TK_LPAREN:
  case TK_BEGIN: case TK_LBRACKET: case TK_LBRACE: case TK_BACKQUOTE:
  case TK_PREFIXOP: case TK_BANG: case TK_LBRACKETBAR: case TK_WHILE:
  case TK_FOR: case TK_LBRACKETPERCENT: case TK_OBJECT:
    return 1;
  default: return 0;
  }
}

/* Tokens starting a labelled argument or parameter. */
static int is_label_start(enum token_kind k)
{
  return k == TK_LABEL || k == TK_OPTLABEL || k == TK_TILDE ||
    k == TK_QUESTION;
}

/* Prefix keywords of applications (they cannot start an argument). */
static int is_application_keyword(enum token_kind k)
{
  return k == TK_ASSERT || k == TK_LAZY;
}

/* Keywords starting an expression that extends as far right as
   possible. */
static int is_keyword_expr_start(enum token_kind k)
{
  return k == TK_LET || k == TK_FUN || k == TK_FUNCTION || k == TK_MATCH ||
    k == TK_TRY || k == TK_IF || k == TK_LETOP;
}

/* Tokens that can start a simple pattern (e.g. a function parameter). */
static int is_simple_pattern_start(enum token_kind k)
{
  switch (k) {
  case TK_UNDERSCORE: case TK_LIDENT: case TK_UIDENT: case TK_LPAREN:
  case TK_LBRACKET: case TK_LBRACE: case TK_BACKQUOTE: case TK_INT:
  case TK_FLOAT: case TK_CHAR: case TK_STRING: case TK_TRUE: case TK_FALSE:
  case TK_MINUS: case TK_PLUS: case TK_LBRACKETBAR: case TK_HASH:
    return 1;
  default: return 0;
  }
}

/* Brackets, for skipping balanced token sequences (attributes, and some
   type expressions). */
static int is_opening_bracket(enum token_kind k)
{
  switch (k) {
  case TK_LBRACKET: case TK_LBRACKETBAR: case TK_LBRACKETLESS:
  case TK_LBRACKETGREATER: case TK_LBRACKETAT: case TK_LBRACKETATAT:
  case TK_LBRACKETATATAT: case TK_LBRACKETPERCENT:
  case TK_LBRACKETPERCENTPERCENT: case TK_LPAREN: case TK_LBRACE:
  case TK_LBRACELESS: case TK_BEGIN: case TK_STRUCT: case TK_SIG:
  case TK_OBJECT:
    return 1;
  default: return 0;
  }
}

static int is_closing_bracket(enum token_kind k)
{
  switch (k) {
  case TK_RBRACKET: case TK_BARRBRACKET: case TK_GREATERRBRACKET:
  case TK_RPAREN: case TK_RBRACE: case TK_GREATERRBRACE: case TK_END:
    return 1;
  default: return 0;
  }
}

/* Tokens that can appear before a type parameter: variance and
   injectivity annotations (+ - ! +! -! !+ !-). */
static int is_variance_token(enum token_kind k)
{
  return k == TK_PLUS || k == TK_MINUS || k == TK_BANG ||
    k == TK_PREFIXOP || k == TK_INFIXOP2;
}

/* Indexing: brackets after a DOTOP, the suffix of the operator's name,
   and the closing bracket. */
static int is_index_bracket(enum token_kind k)
{
  return k == TK_LPAREN || k == TK_LBRACKET || k == TK_LBRACE;
}

static const char *index_suffix(enum token_kind k)
{
  return k == TK_LPAREN ? "()" : k == TK_LBRACKET ? "[]" : "{}";
}

static enum token_kind index_closing(enum token_kind k)
{
  return k == TK_LPAREN ? TK_RPAREN : k == TK_LBRACKET ? TK_RBRACKET
    : TK_RBRACE;
}

/* Name of the parameter introduced by `function`; it cannot clash with a
   real identifier since it contains a space. */
#define FUNCTION_PARAM "function arg"

/* -- The parser ------------------------------------------------------------- */

struct parser {
  struct token *tokens;
  long count;
  long pos;
  /* The file parsed. (The tokens have the file given by line directives,
     if any: that is the file of locations, while type declarations need
     the real one, see TypeDecl.) */
  const char *file;
  struct strings *type_head;        /* see parse_annotation */
};

static struct loc location(struct token *tok)
{
  struct loc loc = {tok->file, tok->line, tok->col, 0};
  return loc;
}

/* The location of an identifier: also its end column. */
static struct loc var_location(struct token *tok)
{
  struct loc loc = {tok->file, tok->line, tok->col, tok->end_col};
  return loc;
}

static struct loc no_location(void)
{
  struct loc loc = {NULL, 0, 0, 0};
  return loc;
}

static void error_at(struct token *tok, const char *format, ...)
{
  va_list args;
  fprintf(stderr, "%s:%ld:%d: ", tok->file, tok->line, tok->col);
  va_start(args, format);
  vfprintf(stderr, format, args);
  va_end(args);
  fprintf(stderr, "\n");
  exit(2);
}

static struct token *peek(struct parser *p, long offset)
{
  long i = p->pos + offset;
  return &p->tokens[i < p->count ? i : p->count - 1];
}

static enum token_kind kind(struct parser *p, long offset)
{
  return peek(p, offset)->kind;
}

static struct token *advance(struct parser *p)
{
  struct token *tok = &p->tokens[p->pos];
  if (tok->kind != TK_EOF) p->pos++;
  return tok;
}

/* Consume the next token if it has the given kind (else NULL). */
static struct token *accept(struct parser *p, enum token_kind k)
{
  if (kind(p, 0) == k) return advance(p);
  return NULL;
}

static void error(struct parser *p, const char *message)
{
  struct token *tok = peek(p, 0);
  error_at(tok, "%s (at %s)", message ? message : "syntax error",
           token_kind_name[tok->kind]);
}

static struct token *expect(struct parser *p, enum token_kind k)
{
  if (kind(p, 0) != k) {
    char message[100];
    snprintf(message, sizeof message, "expected %s", token_kind_name[k]);
    error(p, message);
  }
  return advance(p);
}

/* The value of a token, as a string (its name, for identifiers). */
static const char *value(struct token *tok)
{
  return tok->text.data;
}

/* -- Constructing nodes ----------------------------------------------------- */

static struct node *make_var(const char *name, struct strings *path,
                             struct loc loc)
{
  struct node *n = new_node(NK_Var);
  n->var.name = name;
  n->var.path = path;
  n->var.loc = loc;
  return n;
}

static struct node *make_construct(const char *name, struct node *arg,
                                   struct loc where)
{
  struct node *n = new_node(NK_Construct);
  n->construct.name = name;
  n->construct.arg = arg;
  n->construct.where = where;
  return n;
}

static struct node *make_tuple(struct node *a, struct node *b)
{
  struct node *n = new_node(NK_Tuple);
  list_push(&n->tuple.items, a);
  list_push(&n->tuple.items, b);
  return n;
}

static struct node *make_apply(struct node *func, struct list args)
{
  struct node *n = new_node(NK_Apply);
  n->apply.func = func;
  n->apply.args = args;
  return n;
}

static struct node *make_apply2(struct node *func, struct node *a,
                                struct node *b)
{
  struct list args = {0, 0, NULL};
  list_push(&args, a);
  if (b != NULL) list_push(&args, b);
  return make_apply(func, args);
}

static struct node *make_param(const char *label, int optional,
                               struct node *pat, struct node *default_)
{
  struct node *n = new_node(NK_Param);
  n->param.label = label;
  n->param.optional = optional;
  n->param.pat = pat;
  n->param.default_ = default_;
  return n;
}

static struct node *make_pvar(const char *name, struct loc loc)
{
  struct node *n = new_node(NK_PVar);
  n->pvar.name = name;
  n->pvar.loc = loc;
  return n;
}

/* (syntax.py: PConstruct.where is its loc when it is made) */
static struct node *make_pconstruct(const char *name, struct node *arg,
                                    struct loc loc)
{
  struct node *n = new_node(NK_PConstruct);
  n->pconstruct.name = name;
  n->pconstruct.arg = arg;
  n->pconstruct.loc = loc;
  n->pconstruct.where = loc;
  return n;
}

static struct node *make_ptuple2(struct node *a, struct node *b,
                                 struct loc loc)
{
  struct node *n = new_node(NK_PTuple);
  list_push(&n->ptuple.items, a);
  list_push(&n->ptuple.items, b);
  n->ptuple.loc = loc;
  return n;
}

static struct node *make_por(struct node *left, struct node *right,
                             struct loc loc)
{
  struct node *n = new_node(NK_POr);
  n->por.left = left;
  n->por.right = right;
  n->por.loc = loc;
  return n;
}

static struct node *make_let(int rec, struct list bindings,
                             struct node *body, struct loc loc)
{
  struct node *n = new_node(NK_Let);
  n->let.rec = rec;
  n->let.bindings = bindings;
  n->let.body = body;
  n->let.loc = loc;
  return n;
}

static struct node *make_binding(struct node *pat, struct node *expr)
{
  struct node *n = new_node(NK_Binding);
  n->binding.pat = pat;
  n->binding.expr = expr;
  return n;
}

static struct node *make_case(struct node *pat, struct node *guard,
                              struct node *body)
{
  struct node *n = new_node(NK_Case);
  n->case_.pat = pat;
  n->case_.guard = guard;
  n->case_.body = body;
  return n;
}

static struct node *make_unit(void)
{
  return make_construct("()", NULL, no_location());
}

/* A tuple of names (a path), from a growing list of them. */
static struct strings *path_of(struct strings names)
{
  struct strings *path = xmalloc(sizeof *path);
  *path = names;
  return path;
}

static struct strings *path1(const char *name)
{
  struct strings *path = xmalloc(sizeof *path);
  strings_push(path, name);
  return path;
}

/* "M.N.C" from the names M, N, C */
static const char *dotted(struct strings names)
{
  const char *s = names.items[0];
  for (int i = 1; i < names.length; i++) s = concat(concat(s, "."), names.items[i]);
  return s;
}

/* The part after the last dot of a dotted name. */
static const char *last_component(const char *name)
{
  const char *dot = strrchr(name, '.');
  return dot == NULL ? name : dot + 1;
}

/* The field `loc` of a node, if it has one (see relocate). */
static struct loc *loc_field(struct node *n)
{
  switch (n->kind) {
  case NK_Let: return &n->let.loc;
  case NK_Match: return &n->match.loc;
  case NK_PAny: return &n->pany.loc;
  case NK_PVar: return &n->pvar.loc;
  case NK_PConst: return &n->pconst.loc;
  case NK_PRange: return &n->prange.loc;
  case NK_PTuple: return &n->ptuple.loc;
  case NK_PConstruct: return &n->pconstruct.loc;
  case NK_PVariant: return &n->pvariant.loc;
  case NK_PRecord: return &n->precord.loc;
  case NK_PArray: return &n->parray.loc;
  case NK_PLazy: return &n->plazy.loc;
  case NK_PException: return &n->pexception.loc;
  case NK_PUnpack: return &n->punpack.loc;
  case NK_PLocalOpen: return &n->plocal_open.loc;
  case NK_PType: return &n->ptype.loc;
  case NK_PAlias: return &n->palias.loc;
  case NK_POr: return &n->por.loc;
  default: return NULL;
  }
}

/* The parameters of a type, as given by its arrows (for `external`): a
   list of (label, optional). */
struct type_params {
  int length;
  struct external_param *items;
};

static struct type_params no_params(void)
{
  struct type_params ps = {0, NULL};
  return ps;
}

/* [(label, optional)] + rest */
static struct type_params prepend_param(const char *label, int optional,
                                        struct type_params rest)
{
  struct type_params ps;
  ps.length = rest.length + 1;
  ps.items = xmalloc(ps.length * sizeof *ps.items);
  ps.items[0].label = label;
  ps.items[0].optional = optional;
  for (int i = 0; i < rest.length; i++) ps.items[i + 1] = rest.items[i];
  return ps;
}

/* The parameters of a functor: (name, mtype); name NULL for `()`. */
struct functor_params {
  int length;
  const char **names;
  struct node **mtypes;
};

/* -- Forward declarations (the grammar is recursive) ------------------- */

static struct list parse_structure(struct parser *p, enum token_kind end);
static struct node *parse_structure_item(struct parser *p);
static struct node *parse_seq_expr(struct parser *p);
static struct node *parse_expr(struct parser *p);
static struct node *parse_binary(struct parser *p, int min_prec);
static struct node *parse_unary(struct parser *p);
static struct node *parse_application(struct parser *p);
static struct node *parse_labelled_arg(struct parser *p, const char **label);
static const char *parse_punned_label(struct parser *p);
static struct node *parse_simple_expr(struct parser *p);
static struct node *parse_postfix(struct parser *p, struct node *e);
static struct node *parse_simple_expr_base(struct parser *p);
static struct node *parse_keyword_expr(struct parser *p);
static struct list parse_cases(struct parser *p);
static struct list parse_let_bindings(struct parser *p);
static struct strings *parse_optional_type_annotation(struct parser *p);
static struct list parse_params(struct parser *p);
static struct node *parse_pattern(struct parser *p);
static struct node *parse_tuple_pattern(struct parser *p);
static struct list parse_tuple_pattern_items(struct parser *p);
static struct node *parse_cons_pattern(struct parser *p);
static struct node *parse_constructor_pattern(struct parser *p);
static struct node *parse_simple_pattern(struct parser *p);
static struct type_params parse_poly_type(struct parser *p);
static struct type_params parse_core_type(struct parser *p);
static struct strings *parse_annotation(struct parser *p);
static struct type_params parse_arrow_type(struct parser *p);
static struct type_params parse_app_type(struct parser *p);
static struct strings *parse_type_path(struct parser *p);
static struct type_params parse_atom_type(struct parser *p);
static struct list parse_type_declarations(struct parser *p);
static struct variant_info *parse_manifest(struct parser *p);
static struct node *try_parse_type_extension(struct parser *p);
static const char *parse_constructor_path(struct parser *p);
static struct node *parse_constructor_declaration(struct parser *p);
static struct node *parse_module_binding_body(struct parser *p,
                                              enum token_kind sep);
static struct functor_params parse_functor_params(struct parser *p);
static struct node *parse_module_expr(struct parser *p);
static struct node *parse_package_type(struct parser *p);
static struct node *parse_module_type(struct parser *p);
static struct strings *parse_mtype_path(struct parser *p);
static struct list parse_signature(struct parser *p, enum token_kind end);

static void split_exception_cases(struct list cases, struct list *values,
                                  struct list **exceptions);
static struct node *functor_expr(struct functor_params params,
                                 struct node *body);
static struct node *functor_type(struct functor_params params,
                                 struct node *result);
static struct node *list_expr(struct list items);
static struct node *list_pattern(struct list items, struct loc loc);
static struct node *make_fun(struct list params, struct node *body);
static int is_index_getter(struct node *var);
static struct node *index_setter(struct node *var);
static const char *operator_name(struct token *tok);
static struct constant negate(struct constant c);
static struct node *unary_operator(enum token_kind k, struct node *arg);
static struct constant constant(struct token *tok);
static void record_siblings(struct list cases);
static void mark_exception_cases(struct list *cases);
static struct strings *application_hints(struct node *head,
                                         struct list args,
                                         struct strings labels);
static void annotate(struct node *e, struct strings *path);
static void annotate_pattern(struct node *p, struct strings *path);
static struct strings *type_name(struct token *tokens, long length);

/* -- Token helpers ---------------------------------------------------------- */

/* Give `node` (in parentheses, or begin ... end) the location of the
   parentheses, from `opening` to the closing one, the token just read
   (see syntax.py): for an identifier, its start and end columns (__LOC__
   and the like), otherwise its start. */
static struct node *relocate(struct parser *p, struct node *n,
                             struct token *opening)
{
  struct token *closing = &p->tokens[p->pos - 1];
  if (n->kind == NK_Var) {
    struct loc loc = {opening->file, opening->line, opening->col,
                      closing->end_col};
    n->var.loc = loc;
  } else if (loc_field(n) != NULL) {
    *loc_field(n) = location(opening);
  }
  return n;
}

/* `item; ...; item [;]` up to the token `closing` (read): the items. */
static struct list parse_semi_list(struct parser *p,
                                   struct node *(*parse_item)(struct parser *),
                                   enum token_kind closing)
{
  struct list items = {0, 0, NULL};
  while (kind(p, 0) != closing) {
    list_push(&items, parse_item(p));
    if (!accept(p, TK_SEMI)) break;
  }
  expect(p, closing);
  return items;
}

/* Skip an opening bracket and everything up to the matching closing
   bracket. */
static void skip_balanced(struct parser *p)
{
  int depth = 0;
  for (;;) {
    struct token *tok = advance(p);
    if (is_opening_bracket(tok->kind)) {
      depth++;
    } else if (is_closing_bracket(tok->kind)) {
      depth--;
      if (depth == 0) return;
    } else if (tok->kind == TK_EOF) {
      error(p, "unbalanced brackets");
    }
  }
}

/* Skip attributes `[@...]` (of an expression, a pattern, a type...). */
static void skip_attributes(struct parser *p)
{
  while (kind(p, 0) == TK_LBRACKETAT) skip_balanced(p);
}

/* At `[@...` or `[@@...`: the (dotted) name of the attribute. */
static const char *attribute_name(struct parser *p)
{
  const char *name = "";
  int i = 1;
  while (kind(p, i) == TK_LIDENT || kind(p, i) == TK_UIDENT) {
    name = name[0] == '\0' ? value(peek(p, i))
      : concat(concat(name, "."), value(peek(p, i)));
    if (kind(p, i + 1) != TK_DOT) break;
    i += 2;
  }
  return name;
}

/* Skip attributes `[@@...]` (of an item of a structure or signature). */
static void skip_item_attributes(struct parser *p)
{
  while (kind(p, 0) == TK_LBRACKETATAT) skip_balanced(p);
}

static const char *parse_ident(struct parser *p)
{
  struct token *tok = advance(p);
  if (tok->kind != TK_UIDENT && tok->kind != TK_LIDENT) {
    p->pos--;
    error(p, "expected an identifier");
  }
  return value(tok);
}

/* Are we at `op )`, after a `(`? (as in `( + )` or `( .%() )`) */
static int at_operator_in_parens(struct parser *p)
{
  if (kind(p, 0) == TK_DOTOP && is_index_bracket(kind(p, 1))) return 1;
  return is_operator(kind(p, 0)) && kind(p, 1) == TK_RPAREN;
}

/* `op )` after a `(`: return the name of the operator. */
static const char *parse_operator_in_parens(struct parser *p)
{
  struct token *tok = advance(p);
  if (tok->kind == TK_DOTOP) {
    /* ( .%() ), ( .%[]<- )... */
    const char *name = concat(concat(".", value(tok)),
                              index_suffix(kind(p, 0)));
    expect(p, index_closing(advance(p)->kind));
    if (accept(p, TK_LESSMINUS)) name = concat(name, "<-");
    expect(p, TK_RPAREN);
    return name;
  }
  expect(p, TK_RPAREN);
  return operator_name(tok);
}

/* -- Structures ------------------------------------------------------------- */

/* Structure items, up to the token `end` (not consumed): a whole
   implementation file, or the contents of `struct ... end`. */
static struct list parse_structure(struct parser *p, enum token_kind end)
{
  struct list items = {0, 0, NULL};
  for (;;) {
    while (accept(p, TK_SEMISEMI)) {}
    if (kind(p, 0) == end) return items;
    list_push(&items, parse_structure_item(p));
  }
}

static struct node *parse_structure_item(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  struct node *n;
  if (k == TK_LBRACKETATATAT) {
    /* A floating attribute: an item that does nothing. */
    skip_balanced(p);
    n = new_node(NK_SEval);
    n->s_eval.expr = make_unit();
    return n;
  }
  if (k == TK_TYPE) {
    advance(p);
    struct node *extension = try_parse_type_extension(p);
    if (extension != NULL) return extension;
    n = new_node(NK_SType);
    n->s_type.decls = parse_type_declarations(p);
    return n;
  }
  if (k == TK_EXTERNAL) {
    advance(p);
    skip_attributes(p);
    const char *name;
    if (accept(p, TK_LPAREN)) name = parse_operator_in_parens(p);
    else name = value(expect(p, TK_LIDENT));
    expect(p, TK_COLON);
    struct type_params params = parse_poly_type(p);
    expect(p, TK_EQUAL);
    const char *prim = value(expect(p, TK_STRING)); /* the bytecode one */
    while (accept(p, TK_STRING)) {}
    skip_item_attributes(p);
    n = new_node(NK_SExternal);
    n->s_external.name = name;
    n->s_external.n_params = params.length;
    n->s_external.params = params.items;
    n->s_external.prim = prim;
    return n;
  }
  if (k == TK_EXCEPTION) {
    advance(p);
    skip_attributes(p);
    struct node *decl = parse_constructor_declaration(p);
    const char *alias = NULL;
    if (accept(p, TK_EQUAL)) alias = parse_constructor_path(p);
    skip_item_attributes(p);
    n = new_node(NK_SException);
    n->s_exception.decl = decl;
    n->s_exception.alias = alias;
    return n;
  }
  if (k == TK_MODULE && kind(p, 1) == TK_TYPE) {
    advance(p);
    advance(p);
    const char *name = parse_ident(p);
    struct node *mtype = accept(p, TK_EQUAL) ? parse_module_type(p) : NULL;
    skip_item_attributes(p);
    n = new_node(NK_SModuleType);
    n->s_module_type.name = name;
    n->s_module_type.mtype = mtype;
    return n;
  }
  if (k == TK_MODULE && kind(p, 1) == TK_REC) {
    advance(p);
    advance(p);
    n = new_node(NK_SRecModules);
    for (;;) {
      struct rec_module b;
      b.name = value(expect(p, TK_UIDENT));
      expect(p, TK_COLON);
      b.mtype = parse_module_type(p);
      expect(p, TK_EQUAL);
      b.mexpr = parse_module_expr(p);
      skip_item_attributes(p);
      /* (append b to the bindings) */
      struct rec_module *bindings =
        xmalloc((n->s_rec_modules.n_bindings + 1) * sizeof *bindings);
      for (int i = 0; i < n->s_rec_modules.n_bindings; i++)
        bindings[i] = n->s_rec_modules.bindings[i];
      bindings[n->s_rec_modules.n_bindings++] = b;
      n->s_rec_modules.bindings = bindings;
      if (!accept(p, TK_AND)) return n;
    }
  }
  if (k == TK_MODULE &&
      (kind(p, 1) == TK_UIDENT || kind(p, 1) == TK_UNDERSCORE)) {
    /* (module _ = M: evaluated for its effects, bound to no name) */
    advance(p);
    const char *name = value(advance(p));
    if (name == NULL) name = "_";
    struct node *mexpr = parse_module_binding_body(p, TK_EQUAL);
    skip_item_attributes(p);
    n = new_node(NK_SModule);
    n->s_module.name = name;
    n->s_module.mexpr = mexpr;
    return n;
  }
  if (k == TK_OPEN || k == TK_INCLUDE) {
    advance(p);
    accept(p, TK_BANG);                         /* open! M */
    skip_attributes(p);
    struct node *mexpr = parse_module_expr(p);
    skip_item_attributes(p);
    if (k == TK_OPEN) {
      n = new_node(NK_SOpen);
      n->s_open.mexpr = mexpr;
    } else {
      n = new_node(NK_SInclude);
      n->s_include.mexpr = mexpr;
    }
    return n;
  }
  if (k == TK_LET && kind(p, 1) != TK_EXCEPTION && kind(p, 1) != TK_MODULE &&
      kind(p, 1) != TK_OPEN) {
    struct token *let = advance(p);
    skip_attributes(p);
    int rec = accept(p, TK_REC) != NULL;
    struct list bindings = parse_let_bindings(p);
    if (accept(p, TK_IN)) {
      /* Not a definition after all: a `let ... in ...` expression. */
      struct node *body = parse_seq_expr(p);
      n = new_node(NK_SEval);
      n->s_eval.expr = make_let(rec, bindings, body, location(let));
      return n;
    }
    n = new_node(NK_SLet);
    n->s_let.rec = rec;
    n->s_let.bindings = bindings;
    return n;
  }
  n = new_node(NK_SEval);
  n->s_eval.expr = parse_seq_expr(p);
  return n;
}

/* -- Expressions ------------------------------------------------------------ */

/* `e1; e2; ...` (a trailing `;` is allowed). */
static int starts_expr(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  return is_simple_expr_start(k) || is_keyword_expr_start(k) ||
    is_application_keyword(k) || k == TK_MINUS || k == TK_MINUSDOT ||
    k == TK_PLUS || k == TK_PLUSDOT;
}

static struct node *parse_seq_expr(struct parser *p)
{
  struct node *e = parse_expr(p);
  if (accept(p, TK_SEMI) && starts_expr(p)) {
    struct node *n = new_node(NK_Sequence);
    n->sequence.first = e;
    n->sequence.second = parse_seq_expr(p);
    return n;
  }
  return e;
}

/* `e1, ..., en` (or just e1). */
static struct node *parse_tuple_component(struct parser *p);

static struct node *parse_tuple(struct parser *p)
{
  struct list items = {0, 0, NULL};
  list_push(&items, parse_tuple_component(p));
  while (accept(p, TK_COMMA)) list_push(&items, parse_tuple_component(p));
  if (items.length == 1) return items.items[0];
  struct node *n = new_node(NK_Tuple);
  n->tuple.items = items;
  return n;
}

/* An expression without `;` at the top: `:=`, `<-` and below. */
static struct node *parse_expr(struct parser *p)
{
  struct node *lhs = parse_tuple(p);
  if (kind(p, 0) == TK_COLONEQUAL) {
    advance(p);
    struct node *rhs = parse_expr(p);
    return make_apply2(make_var(":=", NULL, no_location()), lhs, rhs);
  }
  if (kind(p, 0) == TK_LESSMINUS) {
    struct token *tok = advance(p);
    struct node *rhs = parse_expr(p);
    if (lhs->kind == NK_Field) {
      struct node *n = new_node(NK_SetField);
      n->set_field.expr = lhs->field.expr;
      n->set_field.name = lhs->field.name;
      n->set_field.value = rhs;
      return n;
    }
    if (lhs->kind == NK_Apply && lhs->apply.func->kind == NK_Var &&
        is_index_getter(lhs->apply.func)) {
      struct list args = {0, 0, NULL};
      for (int i = 0; i < lhs->apply.args.length; i++)
        list_push(&args, lhs->apply.args.items[i]);
      list_push(&args, rhs);
      return make_apply(index_setter(lhs->apply.func), args);
    }
    error_at(tok, "invalid left-hand side for <-");
  }
  return lhs;
}

/* A component of a tuple. Components of labelled tuples (`~x`, `~x:e`)
   are ordinary components at run time: labels are dropped (the compiler
   sources write them in the order of the type). */
static struct node *parse_tuple_component(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  if (k == TK_LABEL) {
    advance(p);
    return parse_binary(p, 0);
  }
  if (k == TK_TILDE && (kind(p, 1) == TK_LIDENT || kind(p, 1) == TK_LPAREN)) {
    const char *label;
    return parse_labelled_arg(p, &label);
  }
  return parse_binary(p, 0);
}

/* Precedence climbing over the binary operators. */
static struct node *parse_binary(struct parser *p, int min_prec)
{
  struct node *lhs = parse_unary(p);
  for (;;) {
    skip_attributes(p);                         /* `expr [@attr]` */
    struct token *tok = peek(p, 0);
    int prec, right;
    if (!binary_operator(tok->kind, &prec, &right) || prec < min_prec)
      return lhs;
    advance(p);
    struct node *rhs = parse_binary(p, right ? prec : prec + 1);
    if (tok->kind == TK_COLONCOLON)
      lhs = make_construct("::", make_tuple(lhs, rhs), no_location());
    else
      lhs = make_apply2(make_var(operator_name(tok), NULL, no_location()),
                        lhs, rhs);
  }
}

static struct node *parse_unary(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  if (is_keyword_expr_start(k)) return parse_keyword_expr(p);
  if (k == TK_MINUS || k == TK_MINUSDOT || k == TK_PLUS || k == TK_PLUSDOT) {
    advance(p);
    struct node *arg = parse_unary(p);
    return unary_operator(k, arg);
  }
  return parse_application(p);
}

static struct node *parse_variant_tag_expr(struct parser *p);
static struct node *parse_uident_expr(struct parser *p);
static const char *parse_variant_tag(struct parser *p);

static struct node *parse_application(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  struct node *head;
  if (k == TK_UIDENT) {
    head = parse_uident_expr(p);
    if (head->kind == NK_Construct) {
      /* Constructor application: `C arg` takes one simple expression. */
      if (is_simple_expr_start(kind(p, 0)))
        head->construct.arg = parse_simple_expr(p);
    } else {
      head = parse_postfix(p, head);
    }
  } else if (is_application_keyword(k)) {
    struct token *tok = advance(p);
    struct node *arg = parse_simple_expr(p);
    struct node *n;
    if (k == TK_ASSERT) {
      n = new_node(NK_Assert);
      n->assert_.cond = arg;
      n->assert_.keyword_loc = location(tok);
    } else {
      n = new_node(NK_Lazy);
      n->lazy.expr = arg;
    }
    return n;
  } else if (kind(p, 0) == TK_BACKQUOTE) {
    head = parse_variant_tag_expr(p);
  } else {
    head = parse_simple_expr(p);
  }
  struct list args = {0, 0, NULL};
  struct strings labels = {0, 0, NULL};
  for (;;) {
    k = kind(p, 0);
    if (is_simple_expr_start(k)) {
      strings_push(&labels, "");
      list_push(&args, parse_simple_expr(p));
    } else if (is_label_start(k)) {
      const char *label;
      struct node *arg = parse_labelled_arg(p, &label);
      strings_push(&labels, label);
      list_push(&args, arg);
    } else {
      break;
    }
  }
  if (args.length > 0) {
    struct strings *final_labels = application_hints(head, args, labels);
    int all_unlabelled = 1;
    for (int i = 0; i < final_labels->length; i++)
      if (final_labels->items[i][0] != '\0') all_unlabelled = 0;
    struct node *n = make_apply(head, args);
    n->apply.labels = all_unlabelled ? NULL : final_labels;
    return n;
  }
  return head;
}

/* `` `A `` or `` `A e `` at the head of an application. */
static struct node *parse_variant_tag_expr(struct parser *p)
{
  struct node *n = new_node(NK_Variant);
  n->variant.tag = parse_variant_tag(p);
  if (is_simple_expr_start(kind(p, 0))) n->variant.arg = parse_simple_expr(p);
  return n;
}

/* `~l`, `~l:e`, `~(l : t)`, `?l`, `?l:e`, `?(l : t)`: return the
   expression, and the label ("~l" or "?l") in *label. */
static struct node *parse_labelled_arg(struct parser *p, const char **label)
{
  struct token *tok = advance(p);
  const char *prefix =
    tok->kind == TK_LABEL || tok->kind == TK_TILDE ? "~" : "?";
  if (tok->kind == TK_LABEL || tok->kind == TK_OPTLABEL) {
    *label = concat(prefix, value(tok));
    return parse_simple_expr(p);
  }
  const char *name = parse_punned_label(p);
  *label = concat(prefix, name);
  return make_var(name, NULL, no_location());
}

/* After `~` or `?`: `x` or `(x : t)`; returns x. */
static const char *parse_punned_label(struct parser *p)
{
  if (!accept(p, TK_LPAREN)) return value(expect(p, TK_LIDENT));
  const char *name = value(expect(p, TK_LIDENT));
  if (accept(p, TK_COLON)) parse_core_type(p);
  expect(p, TK_RPAREN);
  return name;
}

/* `` `Name ``: return the name. */
static const char *parse_variant_tag(struct parser *p)
{
  expect(p, TK_BACKQUOTE);
  struct token *tok = advance(p);
  if (tok->kind != TK_UIDENT && tok->kind != TK_LIDENT) {
    p->pos--;
    error(p, "expected a polymorphic variant tag");
  }
  return value(tok);
}

/* A simple expression, followed by any number of field accesses `e.f`
   and indexing operations `e.(i)`, `e.[i]`, `e.%(i)`. */
static struct node *parse_simple_expr(struct parser *p)
{
  return parse_postfix(p, parse_simple_expr_base(p));
}

static int at_field_label(struct parser *p, int i);
static const char *parse_field_label(struct parser *p);
static int at_qualified_index_operator(struct parser *p);

/* `(e)`, `[e]` or `{e}` after a dot. */
static struct node *parse_index(struct parser *p)
{
  enum token_kind close = index_closing(advance(p)->kind);
  struct node *e = parse_seq_expr(p);
  expect(p, close);
  return e;
}

/* Field accesses and indexing operations after `e`. */
static struct node *parse_postfix(struct parser *p, struct node *e)
{
  for (;;) {
    enum token_kind k = kind(p, 0), k1 = kind(p, 1);
    if (k == TK_DOT && (k1 == TK_LIDENT || k1 == TK_UIDENT) &&
        at_field_label(p, 1)) {
      advance(p);
      struct loc where = location(peek(p, 0));
      struct node *n = new_node(NK_Field);
      n->field.expr = e;
      n->field.name = parse_field_label(p);
      n->field.where = where;
      e = n;
    } else if (k == TK_DOT && (k1 == TK_LPAREN || k1 == TK_LBRACKET)) {
      advance(p);
      const char *module = k1 == TK_LPAREN ? "Array" : "String";
      struct node *get = make_var("get", path1(module), no_location());
      e = make_apply2(get, e, parse_index(p));
    } else if (k == TK_DOTOP && is_index_bracket(k1)) {
      /* user-defined indexing operator, e.g. .%() or .%{} */
      const char *op = value(advance(p));
      const char *name = concat(concat(".", op), index_suffix(k1));
      e = make_apply2(make_var(name, NULL, no_location()), e, parse_index(p));
    } else if (k == TK_DOT && at_qualified_index_operator(p)) {
      /* the same, from a module: e.M.%(i), e.M.N.%[i] */
      advance(p);
      struct strings path = {0, 0, NULL};
      strings_push(&path, value(advance(p)));
      while (kind(p, 0) == TK_DOT) {
        advance(p);
        strings_push(&path, value(advance(p)));
      }
      const char *op = value(advance(p));
      const char *name = concat(concat(".", op), index_suffix(kind(p, 0)));
      e = make_apply2(make_var(name, path_of(path), no_location()), e,
                      parse_index(p));
    } else {
      return e;
    }
  }
}

/* At `.M.N.%(`? (`.M` is lexed DOT UIDENT, `.%` DOTOP) */
static int at_qualified_index_operator(struct parser *p)
{
  int i = 1;
  while (kind(p, i) == TK_UIDENT) {
    if (kind(p, i + 1) == TK_DOTOP) return is_index_bracket(kind(p, i + 2));
    if (kind(p, i + 1) != TK_DOT) return 0;
    i += 2;
  }
  return 0;
}

/* Is there a field label `f` or `M.N.f` at offset i? */
static int at_field_label(struct parser *p, int i)
{
  while (kind(p, i) == TK_UIDENT && kind(p, i + 1) == TK_DOT) i += 2;
  return kind(p, i) == TK_LIDENT;
}

/* `f` or `M.N.f`: return the (dotted) name. */
static const char *parse_field_label(struct parser *p)
{
  struct strings names = {0, 0, NULL};
  while (kind(p, 0) == TK_UIDENT) {
    strings_push(&names, value(advance(p)));
    expect(p, TK_DOT);
  }
  strings_push(&names, value(expect(p, TK_LIDENT)));
  return dotted(names);
}

/* At an uppercase identifier: a constructor `M.C` (returned as a Construct
   without argument), a value `M.x` or `M.( + )`, or a local open `M.(e)`,
   `M.[e]`, `M.{e}`, `M.[|e|]`. */
static struct node *parse_uident_expr(struct parser *p)
{
  struct token *first = expect(p, TK_UIDENT);
  struct strings names = {0, 0, NULL};
  strings_push(&names, value(first));
  while (kind(p, 0) == TK_DOT) {
    enum token_kind k1 = kind(p, 1);
    if (k1 == TK_UIDENT) {
      advance(p);
      strings_push(&names, value(advance(p)));
    } else if (k1 == TK_LIDENT) {
      advance(p);
      struct token *tok = advance(p);
      return make_var(value(tok), path_of(names), var_location(tok));
    } else if (k1 == TK_LPAREN) {
      advance(p);
      struct token *lparen = advance(p);
      if (at_operator_in_parens(p))
        return make_var(parse_operator_in_parens(p), path_of(names),
                        no_location());
      struct node *body;
      if (accept(p, TK_RPAREN)) {
        body = make_unit();
      } else {
        body = parse_seq_expr(p);
        if (accept(p, TK_COLON)) parse_core_type(p);
        expect(p, TK_RPAREN);
      }
      struct node *mpath = new_node(NK_MPath);
      mpath->mpath.names = path_of(names);
      struct node *n = new_node(NK_LetOpen);
      n->let_open.mexpr = mpath;
      n->let_open.body = relocate(p, body, lparen);
      return n;
    } else if (k1 == TK_LBRACKET || k1 == TK_LBRACE || k1 == TK_LBRACKETBAR) {
      advance(p);
      struct node *mpath = new_node(NK_MPath);
      mpath->mpath.names = path_of(names);
      struct node *n = new_node(NK_LetOpen);
      n->let_open.mexpr = mpath;
      n->let_open.body = parse_simple_expr_base(p);
      return n;
    } else {
      break;
    }
  }
  return make_construct(dotted(names), NULL, location(first));
}

static struct node *parse_record_expr(struct parser *p);

static struct node *parse_simple_expr_base(struct parser *p)
{
  struct token *tok = advance(p);
  enum token_kind k = tok->kind;
  struct node *n;
  if (k == TK_INT || k == TK_FLOAT || k == TK_CHAR || k == TK_STRING) {
    n = new_node(NK_Const);
    n->const_.value = constant(tok);
    return n;
  }
  if (k == TK_TRUE) return make_construct("true", NULL, no_location());
  if (k == TK_FALSE) return make_construct("false", NULL, no_location());
  if (k == TK_LIDENT) return make_var(value(tok), NULL, var_location(tok));
  if (k == TK_UIDENT) {
    p->pos--;
    return parse_uident_expr(p);
  }
  if (k == TK_BACKQUOTE) {
    p->pos--;
    n = new_node(NK_Variant);
    n->variant.tag = parse_variant_tag(p);
    return n;
  }
  if (k == TK_OBJECT) {
    n = new_node(NK_Object);
    while (!accept(p, TK_END)) {
      if (!accept(p, TK_VAL))
        error(p, "only objects with instance variables and no methods "
              "are supported");
      accept(p, TK_MUTABLE);
      expect(p, TK_LIDENT);
      expect(p, TK_EQUAL);
      list_push(&n->object.vals, parse_seq_expr(p));
    }
    return n;
  }
  if (k == TK_LBRACKETPERCENT) {
    struct strings *name = parse_mtype_path(p);
    if (name->length == 1 &&
        strcmp(name->items[0], "extension_constructor") == 0) {
      const char *constructor = parse_constructor_path(p);
      expect(p, TK_RBRACKET);
      n = new_node(NK_ExtensionConstructor);
      n->extension_constructor.name = constructor;
      return n;
    }
    if (!(name->length == 2 && strcmp(name->items[0], "atomic") == 0 &&
          strcmp(name->items[1], "loc") == 0))
      error_at(tok, "unsupported extension %s", dotted(*name));
    struct node *e = parse_seq_expr(p);
    expect(p, TK_RBRACKET);
    if (e->kind != NK_Field) error_at(tok, "[%%atomic.loc] expects a field");
    n = new_node(NK_AtomicLoc);
    n->atomic_loc.expr = e->field.expr;
    n->atomic_loc.field = e->field.name;
    return n;
  }
  if (k == TK_LBRACKETBAR) {
    n = new_node(NK_Array);
    n->array.items = parse_semi_list(p, parse_expr, TK_BARRBRACKET);
    return n;
  }
  if (k == TK_WHILE) {
    n = new_node(NK_While);
    n->while_.cond = parse_seq_expr(p);
    expect(p, TK_DO);
    n->while_.body = parse_seq_expr(p);
    expect(p, TK_DONE);
    return n;
  }
  if (k == TK_FOR) {
    n = new_node(NK_For);
    n->for_.var = accept(p, TK_UNDERSCORE) ? NULL
      : value(expect(p, TK_LIDENT));
    expect(p, TK_EQUAL);
    n->for_.start = parse_seq_expr(p);
    struct token *upward = advance(p);
    if (upward->kind != TK_TO && upward->kind != TK_DOWNTO)
      error_at(upward, "expected to or downto");
    n->for_.stop = parse_seq_expr(p);
    expect(p, TK_DO);
    n->for_.body = parse_seq_expr(p);
    expect(p, TK_DONE);
    n->for_.upward = upward->kind == TK_TO;
    return n;
  }
  if (k == TK_PREFIXOP || k == TK_BANG) {
    /* binds tighter than field access and indexing: !r.f is (!r).f */
    struct node *arg = parse_simple_expr_base(p);
    return make_apply2(make_var(operator_name(tok), NULL, no_location()), arg,
                       NULL);
  }
  if (k == TK_BEGIN) {
    if (accept(p, TK_END)) return make_unit();
    struct node *e = parse_seq_expr(p);
    expect(p, TK_END);
    return relocate(p, e, tok);
  }
  if (k == TK_LPAREN) {
    if (accept(p, TK_RPAREN)) return make_unit();
    if (at_operator_in_parens(p))
      return make_var(parse_operator_in_parens(p), NULL, no_location());
    if (accept(p, TK_MODULE)) {
      /* (module M), (module M : S): a first-class module */
      struct node *mexpr = parse_module_expr(p);
      if (accept(p, TK_COLON)) {
        struct node *c = new_node(NK_MConstraint);
        c->mconstraint.mexpr = mexpr;
        c->mconstraint.mtype = parse_package_type(p);
        mexpr = c;
      }
      expect(p, TK_RPAREN);
      n = new_node(NK_Pack);
      n->pack.mexpr = mexpr;
      return n;
    }
    struct node *e = parse_seq_expr(p);
    /* Type constraints and coercions: (e : t), (e :> t), (e : t :> u) */
    if (accept(p, TK_COLON)) annotate(e, parse_annotation(p));
    if (accept(p, TK_COLONGREATER)) parse_core_type(p);
    expect(p, TK_RPAREN);
    return relocate(p, e, tok);
  }
  if (k == TK_LBRACE) return parse_record_expr(p);
  if (k == TK_LBRACKET)
    return list_expr(parse_semi_list(p, parse_expr, TK_RBRACKET));
  p->pos--;
  error(p, NULL);
  return NULL;
}

/* After `{`: `f1 = e1; ...}` or `e with f1 = e1; ...}`. A field without
   `= e` stands for `f = f` (punning). */
static struct node *parse_record_expr(struct parser *p)
{
  struct node *n = new_node(NK_Record);
  int i = 0;
  while (kind(p, i) == TK_UIDENT && kind(p, i + 1) == TK_DOT) i += 2;
  enum token_kind after = kind(p, i + 1);
  if (!(kind(p, i) == TK_LIDENT &&
        (after == TK_EQUAL || after == TK_SEMI || after == TK_RBRACE ||
         after == TK_COLON))) {
    n->record.base = parse_simple_expr(p);
    expect(p, TK_WITH);
  }
  struct pointers fields = {0, 0, NULL};
  while (kind(p, 0) != TK_RBRACE) {
    struct named_node *f = xmalloc(sizeof *f);
    f->name = parse_field_label(p);
    if (accept(p, TK_COLON)) parse_core_type(p);
    if (accept(p, TK_EQUAL)) f->node = parse_expr(p);
    else f->node = make_var(last_component(f->name), NULL, no_location());
    push(&fields, f);
    if (!accept(p, TK_SEMI)) break;
  }
  expect(p, TK_RBRACE);
  if (fields.length == 0) error(p, "expected a record field");
  n->record.n_fields = fields.length;
  n->record.fields = xmalloc(fields.length * sizeof *n->record.fields);
  for (int j = 0; j < fields.length; j++)
    n->record.fields[j] = *(struct named_node *) fields.items[j];
  return n;
}

static struct node *parse_letop_binding(struct parser *p,
                                        struct node **expr);
static struct node *parse_constructor_declaration(struct parser *p);
static struct type_params parse_app_type(struct parser *p);

static struct node *parse_keyword_expr(struct parser *p)
{
  struct token *tok = advance(p);
  enum token_kind k = tok->kind;
  struct node *n;
  skip_attributes(p);                           /* e.g. let[@inline] ... */
  if (k == TK_LET) {
    if (accept(p, TK_MODULE)) {
      const char *name = accept(p, TK_UNDERSCORE) ? "_"
        : value(expect(p, TK_UIDENT));
      struct node *mexpr = parse_module_binding_body(p, TK_EQUAL);
      expect(p, TK_IN);
      n = new_node(NK_LetModule);
      n->let_module.name = name;
      n->let_module.mexpr = mexpr;
      n->let_module.body = parse_seq_expr(p);
      return n;
    }
    if (accept(p, TK_OPEN)) {
      accept(p, TK_BANG);
      struct node *mexpr = parse_module_expr(p);
      expect(p, TK_IN);
      n = new_node(NK_LetOpen);
      n->let_open.mexpr = mexpr;
      n->let_open.body = parse_seq_expr(p);
      return n;
    }
    if (accept(p, TK_EXCEPTION)) {
      struct node *decl = parse_constructor_declaration(p);
      expect(p, TK_IN);
      n = new_node(NK_LetException);
      n->let_exception.decl = decl;
      n->let_exception.body = parse_seq_expr(p);
      return n;
    }
    int rec = accept(p, TK_REC) != NULL;
    struct list bindings = parse_let_bindings(p);
    expect(p, TK_IN);
    struct node *body = parse_seq_expr(p);
    return make_let(rec, bindings, body, location(tok));
  }
  if (k == TK_LETOP) {
    /* let* p1 = e1 and* p2 = e2 in body is
       ( let* ) (( and* ) e1 e2) (fun (p1, p2) -> body), except that, as
       in ocamlc (Translcore.transl_letop), e1 is evaluated before e2:
       let left = e1 in let right = e2 in ( and* ) left right */
    struct node *e;
    struct node *pat = parse_letop_binding(p, &e);
    while (kind(p, 0) == TK_ANDOP) {
      const char *op = value(advance(p));
      struct node *e2;
      struct node *pat2 = parse_letop_binding(p, &e2);
      pat = make_ptuple2(pat, pat2, *loc_field(pat));
      const char *left = "letop left", *right = "letop right"; /* no clash */
      struct list inner_bindings = {0, 0, NULL};
      list_push(&inner_bindings, make_binding(make_pvar(right, no_location()),
                                              e2));
      struct node *inner = make_let(
        0, inner_bindings,
        make_apply2(make_var(op, NULL, no_location()),
                    make_var(left, NULL, no_location()),
                    make_var(right, NULL, no_location())),
        no_location());
      struct list outer_bindings = {0, 0, NULL};
      list_push(&outer_bindings, make_binding(make_pvar(left, no_location()),
                                              e));
      e = make_let(0, outer_bindings, inner, no_location());
    }
    expect(p, TK_IN);
    struct node *body = parse_seq_expr(p);
    struct node *fun = new_node(NK_Fun);
    list_push(&fun->fun.params, make_param("", 0, pat, NULL));
    fun->fun.body = body;
    return make_apply2(make_var(value(tok), NULL, no_location()), e, fun);
  }
  if (k == TK_FUN) {
    long start = p->pos;
    struct list params = parse_params(p);
    if (p->pos == start) error(p, "expected a parameter");
    if (accept(p, TK_COLON)) parse_app_type(p);    /* fun x : t -> e */
    expect(p, TK_MINUSGREATER);
    return make_fun(params, parse_seq_expr(p));
  }
  if (k == TK_FUNCTION) {
    struct list cases = parse_cases(p);
    struct node *match = new_node(NK_Match);
    match->match.scrutinee = make_var(FUNCTION_PARAM, NULL, no_location());
    match->match.cases = cases;
    match->match.loc = location(tok);
    n = new_node(NK_Fun);
    list_push(&n->fun.params,
              make_param("", 0, make_pvar(FUNCTION_PARAM, no_location()),
                         NULL));
    n->fun.body = match;
    return n;
  }
  if (k == TK_MATCH) {
    struct node *scrutinee = parse_seq_expr(p);
    expect(p, TK_WITH);
    struct list cases;
    struct list *exn_cases;
    split_exception_cases(parse_cases(p), &cases, &exn_cases);
    if (exn_cases != NULL) mark_exception_cases(exn_cases);
    n = new_node(NK_Match);
    n->match.scrutinee = scrutinee;
    n->match.cases = cases;
    n->match.loc = location(tok);
    n->match.exn_cases = exn_cases;
    return n;
  }
  if (k == TK_TRY) {
    struct node *body = parse_seq_expr(p);
    expect(p, TK_WITH);
    struct list cases = parse_cases(p);
    mark_exception_cases(&cases);
    n = new_node(NK_Try);
    n->try_.body = body;
    n->try_.cases = cases;
    return n;
  }
  if (k == TK_IF) {
    n = new_node(NK_If);
    n->if_.cond = parse_seq_expr(p);
    expect(p, TK_THEN);
    n->if_.then_ = parse_expr(p);
    n->if_.else_ = accept(p, TK_ELSE) ? parse_expr(p) : NULL;
    return n;
  }
  p->pos--;
  error(p, NULL);
  return NULL;
}

/* -- Let bindings, match cases, function parameters ------------------------ */

/* `p [: t] = e`, or `x` (for `x = x`), after let* or and*: the pattern,
   and the expression in *expr. */
static struct node *parse_letop_binding(struct parser *p, struct node **expr)
{
  struct node *pat = parse_pattern(p);
  parse_optional_type_annotation(p);
  if (!accept(p, TK_EQUAL)) {
    if (pat->kind != NK_PVar) error(p, "expected =");
    *expr = make_var(pat->pvar.name, NULL, no_location());
    return pat;
  }
  *expr = parse_seq_expr(p);
  return pat;
}

static struct node *parse_case(struct parser *p);

/* `[|] p1 [when g1] -> e1 | ... | pn [when gn] -> en` */
static struct list parse_cases(struct parser *p)
{
  struct list cases = {0, 0, NULL};
  accept(p, TK_BAR);
  list_push(&cases, parse_case(p));
  while (accept(p, TK_BAR)) list_push(&cases, parse_case(p));
  record_siblings(cases);
  return cases;
}

static struct node *parse_case(struct parser *p)
{
  struct node *pat = parse_pattern(p);
  struct node *guard = accept(p, TK_WHEN) ? parse_seq_expr(p) : NULL;
  struct token *arrow = expect(p, TK_MINUSGREATER);
  if (kind(p, 0) == TK_DOT) {
    /* A refutation case `p -> .`: the type checker proved that no value
       matches p; it is never reached. */
    advance(p);
    struct node *a = new_node(NK_Assert);
    a->assert_.cond = make_construct("false", NULL, no_location());
    a->assert_.keyword_loc = location(arrow);
    return make_case(pat, guard, a);
  }
  return make_case(pat, guard, parse_seq_expr(p));
}

static struct node *parse_let_binding(struct parser *p);

/* `b1 and b2 and ...` after `let [rec]`. */
static struct list parse_let_bindings(struct parser *p)
{
  struct list bindings = {0, 0, NULL};
  list_push(&bindings, parse_let_binding(p));
  while (accept(p, TK_AND)) {
    skip_attributes(p);                         /* and[@attr] ... */
    list_push(&bindings, parse_let_binding(p));
  }
  return bindings;
}

/* `pat [: t] = e` or `f p1 ... pn [: t] = e` (sugar for `f = fun p1 ... pn
   -> e`). */
static struct node *parse_let_binding(struct parser *p)
{
  struct node *pat = parse_pattern(p);
  struct node *binding;
  if (pat->kind == NK_PVar && kind(p, 0) != TK_EQUAL &&
      kind(p, 0) != TK_COLON) {
    struct list params = parse_params(p);
    struct strings *typ = parse_optional_type_annotation(p);
    expect(p, TK_EQUAL);
    struct node *body = parse_seq_expr(p);
    annotate(body, typ);
    binding = make_binding(pat, make_fun(params, body));
  } else {
    struct strings *typ = parse_optional_type_annotation(p);
    expect(p, TK_EQUAL);
    binding = make_binding(pat, parse_seq_expr(p));
    annotate(binding->binding.expr, typ);
  }
  skip_item_attributes(p);
  return binding;
}

/* `: t`, `: 'a. t`, `: type a. t`, `:> t` or `: t :> u`, if present;
   returns the head of t (see parse_annotation). */
static struct strings *parse_optional_type_annotation(struct parser *p)
{
  struct strings *head = NULL;
  if (accept(p, TK_COLON)) {
    if (accept(p, TK_TYPE)) {
      while (accept(p, TK_LIDENT)) {}
      expect(p, TK_DOT);
      parse_core_type(p);
    } else {
      parse_poly_type(p);
    }
    head = p->type_head;
  }
  if (accept(p, TK_COLONGREATER)) parse_core_type(p);
  return head;
}

static struct node *parse_labelled_param(struct parser *p);

/* Function parameters, as many as there are: a list of Param. Locally
   abstract types `(type a b)` are skipped. */
static struct list parse_params(struct parser *p)
{
  struct list params = {0, 0, NULL};
  for (;;) {
    enum token_kind k = kind(p, 0);
    if (k == TK_LPAREN && kind(p, 1) == TK_TYPE)
      skip_balanced(p);
    else if (is_simple_pattern_start(k))
      list_push(&params, make_param("", 0, parse_simple_pattern(p), NULL));
    else if (is_label_start(k))
      list_push(&params, parse_labelled_param(p));
    else
      return params;
  }
}

/* `~l`, `~l:p`, `~(l : t)`, `?l`, `?l:p`, `?(l [: t] [= e])`,
   `?l:(p [: t] [= e])`. */
static struct node *parse_labelled_param(struct parser *p)
{
  struct token *tok = advance(p);
  int optional = tok->kind == TK_OPTLABEL || tok->kind == TK_QUESTION;
  if (tok->kind == TK_LABEL || tok->kind == TK_OPTLABEL) {
    const char *label = value(tok);
    if (optional && kind(p, 0) == TK_LPAREN) {
      /* ?l:(p = e) : the parentheses may hold a default */
      struct token *lparen = advance(p);
      struct node *pat = parse_pattern(p);
      if (accept(p, TK_COLON)) parse_core_type(p);
      struct node *default_ = accept(p, TK_EQUAL) ? parse_expr(p) : NULL;
      expect(p, TK_RPAREN);
      return make_param(label, 1, relocate(p, pat, lparen), default_);
    }
    return make_param(label, optional, parse_simple_pattern(p), NULL);
  }
  if (kind(p, 0) == TK_LPAREN) {
    /* ~(x : t), ?(x : t = e) */
    struct token *lparen = advance(p);
    struct token *name_tok = expect(p, TK_LIDENT);
    if (accept(p, TK_COLON)) parse_core_type(p);
    struct node *default_ = NULL;
    if (optional && accept(p, TK_EQUAL)) default_ = parse_expr(p);
    expect(p, TK_RPAREN);
    struct node *pat = make_pvar(value(name_tok), location(lparen));
    return make_param(value(name_tok), optional, pat, default_);
  }
  struct token *name_tok = expect(p, TK_LIDENT);
  return make_param(value(name_tok), optional,
                    make_pvar(value(name_tok), location(name_tok)), NULL);
}

/* -- Patterns ---------------------------------------------------------------- */

/* A full pattern: `as` and below. */
static struct node *parse_or_pattern(struct parser *p);

static struct node *parse_pattern(struct parser *p)
{
  struct token *start = peek(p, 0);
  struct node *pat = parse_or_pattern(p);
  while (accept(p, TK_AS)) {
    const char *name = value(expect(p, TK_LIDENT));
    struct node *alias = new_node(NK_PAlias);
    alias->palias.pat = pat;
    alias->palias.name = name;
    alias->palias.loc = location(start);
    pat = alias;
    /* The alias may be the left operand of a looser operator: `p as x ::
       l`, `p as x, q`, `p as x | q`. */
    for (;;) {
      if (accept(p, TK_COLONCOLON)) {
        struct node *tail = parse_cons_pattern(p);
        pat = make_pconstruct("::", make_ptuple2(pat, tail, no_location()),
                              location(start));
      } else if (accept(p, TK_COMMA)) {
        struct node *t = new_node(NK_PTuple);
        list_push(&t->ptuple.items, pat);
        struct list rest = parse_tuple_pattern_items(p);
        for (int i = 0; i < rest.length; i++)
          list_push(&t->ptuple.items, rest.items[i]);
        t->ptuple.loc = location(start);
        pat = t;
      } else if (accept(p, TK_BAR)) {
        pat = make_por(pat, parse_tuple_pattern(p), location(start));
      } else {
        break;
      }
    }
  }
  return pat;
}

static struct node *parse_or_pattern(struct parser *p)
{
  struct token *start = peek(p, 0);
  struct node *pat = parse_tuple_pattern(p);
  while (accept(p, TK_BAR))
    pat = make_por(pat, parse_tuple_pattern(p), location(start));
  return pat;
}

static struct node *parse_tuple_pattern_component(struct parser *p);

static struct node *parse_tuple_pattern(struct parser *p)
{
  struct token *start = peek(p, 0);
  struct node *pat = parse_tuple_pattern_component(p);
  if (accept(p, TK_COMMA)) {
    struct node *t = new_node(NK_PTuple);
    list_push(&t->ptuple.items, pat);
    struct list rest = parse_tuple_pattern_items(p);
    for (int i = 0; i < rest.length; i++)
      list_push(&t->ptuple.items, rest.items[i]);
    t->ptuple.loc = location(start);
    return t;
  }
  return pat;
}

/* The patterns after the first comma of a tuple pattern. */
static struct list parse_tuple_pattern_items(struct parser *p)
{
  struct list items = {0, 0, NULL};
  list_push(&items, parse_tuple_pattern_component(p));
  while (accept(p, TK_COMMA))
    list_push(&items, parse_tuple_pattern_component(p));
  return items;
}

/* A component of a tuple pattern; labels of labelled tuples (`~x`, `~x:p`,
   `~(x : t)`) are dropped, see parse_tuple_component. */
static struct node *parse_tuple_pattern_component(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  if (k == TK_LABEL) {
    advance(p);
    return parse_cons_pattern(p);
  }
  if (k == TK_TILDE) {
    struct token *tok = advance(p);
    return make_pvar(parse_punned_label(p), location(tok));
  }
  if (k == TK_DOTDOT) error(p, "open labelled tuple patterns are not supported");
  return parse_cons_pattern(p);
}

static struct node *parse_cons_pattern(struct parser *p)
{
  struct token *start = peek(p, 0);
  struct node *pat = parse_constructor_pattern(p);
  if (accept(p, TK_COLONCOLON)) {
    struct node *tail = parse_cons_pattern(p);
    return make_pconstruct("::", make_ptuple2(pat, tail, no_location()),
                           location(start));
  }
  return pat;
}

static int at_constructor_argument(struct parser *p)
{
  return is_simple_pattern_start(kind(p, 0)) || kind(p, 0) == TK_LAZY;
}

static int at_pattern_local_open(struct parser *p);

/* Constructor applications. As in OCaml, the argument of a constructor
   may itself be a constructor application: `Some Right x` is `Some (Right
   x)`. */
static struct node *parse_constructor_pattern(struct parser *p)
{
  struct node *n;
  if (kind(p, 0) == TK_EXCEPTION) {
    struct token *tok = advance(p);
    n = new_node(NK_PException);
    n->pexception.pat = parse_constructor_pattern(p);
    n->pexception.loc = location(tok);
    return n;
  }
  if (kind(p, 0) == TK_LAZY) {
    struct token *tok = advance(p);
    n = new_node(NK_PLazy);
    n->plazy.pat = parse_simple_pattern(p);
    n->plazy.loc = location(tok);
    return n;
  }
  if (kind(p, 0) == TK_UIDENT && !at_pattern_local_open(p)) {
    struct token *tok = peek(p, 0);
    const char *name = parse_constructor_path(p);
    struct node *arg = NULL;
    if (at_constructor_argument(p)) arg = parse_constructor_pattern(p);
    return make_pconstruct(name, arg, location(tok));
  }
  if (kind(p, 0) == TK_BACKQUOTE) {
    struct token *tok = peek(p, 0);
    n = new_node(NK_PVariant);
    n->pvariant.tag = parse_variant_tag(p);
    if (at_constructor_argument(p))
      n->pvariant.arg = parse_constructor_pattern(p);
    n->pvariant.loc = location(tok);
    return n;
  }
  return parse_simple_pattern(p);
}

/* Are we at `M.N.(`, `M.N.{`, `M.N.[` or `M.N.[|` in a pattern? */
static int at_pattern_local_open(struct parser *p)
{
  int i = 0;
  while (kind(p, i) == TK_UIDENT && kind(p, i + 1) == TK_DOT) {
    enum token_kind k = kind(p, i + 2);
    if (k == TK_LPAREN || k == TK_LBRACE || k == TK_LBRACKET ||
        k == TK_LBRACKETBAR)
      return 1;
    i += 2;
  }
  return 0;
}

static struct node *parse_record_pattern(struct parser *p, struct loc loc);

static struct node *parse_simple_pattern(struct parser *p)
{
  struct token *tok = advance(p);
  enum token_kind k = tok->kind;
  struct loc loc = location(tok);
  struct node *n;
  if (k == TK_UNDERSCORE) {
    n = new_node(NK_PAny);
    n->pany.loc = loc;
    return n;
  }
  if (k == TK_LIDENT) return make_pvar(value(tok), loc);
  if (k == TK_UIDENT) {
    p->pos--;
    if (at_pattern_local_open(p)) {
      struct strings names = {0, 0, NULL};
      while (kind(p, 0) == TK_UIDENT) {
        strings_push(&names, value(advance(p)));
        expect(p, TK_DOT);
      }
      struct node *mpath = new_node(NK_MPath);
      mpath->mpath.names = path_of(names);
      n = new_node(NK_PLocalOpen);
      n->plocal_open.mexpr = mpath;
      n->plocal_open.pat = parse_simple_pattern(p);
      n->plocal_open.loc = loc;
      return n;
    }
    return make_pconstruct(parse_constructor_path(p), NULL, loc);
  }
  if (k == TK_HASH) {
    struct strings names = {0, 0, NULL};
    strings_push(&names, parse_ident(p));
    while (accept(p, TK_DOT)) strings_push(&names, parse_ident(p));
    n = new_node(NK_PType);
    n->ptype.names = path_of(names);
    n->ptype.loc = loc;
    return n;
  }
  if (k == TK_BACKQUOTE) {
    p->pos--;
    n = new_node(NK_PVariant);
    n->pvariant.tag = parse_variant_tag(p);
    n->pvariant.loc = loc;
    return n;
  }
  if (k == TK_LBRACKETBAR) {
    n = new_node(NK_PArray);
    n->parray.items = parse_semi_list(p, parse_pattern, TK_BARRBRACKET);
    n->parray.loc = loc;
    return n;
  }
  if (k == TK_LBRACE) return parse_record_pattern(p, loc);
  if (k == TK_TRUE) return make_pconstruct("true", NULL, loc);
  if (k == TK_FALSE) return make_pconstruct("false", NULL, loc);
  if (k == TK_INT || k == TK_FLOAT || k == TK_CHAR || k == TK_STRING) {
    struct constant c = constant(tok);
    if (k == TK_CHAR && accept(p, TK_DOTDOT)) {
      struct token *high = expect(p, TK_CHAR);
      n = new_node(NK_PRange);
      n->prange.low = c.i;
      n->prange.high = (unsigned char) value(high)[0];
      n->prange.loc = loc;
      return n;
    }
    n = new_node(NK_PConst);
    n->pconst.value = c;
    n->pconst.loc = loc;
    return n;
  }
  if ((k == TK_MINUS || k == TK_PLUS) &&
      (kind(p, 0) == TK_INT || kind(p, 0) == TK_FLOAT)) {
    struct constant c = constant(advance(p));
    n = new_node(NK_PConst);
    n->pconst.value = k == TK_MINUS ? negate(c) : c;
    n->pconst.loc = loc;
    return n;
  }
  if (k == TK_LPAREN) {
    if (accept(p, TK_RPAREN)) return make_pconstruct("()", NULL, loc);
    if (at_operator_in_parens(p))
      return make_pvar(parse_operator_in_parens(p), loc);
    if (accept(p, TK_MODULE)) {
      /* (module M), (module M : S) */
      const char *name = accept(p, TK_UNDERSCORE) ? NULL
        : value(expect(p, TK_UIDENT));
      if (accept(p, TK_COLON)) parse_package_type(p);
      expect(p, TK_RPAREN);
      n = new_node(NK_PUnpack);
      n->punpack.name = name;
      n->punpack.loc = loc;
      return n;
    }
    struct node *pat = parse_pattern(p);
    if (accept(p, TK_COLON)) annotate_pattern(pat, parse_annotation(p));
    expect(p, TK_RPAREN);
    return relocate(p, pat, tok);
  }
  if (k == TK_LBRACKET)
    return list_pattern(parse_semi_list(p, parse_pattern, TK_RBRACKET), loc);
  p->pos--;
  error(p, "expected a pattern");
  return NULL;
}

/* After `{`: `f1 = p1; ...; fn [= pn] [; _] }`. */
static struct node *parse_record_pattern(struct parser *p, struct loc loc)
{
  struct pointers fields = {0, 0, NULL};
  while (kind(p, 0) != TK_RBRACE) {
    if (accept(p, TK_UNDERSCORE)) {
      /* (the rest of the fields) */
    } else {
      struct token *tok = peek(p, 0);
      struct named_node *f = xmalloc(sizeof *f);
      f->name = parse_field_label(p);
      if (accept(p, TK_COLON)) parse_core_type(p);
      if (accept(p, TK_EQUAL)) f->node = parse_pattern(p);
      else f->node = make_pvar(last_component(f->name), location(tok));
      push(&fields, f);
    }
    if (!accept(p, TK_SEMI)) break;
  }
  expect(p, TK_RBRACE);
  struct node *n = new_node(NK_PRecord);
  n->precord.n_fields = fields.length;
  n->precord.fields = xmalloc(fields.length * sizeof *n->precord.fields);
  for (int i = 0; i < fields.length; i++)
    n->precord.fields[i] = *(struct named_node *) fields.items[i];
  n->precord.loc = loc;
  return n;
}

/* -- Type expressions (parsed and dropped) ----------------------------------- */
/* The functions parsing types return the parameters of the type, as given
   by its arrows (for `external`): a list of (label, optional). They also
   leave in p->type_head the path of the type constructor of the type
   parsed, if any (for annotations: see parse_annotation). */

static void skip_type_binder(struct parser *p);

/* A type, possibly with explicit polymorphism: `'a 'b. t`. */
static struct type_params parse_poly_type(struct parser *p)
{
  skip_type_binder(p);
  return parse_core_type(p);
}

/* Skip `'a 'b.` (explicit polymorphism), if there. */
static void skip_type_binder(struct parser *p)
{
  int i = 0;
  while (kind(p, i) == TK_QUOTE &&
         (kind(p, i + 1) == TK_LIDENT || kind(p, i + 1) == TK_UIDENT))
    i += 2;
  if (i > 0 && kind(p, i) == TK_DOT) p->pos += i + 1;
}

/* `t as 'a` and below. */
static struct type_params parse_core_type(struct parser *p)
{
  struct type_params params = parse_arrow_type(p);
  while (accept(p, TK_AS)) {
    expect(p, TK_QUOTE);
    advance(p);
  }
  return params;
}

/* A type in an annotation (`e : t`): the path of its head type
   constructor if it is a type constructor (applied), e.g. ("M", "t") for
   `int M.t`, else None (see annotate). */
static struct strings *parse_annotation(struct parser *p)
{
  parse_core_type(p);
  return p->type_head;
}

static struct type_params parse_tuple_type(struct parser *p);

/* `[label:] t1 -> t2` (right associative) and below. */
static struct type_params parse_arrow_type(struct parser *p)
{
  const char *label = "";
  int optional = 0;
  if (kind(p, 0) == TK_LIDENT && kind(p, 1) == TK_COLON) {
    label = value(advance(p));
    advance(p);
  } else if (kind(p, 0) == TK_OPTLABEL) {
    label = value(advance(p));
    optional = 1;
  } else if (kind(p, 0) == TK_QUESTION && kind(p, 1) == TK_LIDENT &&
             kind(p, 2) == TK_COLON) {
    advance(p);
    label = value(advance(p));
    optional = 1;
    advance(p);
  }
  struct type_params params = parse_tuple_type(p);
  if (accept(p, TK_MINUSGREATER)) {
    params = prepend_param(label, optional, parse_arrow_type(p));
    p->type_head = NULL;
    return params;
  }
  if (optional) error(p, "expected ->");
  /* (`l:t1 * t2` without arrow: a labelled tuple type) */
  return params;
}

/* `t1 * ... * tn` */
static struct type_params parse_tuple_type(struct parser *p)
{
  struct type_params params = parse_app_type(p);
  while (accept(p, TK_STAR)) {
    if (kind(p, 0) == TK_LIDENT && kind(p, 1) == TK_COLON) {
      advance(p);               /* a label of a labelled tuple type */
      advance(p);
    }
    parse_app_type(p);
    params = no_params();
    p->type_head = NULL;
  }
  return params;
}

/* An atomic type followed by type constructors: `int list option`. */
static struct type_params parse_app_type(struct parser *p)
{
  struct type_params params = parse_atom_type(p);
  for (;;) {
    skip_attributes(p);
    if (kind(p, 0) == TK_LIDENT || kind(p, 0) == TK_UIDENT) {
      p->type_head = parse_type_path(p);
    } else if (kind(p, 0) == TK_HASH) {
      advance(p);
      parse_type_path(p);
      p->type_head = NULL;
    } else {
      return params;
    }
    params = no_params();
  }
}

/* `t`, `M.t`, `M.N.t`, `M(N).t`: returns the path as a tuple of names
   (None for a path with a functor application). */
static struct strings *parse_type_path(struct parser *p)
{
  struct strings names = {0, 0, NULL};
  int applied = 0;
  while (kind(p, 0) == TK_UIDENT) {
    strings_push(&names, value(advance(p)));
    if (kind(p, 0) == TK_LPAREN) {
      skip_balanced(p);                       /* functor application */
      applied = 1;
    }
    expect(p, TK_DOT);
  }
  strings_push(&names, value(expect(p, TK_LIDENT)));
  return applied ? NULL : path_of(names);
}

static void skip_object_type(struct parser *p);

/* A type variable, `_`, a type constructor, `(t)`, a polymorphic variant
   or object type... */
static struct type_params parse_atom_type(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  p->type_head = NULL;
  if (k == TK_QUOTE) {
    advance(p);
    advance(p);
  } else if (k == TK_UNDERSCORE) {
    advance(p);
  } else if (k == TK_LPAREN) {
    if (kind(p, 1) == TK_MODULE) {
      skip_balanced(p);                         /* (module S with type ...) */
      return no_params();
    }
    advance(p);
    /* `(a -> b)`: the parentheses don't count, `t -> (a -> b)` has arity
       2 */
    struct type_params params = parse_poly_type(p);
    while (accept(p, TK_COMMA)) {
      parse_core_type(p);
      params = no_params();
      p->type_head = NULL;
    }
    expect(p, TK_RPAREN);
    return params;
  } else if (k == TK_LIDENT || k == TK_UIDENT) {
    p->type_head = parse_type_path(p);
  } else if (k == TK_HASH) {
    advance(p);
    parse_type_path(p);
  } else if (k == TK_LBRACKET || k == TK_LBRACKETGREATER ||
             k == TK_LBRACKETLESS || k == TK_LBRACKETPERCENT) {
    skip_balanced(p);                           /* polymorphic variant types */
  } else if (k == TK_LESS) {
    skip_object_type(p);
  } else {
    error(p, "expected a type");
  }
  return no_params();
}

/* `< m1 : t1; ...; .. >` */
static void skip_object_type(struct parser *p)
{
  expect(p, TK_LESS);
  int depth = 1;
  while (depth > 0) {
    struct token *tok = advance(p);
    if (tok->kind == TK_LESS) depth++;
    else if (tok->kind == TK_GREATER) depth--;
    else if (tok->kind == TK_EOF) error(p, "unterminated object type");
  }
}

/* -- Type declarations ------------------------------------------------------- */

static struct node *parse_type_declaration(struct parser *p);

/* After `type`: `[nonrec] decl and ... and decl`. */
static struct list parse_type_declarations(struct parser *p)
{
  skip_attributes(p);
  accept(p, TK_NONREC);
  struct list decls = {0, 0, NULL};
  list_push(&decls, parse_type_declaration(p));
  while (accept(p, TK_AND)) {
    skip_attributes(p);
    list_push(&decls, parse_type_declaration(p));
  }
  return decls;
}

static void parse_type_params(struct parser *p);
static int parse_type_representation(struct parser *p, struct node *decl);

static struct node *parse_type_declaration(struct parser *p)
{
  parse_type_params(p);
  struct token *tok = expect(p, TK_LIDENT);
  struct node *decl = new_node(NK_TypeDecl);
  decl->type_decl.name = value(tok);
  decl->type_decl.file = p->file;
  if (accept(p, TK_EQUAL) || accept(p, TK_COLONEQUAL)) {
    accept(p, TK_PRIVATE);
    if (!parse_type_representation(p, decl)) {
      /* A type abbreviation, possibly followed by a representation:
         type t = M.t = A | B */
      decl->type_decl.variant = parse_manifest(p);
      if (accept(p, TK_EQUAL)) {
        accept(p, TK_PRIVATE);
        if (!parse_type_representation(p, decl))
          error(p, "expected a type representation");
      }
    }
  }
  while (accept(p, TK_CONSTRAINT)) {
    parse_core_type(p);
    expect(p, TK_EQUAL);
    parse_core_type(p);
  }
  while (kind(p, 0) == TK_LBRACKETATAT) {
    const char *name = attribute_name(p);
    if (strcmp(name, "unboxed") == 0 || strcmp(name, "ocaml.unboxed") == 0)
      decl->type_decl.unboxed = 1;
    skip_balanced(p);
  }
  return decl;
}

static struct variant_info *parse_polymorphic_variant_type(struct parser *p);

/* The type in `type t = <type>`. For `#t` patterns, returns what it tells
   about the tags of t: (tags, paths of included types) for a polymorphic
   variant type `[ `A | `B of int | u ]` or an abbreviation `[params] M.u`;
   otherwise None. */
static struct variant_info *parse_manifest(struct parser *p)
{
  long start = p->pos;
  enum token_kind k = kind(p, 0);
  if (k == TK_LBRACKET || k == TK_LBRACKETGREATER || k == TK_LBRACKETLESS) {
    struct variant_info *variant = parse_polymorphic_variant_type(p);
    k = kind(p, 0);
    if (k != TK_LIDENT && k != TK_UIDENT && k != TK_STAR &&
        k != TK_MINUSGREATER && k != TK_AS && k != TK_HASH)
      return variant;
    p->pos = start;             /* e.g. [`A] t: an application */
  }
  parse_core_type(p);
  /* an abbreviation: [params] path */
  struct strings *path = type_name(p->tokens + start, p->pos - start);
  if (path == NULL) return NULL;
  struct variant_info *v = xmalloc(sizeof *v);
  v->n_includes = 1;
  v->includes = xmalloc(sizeof *v->includes);
  v->includes[0] = path;
  return v;
}

/* `[ ... ]`, `[> ... ]`, `[< ... [> `A ...] ]`: returns (tags, paths of
   included types). */
static struct variant_info *parse_polymorphic_variant_type(struct parser *p)
{
  advance(p);
  struct variant_info *v = xmalloc(sizeof *v);
  struct pointers includes = {0, 0, NULL};
  while (kind(p, 0) != TK_RBRACKET && kind(p, 0) != TK_EOF) {
    if (accept(p, TK_BAR) || accept(p, TK_GREATER)) continue;
    if (kind(p, 0) == TK_BACKQUOTE) {
      strings_push(&v->tags, parse_variant_tag(p));
      if (accept(p, TK_OF)) {
        accept(p, TK_AMPERSAND);
        parse_core_type(p);
        while (accept(p, TK_AMPERSAND)) parse_core_type(p);
      }
      skip_attributes(p);
    } else {
      struct variant_info *variant = parse_manifest(p);
      if (variant != NULL) {
        for (int i = 0; i < variant->tags.length; i++)
          strings_push(&v->tags, variant->tags.items[i]);
        for (int i = 0; i < variant->n_includes; i++)
          push(&includes, variant->includes[i]);
      }
    }
  }
  expect(p, TK_RBRACKET);
  v->n_includes = includes.length;
  v->includes = (struct strings **) includes.items;
  return v;
}

static struct list parse_constructor_declarations(struct parser *p);

/* After `type`: `[params] path += [private] C1 | ... | Cn`, if that is
   what follows; otherwise return None without consuming anything. */
static struct node *try_parse_type_extension(struct parser *p)
{
  long start = p->pos;
  parse_type_params(p);
  if (kind(p, 0) == TK_LIDENT || kind(p, 0) == TK_UIDENT) {
    parse_type_path(p);
    if (accept(p, TK_PLUSEQ)) {
      accept(p, TK_PRIVATE);
      struct list decls = parse_constructor_declarations(p);
      skip_item_attributes(p);
      struct node *n = new_node(NK_STypeExtension);
      n->s_type_extension.decls = decls;
      return n;
    }
  }
  p->pos = start;
  return NULL;
}

/* `C` or `M.N.C`: return the name, with dots. */
static const char *parse_constructor_path(struct parser *p)
{
  struct strings names = {0, 0, NULL};
  strings_push(&names, value(expect(p, TK_UIDENT)));
  while (kind(p, 0) == TK_DOT && kind(p, 1) == TK_UIDENT) {
    advance(p);
    strings_push(&names, value(advance(p)));
  }
  return dotted(names);
}

/* One type parameter: variance, then `'a` or `_`. */
static void parse_type_param(struct parser *p)
{
  while (is_variance_token(kind(p, 0))) advance(p);
  if (accept(p, TK_UNDERSCORE)) return;
  expect(p, TK_QUOTE);
  advance(p);
}

/* `'a`, `_`, `+'a`, `('a, -'b)` or nothing. */
static void parse_type_params(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  if (k == TK_LPAREN) {
    advance(p);
    parse_type_param(p);
    while (accept(p, TK_COMMA)) parse_type_param(p);
    expect(p, TK_RPAREN);
  } else if (is_variance_token(k) || k == TK_QUOTE || k == TK_UNDERSCORE) {
    parse_type_param(p);
  }
}

static struct list *parse_record_declaration(struct parser *p);

/* A variant, record or extensible (`..`) type, if there is one; fills
   `decl` and returns 1. Otherwise returns 0. */
static int parse_type_representation(struct parser *p, struct node *decl)
{
  enum token_kind k = kind(p, 0), k1 = kind(p, 1);
  if (k == TK_BAR || k == TK_TRUE || k == TK_FALSE ||
      (k == TK_UIDENT && k1 != TK_DOT) ||
      (k == TK_LBRACKET && k1 == TK_RBRACKET) ||
      (k == TK_LPAREN && (k1 == TK_COLONCOLON || k1 == TK_RPAREN))) {
    struct list *constructors = xmalloc(sizeof *constructors);
    *constructors = parse_constructor_declarations(p);
    decl->type_decl.constructors = constructors;
    return 1;
  }
  if (k == TK_LBRACE) {
    decl->type_decl.fields = parse_record_declaration(p);
    return 1;
  }
  if (k == TK_DOTDOT) {
    advance(p);
    decl->type_decl.constructors = xmalloc(sizeof (struct list));
    return 1;
  }
  return 0;
}

static struct list parse_constructor_declarations(struct parser *p)
{
  struct list decls = {0, 0, NULL};
  accept(p, TK_BAR);
  list_push(&decls, parse_constructor_declaration(p));
  while (accept(p, TK_BAR)) list_push(&decls, parse_constructor_declaration(p));
  return decls;
}

static void parse_constructor_arguments(struct parser *p, struct node *decl);

/* `C`, `C of t1 * ... * tn`, `C of { fields }`, `C : t1 * ... -> t` */
static struct node *parse_constructor_declaration(struct parser *p)
{
  struct token *tok = advance(p);
  const char *name = NULL;
  if (tok->kind == TK_UIDENT) {
    name = value(tok);
  } else if (tok->kind == TK_TRUE) {
    name = "true";
  } else if (tok->kind == TK_FALSE) {
    name = "false";
  } else if (tok->kind == TK_LBRACKET) {
    expect(p, TK_RBRACKET);
    name = "[]";
  } else if (tok->kind == TK_LPAREN && accept(p, TK_RPAREN)) {
    name = "()";
  } else if (tok->kind == TK_LPAREN) {
    expect(p, TK_COLONCOLON);
    expect(p, TK_RPAREN);
    name = "::";
  } else {
    p->pos--;
    error(p, "expected a constructor");
  }
  skip_attributes(p);
  struct node *decl = new_node(NK_ConstructorDecl);
  decl->constructor_decl.name = name;
  decl->constructor_decl.n_arg_types = -1;
  if (accept(p, TK_OF)) {
    parse_constructor_arguments(p, decl);
  } else if (accept(p, TK_COLON)) {
    /* GADT syntax: C : [ 'a. ] args -> result, or C : result */
    skip_type_binder(p);
    parse_constructor_arguments(p, decl);
    if (accept(p, TK_MINUSGREATER)) {
      parse_core_type(p);
    } else {
      decl->constructor_decl.arity = 0;     /* it was the result type */
      decl->constructor_decl.record = NULL;
    }
  }
  skip_attributes(p);
  return decl;
}

/* `t1 * ... * tn` or `{ fields }`: sets the arity (and record) of decl. */
static void parse_constructor_arguments(struct parser *p, struct node *decl)
{
  if (kind(p, 0) == TK_LBRACE) {
    decl->constructor_decl.record = parse_record_declaration(p);
    decl->constructor_decl.arity = decl->constructor_decl.record->length;
    return;
  }
  struct pointers arg_types = {0, 0, NULL};
  for (;;) {
    long start = p->pos;
    parse_app_type(p);
    push(&arg_types, type_name(p->tokens + start, p->pos - start));
    if (!accept(p, TK_STAR)) break;
  }
  decl->constructor_decl.n_arg_types = arg_types.length;
  decl->constructor_decl.arg_types = (struct strings **) arg_types.items;
  decl->constructor_decl.arity = arg_types.length;
}

/* `{ [mutable] f1 : t1; ... }`: return the list of FieldDecl. */
static struct list *parse_record_declaration(struct parser *p)
{
  expect(p, TK_LBRACE);
  struct list *fields = xmalloc(sizeof *fields);
  while (kind(p, 0) != TK_RBRACE) {
    struct node *f = new_node(NK_FieldDecl);
    f->field_decl.mutable_ = accept(p, TK_MUTABLE) != NULL;
    f->field_decl.name = value(expect(p, TK_LIDENT));
    expect(p, TK_COLON);
    long start = p->pos;
    parse_poly_type(p);
    /* (a record whose fields are all floats is a float array) */
    const char *written = "";
    for (long i = start; i < p->pos; i++) {
      struct token *t = &p->tokens[i];
      written = concat(written,
                       t->kind == TK_LIDENT || t->kind == TK_UIDENT ? value(t)
                       : t->kind == TK_DOT ? "." : " ");
    }
    f->field_decl.is_float = strcmp(written, "float") == 0 ||
      strcmp(written, "Float.t") == 0 || strcmp(written, "Stdlib.Float.t") == 0;
    skip_attributes(p);
    f->field_decl.type_path = type_name(p->tokens + start, p->pos - start);
    list_push(fields, f);
    if (!accept(p, TK_SEMI)) break;
    skip_attributes(p);
  }
  expect(p, TK_RBRACE);
  return fields;
}

/* -- Module expressions ----------------------------------------------------- */

/* After `module M` (or `let module M`): `(X : S) ... [: mtype] = mexpr`
   (with `sep` = EQUAL). Functor parameters are sugar for `functor`. */
static struct node *parse_module_binding_body(struct parser *p,
                                              enum token_kind sep)
{
  struct functor_params params = parse_functor_params(p);
  struct node *mtype = accept(p, TK_COLON) ? parse_module_type(p) : NULL;
  expect(p, sep);
  struct node *mexpr = parse_module_expr(p);
  if (mtype != NULL) {
    struct node *c = new_node(NK_MConstraint);
    c->mconstraint.mexpr = mexpr;
    c->mconstraint.mtype = mtype;
    mexpr = c;
  }
  return functor_expr(params, mexpr);
}

/* `(X : S)`, `(_ : S)` or `()`, any number: (name, mtype) for each; the
   name is NULL for `()`. */
static struct functor_params parse_functor_params(struct parser *p)
{
  struct pointers names = {0, 0, NULL}, mtypes = {0, 0, NULL};
  while (kind(p, 0) == TK_LPAREN) {
    advance(p);
    if (accept(p, TK_RPAREN)) {
      push(&names, NULL);
      push(&mtypes, NULL);
      continue;
    }
    const char *name = accept(p, TK_UNDERSCORE) ? "_"
      : value(expect(p, TK_UIDENT));
    expect(p, TK_COLON);
    push(&names, (void *) name);
    push(&mtypes, parse_module_type(p));
    expect(p, TK_RPAREN);
  }
  struct functor_params params = {names.length, (const char **) names.items,
                                  (struct node **) mtypes.items};
  return params;
}

/* `struct ... end`, `M.N`, `functor (X : S) -> mexpr`, `(mexpr)`, `(mexpr :
   mtype)`, `(val e)`, and applications `mexpr(mexpr)`. */
static struct node *parse_module_expr(struct parser *p)
{
  struct token *tok = advance(p);
  enum token_kind k = tok->kind;
  struct node *mexpr = NULL;
  if (k == TK_STRUCT) {
    struct list items = parse_structure(p, TK_END);
    expect(p, TK_END);
    mexpr = new_node(NK_MStruct);
    mexpr->mstruct.items = items;
  } else if (k == TK_UIDENT) {
    struct strings names = {0, 0, NULL};
    strings_push(&names, value(tok));
    while (kind(p, 0) == TK_DOT && kind(p, 1) == TK_UIDENT) {
      advance(p);
      strings_push(&names, value(advance(p)));
    }
    mexpr = new_node(NK_MPath);
    mexpr->mpath.names = path_of(names);
  } else if (k == TK_FUNCTOR) {
    skip_attributes(p);
    struct functor_params params = parse_functor_params(p);
    expect(p, TK_MINUSGREATER);
    return functor_expr(params, parse_module_expr(p));
  } else if (k == TK_LPAREN) {
    if (accept(p, TK_VAL)) {
      struct node *e = parse_expr(p);
      if (accept(p, TK_COLON)) parse_package_type(p);
      if (accept(p, TK_COLONGREATER)) parse_package_type(p);
      expect(p, TK_RPAREN);
      mexpr = new_node(NK_MUnpack);
      mexpr->munpack.expr = e;
    } else {
      mexpr = parse_module_expr(p);
      if (accept(p, TK_COLON)) {
        struct node *c = new_node(NK_MConstraint);
        c->mconstraint.mexpr = mexpr;
        c->mconstraint.mtype = parse_module_type(p);
        mexpr = c;
      }
      expect(p, TK_RPAREN);
    }
  } else {
    p->pos--;
    error(p, "expected a module expression");
  }
  /* functor applications: F(X)(Y), F() */
  while (kind(p, 0) == TK_LPAREN) {
    advance(p);
    struct node *app = new_node(NK_MApply);
    app->mapply.func = mexpr;
    if (!accept(p, TK_RPAREN)) {
      struct node *arg = parse_module_expr(p);
      if (accept(p, TK_COLON)) {
        struct node *c = new_node(NK_MConstraint);
        c->mconstraint.mexpr = arg;
        c->mconstraint.mtype = parse_module_type(p);
        arg = c;
      }
      expect(p, TK_RPAREN);
      app->mapply.arg = arg;
    }
    mexpr = app;
  }
  skip_attributes(p);
  return mexpr;
}

/* The type in `(module M : S)` / `(val e : S)`: a module type path,
   possibly `with type ...` constraints. */
static struct node *parse_package_type(struct parser *p)
{
  return parse_module_type(p);
}

/* -- Module types and signatures -------------------------------------------- */

static struct node *parse_module_type_with(struct parser *p);

/* `functor (X : S) -> mt`, `(X : S) -> mt`, `mt -> mt`, `mt with ...`,
   `sig ... end`, `S`, `module type of mexpr`. */
static struct node *parse_module_type(struct parser *p)
{
  if (accept(p, TK_FUNCTOR)) {
    struct functor_params params = parse_functor_params(p);
    expect(p, TK_MINUSGREATER);
    return functor_type(params, parse_module_type(p));
  }
  if (kind(p, 0) == TK_LPAREN &&
      (kind(p, 1) == TK_RPAREN ||
       ((kind(p, 1) == TK_UIDENT || kind(p, 1) == TK_UNDERSCORE) &&
        kind(p, 2) == TK_COLON))) {
    struct functor_params params = parse_functor_params(p);
    expect(p, TK_MINUSGREATER);
    return functor_type(params, parse_module_type(p));
  }
  struct node *mtype = parse_module_type_with(p);
  if (accept(p, TK_MINUSGREATER)) {
    struct node *n = new_node(NK_MTFunctor);
    n->mtfunctor.param_type = mtype;
    n->mtfunctor.result = parse_module_type(p);
    return n;
  }
  return mtype;
}

static struct node *parse_module_type_atom(struct parser *p);

/* An atomic module type, followed by `with` constraints. */
static struct node *parse_module_type_with(struct parser *p)
{
  struct node *mtype = parse_module_type_atom(p);
  while (accept(p, TK_WITH)) {
    struct pointers modules = {0, 0, NULL};
    for (;;) {
      if (accept(p, TK_TYPE)) {
        parse_type_params(p);
        parse_type_path(p);
        if (!accept(p, TK_COLONEQUAL)) expect(p, TK_EQUAL);
        accept(p, TK_PRIVATE);
        parse_core_type(p);
        while (accept(p, TK_CONSTRAINT)) {
          parse_core_type(p);
          expect(p, TK_EQUAL);
          parse_core_type(p);
        }
      } else if (accept(p, TK_MODULE)) {
        if (accept(p, TK_TYPE)) {               /* with module type S = mt */
          parse_mtype_path(p);
          if (!accept(p, TK_COLONEQUAL)) expect(p, TK_EQUAL);
          parse_module_type(p);
        } else {
          struct with_module *m = xmalloc(sizeof *m);
          m->path = parse_mtype_path(p);
          m->destructive = accept(p, TK_COLONEQUAL) != NULL;
          if (!m->destructive) expect(p, TK_EQUAL);
          parse_mtype_path(p);
          push(&modules, m);
        }
      } else {
        error(p, "expected a constraint");
      }
      if (!accept(p, TK_AND)) break;
    }
    struct node *with = new_node(NK_MTWith);
    with->mtwith.mtype = mtype;
    with->mtwith.n_modules = modules.length;
    with->mtwith.modules = xmalloc(modules.length * sizeof (struct with_module));
    for (int i = 0; i < modules.length; i++)
      with->mtwith.modules[i] = *(struct with_module *) modules.items[i];
    mtype = with;
  }
  skip_attributes(p);
  return mtype;
}

/* `S`, `M.N.S` (possibly lowercase): the tuple of names. */
static struct strings *parse_mtype_path(struct parser *p)
{
  struct strings names = {0, 0, NULL};
  strings_push(&names, parse_ident(p));
  while (kind(p, 0) == TK_DOT) {
    advance(p);
    strings_push(&names, parse_ident(p));
  }
  return path_of(names);
}

static struct node *parse_module_type_atom(struct parser *p)
{
  enum token_kind k = kind(p, 0);
  struct node *n;
  if (k == TK_SIG) {
    advance(p);
    struct list items = parse_signature(p, TK_END);
    expect(p, TK_END);
    n = new_node(NK_MTSig);
    n->mtsig.items = items;
    return n;
  }
  if (k == TK_MODULE && kind(p, 1) == TK_TYPE) {
    advance(p);
    advance(p);
    expect(p, TK_OF);
    n = new_node(NK_MTTypeOf);
    n->mttypeof.mexpr = parse_module_expr(p);
    return n;
  }
  if (k == TK_LPAREN) {
    advance(p);
    struct node *mtype = parse_module_type(p);
    expect(p, TK_RPAREN);
    return mtype;
  }
  if (k == TK_UIDENT || k == TK_LIDENT) {
    n = new_node(NK_MTPath);
    n->mtpath.names = parse_mtype_path(p);
    return n;
  }
  error(p, "expected a module type");
  return NULL;
}

static void parse_signature_item(struct parser *p, struct list *items);

/* Signature items up to the token `end` (not consumed). */
static struct list parse_signature(struct parser *p, enum token_kind end)
{
  struct list items = {0, 0, NULL};
  for (;;) {
    while (accept(p, TK_SEMISEMI)) {}
    if (kind(p, 0) == end) return items;
    parse_signature_item(p, &items);
  }
}

/* A signature item, added to `items` (several for `module rec`, none for
   substitutions and attributes). */
static void parse_signature_item(struct parser *p, struct list *items)
{
  struct token *tok = advance(p);
  enum token_kind k = tok->kind;
  struct node *n;
  skip_attributes(p);
  if (k == TK_VAL || k == TK_EXTERNAL) {
    const char *name;
    if (accept(p, TK_LPAREN)) name = parse_operator_in_parens(p);
    else name = value(expect(p, TK_LIDENT));
    expect(p, TK_COLON);
    parse_poly_type(p);
    if (k == TK_EXTERNAL) {
      expect(p, TK_EQUAL);
      while (accept(p, TK_STRING)) {}
    }
    skip_item_attributes(p);
    n = new_node(NK_SigValue);
    n->sig_value.name = name;
    list_push(items, n);
    return;
  }
  if (k == TK_TYPE) {
    struct node *extension = try_parse_type_extension(p);
    if (extension != NULL) {
      n = new_node(NK_SigTypeExtension);
      n->sig_type_extension.decls = extension->s_type_extension.decls;
      list_push(items, n);
      return;
    }
    n = new_node(NK_SigType);
    n->sig_type.decls = parse_type_declarations(p);
    list_push(items, n);
    return;
  }
  if (k == TK_EXCEPTION) {
    struct node *decl = parse_constructor_declaration(p);
    skip_item_attributes(p);
    n = new_node(NK_SigException);
    n->sig_exception.decl = decl;
    list_push(items, n);
    return;
  }
  if (k == TK_MODULE) {
    if (accept(p, TK_TYPE)) {
      const char *name = parse_ident(p);
      struct node *mtype = NULL;
      if (accept(p, TK_EQUAL) || accept(p, TK_COLONEQUAL))
        mtype = parse_module_type(p);
      skip_item_attributes(p);
      n = new_node(NK_SigModuleType);
      n->sig_module_type.name = name;
      n->sig_module_type.mtype = mtype;
      list_push(items, n);
      return;
    }
    accept(p, TK_REC);
    struct list modules = {0, 0, NULL};
    for (;;) {
      const char *name = value(expect(p, TK_UIDENT));
      struct node *mtype;
      if (accept(p, TK_COLONEQUAL)) {           /* module M := P */
        parse_mtype_path(p);
        skip_item_attributes(p);
        return;
      }
      if (accept(p, TK_EQUAL)) {                /* module N = M */
        mtype = new_node(NK_MTAlias);
        mtype->mtalias.names = parse_mtype_path(p);
      } else {
        struct functor_params params = parse_functor_params(p);
        expect(p, TK_COLON);
        mtype = functor_type(params, parse_module_type(p));
      }
      skip_item_attributes(p);
      n = new_node(NK_SigModule);
      n->sig_module.name = name;
      n->sig_module.mtype = mtype;
      list_push(&modules, n);
      if (!accept(p, TK_AND)) break;
    }
    for (int i = 0; i < modules.length; i++) list_push(items, modules.items[i]);
    return;
  }
  if (k == TK_INCLUDE) {
    struct node *mtype = parse_module_type(p);
    skip_item_attributes(p);
    n = new_node(NK_SigInclude);
    n->sig_include.mtype = mtype;
    list_push(items, n);
    return;
  }
  if (k == TK_OPEN) {
    accept(p, TK_BANG);
    struct strings *names = parse_mtype_path(p);
    skip_item_attributes(p);
    n = new_node(NK_SigOpen);
    n->sig_open.names = names;
    list_push(items, n);
    return;
  }
  if (k == TK_LBRACKETATATAT) {
    p->pos--;
    skip_balanced(p);
    return;
  }
  p->pos--;
  error(p, "unsupported signature item");
}

/* -- Building the syntax tree ------------------------------------------------ */

static void or_alternatives(struct node *pat, struct list *alternatives)
{
  if (pat->kind == NK_POr) {
    or_alternatives(pat->por.left, alternatives);
    or_alternatives(pat->por.right, alternatives);
  } else {
    list_push(alternatives, pat);
  }
}

static struct node *or_pattern(struct list alternatives)
{
  struct node *pat = alternatives.items[0];
  for (int i = 1; i < alternatives.length; i++)
    pat = make_por(pat, alternatives.items[i], *loc_field(pat));
  return pat;
}

/* Separate the cases `| exception p -> e` of a match from the others:
   the value cases, and the exception cases or NULL. */
static void split_exception_cases(struct list cases, struct list *values,
                                  struct list **exceptions)
{
  struct list exns_cases = {0, 0, NULL};
  values->length = values->size = 0;
  values->items = NULL;
  for (int i = 0; i < cases.length; i++) {
    struct node *c = cases.items[i];
    /* An or-pattern may mix both: `| exception E | () -> e` */
    struct list alternatives = {0, 0, NULL};
    or_alternatives(c->case_.pat, &alternatives);
    struct list exns = {0, 0, NULL}, vals = {0, 0, NULL};
    for (int j = 0; j < alternatives.length; j++) {
      struct node *a = alternatives.items[j];
      if (a->kind == NK_PException) list_push(&exns, a->pexception.pat);
      else list_push(&vals, a);
    }
    if (exns.length > 0)
      list_push(&exns_cases, make_case(or_pattern(exns), c->case_.guard,
                                       c->case_.body));
    if (vals.length > 0)
      list_push(values, exns.length > 0
                ? make_case(or_pattern(vals), c->case_.guard, c->case_.body)
                : c);
  }
  if (exns_cases.length == 0) {
    *exceptions = NULL;
  } else {
    *exceptions = xmalloc(sizeof **exceptions);
    **exceptions = exns_cases;
  }
}

/* `functor (X1 : S1) ... (Xn : Sn) -> body`, from the parameters. */
static struct node *functor_expr(struct functor_params params,
                                 struct node *body)
{
  for (int i = params.length - 1; i >= 0; i--) {
    struct node *n = new_node(NK_MFunctor);
    n->mfunctor.param = params.names[i];
    n->mfunctor.mtype = params.mtypes[i];
    n->mfunctor.body = body;
    body = n;
  }
  return body;
}

/* The module type `functor (X1 : S1) ... (Xn : Sn) -> result`. */
static struct node *functor_type(struct functor_params params,
                                 struct node *result)
{
  for (int i = params.length - 1; i >= 0; i--) {
    struct node *n = new_node(NK_MTFunctor);
    n->mtfunctor.param = params.names[i];
    n->mtfunctor.param_type = params.mtypes[i];
    n->mtfunctor.result = result;
    result = n;
  }
  return result;
}

/* [e1; ...; en] is e1 :: ... :: en :: [] */
static struct node *list_expr(struct list items)
{
  struct node *result = make_construct("[]", NULL, no_location());
  for (int i = items.length - 1; i >= 0; i--)
    result = make_construct("::", make_tuple(items.items[i], result),
                            no_location());
  return result;
}

/* [p1; ...; pn] is p1 :: ... :: pn :: [] */
static struct node *list_pattern(struct list items, struct loc loc)
{
  struct node *result = make_pconstruct("[]", NULL, loc);
  for (int i = items.length - 1; i >= 0; i--)
    result = make_pconstruct("::", make_ptuple2(items.items[i], result,
                                                no_location()), loc);
  return result;
}

/* `fun params -> body`; just `body` if there are no parameters (which
   happens with `fun (type a) -> body`). */
static struct node *make_fun(struct list params, struct node *body)
{
  if (params.length == 0) return body;
  struct node *n = new_node(NK_Fun);
  n->fun.params = params;
  n->fun.body = body;
  return n;
}

static int ends_with(const char *s, const char *suffix)
{
  size_t n = strlen(s), m = strlen(suffix);
  return n >= m && strcmp(s + n - m, suffix) == 0;
}

/* Is the Var `var` the function `e1.(e2)` and the like stand for?
   (Array.get, String.get, or a user-defined indexing operator) */
static int is_index_getter(struct node *var)
{
  struct strings *path = var->var.path;
  if (path != NULL && path->length == 1 &&
      (strcmp(path->items[0], "Array") == 0 ||
       strcmp(path->items[0], "String") == 0) &&
      strcmp(var->var.name, "get") == 0)
    return 1;
  return var->var.name[0] == '.' &&
    (ends_with(var->var.name, "()") || ends_with(var->var.name, "[]") ||
     ends_with(var->var.name, "{}"));
}

/* The setter for an indexing getter: `e1.(e2) <- e3` is `Array.set e1 e2
   e3`, `e1.%(e2) <- e3` is `( .%()<- ) e1 e2 e3`. */
static struct node *index_setter(struct node *var)
{
  if (var->var.name[0] != '.')
    return make_var("set", var->var.path, no_location());
  return make_var(concat(var->var.name, "<-"), var->var.path, no_location());
}

static const char *operator_name(struct token *tok)
{
  const char *name = operator_token_name(tok->kind);
  return name == NULL ? value(tok) : name;
}

/* wrap(n, nbits) of values.py: the signed `nbits`-bit integer equal to n
   modulo 2^nbits, from the 64 bits of n (two's complement). */
static long wrap(unsigned long n, int nbits)
{
  if (nbits == 64) return (long) n;
  unsigned long mask = (1UL << nbits) - 1;
  n &= mask;
  if (n >> (nbits - 1)) return (long) (n | ~mask);      /* negative */
  return (long) n;
}

static int bits_of(enum constant_kind k)
{
  return k == CONST_INT32 ? 32 : k == CONST_INT ? 63 : 64;
}

/* The numeric constant -value (int, float or boxed integer). */
static struct constant negate(struct constant c)
{
  if (c.kind == CONST_FLOAT) c.f = -c.f;
  else c.i = wrap(-(unsigned long) c.i, bits_of(c.kind));
  return c;
}

/* `-e`, `-.e`, `+e`, `+.e`. As in the compiler (mkuminus, mkuplus), the
   sign is folded into numeric constants. */
static struct node *unary_operator(enum token_kind k, struct node *arg)
{
  if (arg->kind == NK_Const) {
    struct constant c = arg->const_.value;
    int boxed = c.kind == CONST_INT32 || c.kind == CONST_INT64 ||
      c.kind == CONST_NATIVEINT;
    if (boxed && k == TK_MINUS) {
      struct node *n = new_node(NK_Const);
      n->const_.value = negate(c);
      return n;
    }
    if (c.kind == CONST_INT || c.kind == CONST_FLOAT) {
      int is_float = c.kind == CONST_FLOAT;
      if (k == TK_MINUS || (k == TK_MINUSDOT && is_float)) {
        struct node *n = new_node(NK_Const);
        n->const_.value = negate(c);
        return n;
      }
      if (k == TK_PLUS || (k == TK_PLUSDOT && is_float)) return arg;
    }
  }
  const char *name = k == TK_MINUS ? "~-" : k == TK_MINUSDOT ? "~-."
    : k == TK_PLUS ? "~+" : "~+.";
  return make_apply2(make_var(name, NULL, no_location()), arg, NULL);
}

/* -- Literals ------------------------------------------------------------- */

/* The runtime's parse_intnat (runtime/ints.c), as in values.py: optional
   sign, optional 0x/0o/0b/0u prefix, digits and underscores. Decimal
   numbers must fit in a signed `nbits`-bit integer; the others in an
   unsigned one. Returns 0 on failure, else 1 and the value in *result. */
static int parse_intnat(const char *s, int nbits, long *result)
{
  int i = 0, sign = 1;
  if (s[i] == '-') { sign = -1; i = 1; }
  else if (s[i] == '+') i = 1;
  int base = 10, is_signed = 1;
  if (s[i] == '0' && s[i + 1] != '\0' && strchr("xXoObBuU", s[i + 1])) {
    char c = s[i + 1] | 0x20;
    base = c == 'x' ? 16 : c == 'o' ? 8 : c == 'b' ? 2 : 10;
    is_signed = 0;
    i += 2;
  }
  /* The first character must be a digit; then digits or underscores. */
  if (s[i] == '\0' || s[i] == '_') return 0;
  unsigned long res = 0;
  for (; s[i] != '\0'; i++) {
    char c = s[i];
    if (c == '_') continue;
    int d = c >= '0' && c <= '9' ? c - '0'
      : (c | 0x20) >= 'a' && (c | 0x20) <= 'z' ? (c | 0x20) - 'a' + 10 : 99;
    if (d >= base) return 0;
    if (res > (~0UL - d) / base) return 0;      /* over 64 bits */
    res = res * base + d;
  }
  if (is_signed) {
    unsigned long limit = 1UL << (nbits - 1);
    if (res > limit || (sign > 0 && res == limit)) return 0;
  } else if (nbits < 64 && res >= 1UL << nbits) {
    return 0;
  }
  *result = wrap(sign > 0 ? res : -res, nbits);
  return 1;
}

/* The value of an integer literal, as the compiler computes it (Misc.
   Int_literal_converter.int): `max_int + 1` is accepted. Returns 0 if it
   is out of range. */
static int int_of_literal(const char *lit, int nbits, long *result)
{
  long n;
  if (!parse_intnat(concat("-", lit), nbits, &n)) return 0;
  *result = wrap(-(unsigned long) n, nbits);
  return 1;
}

static double float_of_literal(const char *lit)
{
  /* (strtod reads hexadecimal floats too) */
  char *s = xmalloc(strlen(lit) + 1), *q = s;
  for (const char *c = lit; *c; c++)
    if (*c != '_') *q++ = *c;
  *q = '\0';
  return strtod(s, NULL);
}

/* The value of an INT, FLOAT, CHAR or STRING token. */
static struct constant constant(struct token *tok)
{
  struct constant c;
  memset(&c, 0, sizeof c);
  if (tok->kind == TK_INT) {
    int nbits = 63;
    c.kind = CONST_INT;
    if (tok->modifier) {
      if (tok->modifier == 'l') c.kind = CONST_INT32;
      else if (tok->modifier == 'L') c.kind = CONST_INT64;
      else if (tok->modifier == 'n') c.kind = CONST_NATIVEINT;
      else error_at(tok, "unknown modifier in integer literal");
      nbits = bits_of(c.kind);
    }
    if (!int_of_literal(value(tok), nbits, &c.i))
      error_at(tok, "integer literal exceeds the range of representable "
               "integers");
  } else if (tok->kind == TK_FLOAT) {
    if (tok->modifier) error_at(tok, "unknown modifier in float literal");
    c.kind = CONST_FLOAT;
    c.f = float_of_literal(value(tok));
  } else if (tok->kind == TK_CHAR) {
    c.kind = CONST_INT;
    c.i = (unsigned char) value(tok)[0];
  } else {
    c.kind = CONST_STRING;
    c.s = tok->text;
  }
  return c;
}

/* -- Hints for disambiguation ----------------------------------------------- */

/* The constructor patterns at the top of a pattern (through `|` and
   `as`). */
static int is_named_constructor(const char *name)
{
  return strcmp(name, "::") != 0 && strcmp(name, "[]") != 0 &&
    strcmp(name, "()") != 0 && strcmp(name, "true") != 0 &&
    strcmp(name, "false") != 0;
}

static void top_constructors(struct node *pat, struct list *result)
{
  if (pat->kind == NK_PConstruct && is_named_constructor(pat->pconstruct.name)) {
    list_push(result, pat);
  } else if (pat->kind == NK_POr) {
    top_constructors(pat->por.left, result);
    top_constructors(pat->por.right, result);
  } else if (pat->kind == NK_PAlias) {
    top_constructors(pat->palias.pat, result);
  }
}

/* The constructor patterns at the top of a pattern, or of the components
   of a tuple pattern (through `|` and `as`), with their position: "" at
   the top, "i." for the i-th component, "i.j." inside it... */
static void positioned_constructors(struct node *pat, const char *position,
                                    struct pointers *positions,
                                    struct list *patterns)
{
  if (pat->kind == NK_PTuple) {
    for (int i = 0; i < pat->ptuple.items.length; i++) {
      char index[16];
      snprintf(index, sizeof index, "%d.", i);
      positioned_constructors(pat->ptuple.items.items[i],
                              concat(position, index), positions, patterns);
    }
  } else if (pat->kind == NK_POr) {
    positioned_constructors(pat->por.left, position, positions, patterns);
    positioned_constructors(pat->por.right, position, positions, patterns);
  } else if (pat->kind == NK_PAlias) {
    positioned_constructors(pat->palias.pat, position, positions, patterns);
  } else {
    struct list top = {0, 0, NULL};
    top_constructors(pat, &top);
    for (int i = 0; i < top.length; i++) {
      push(positions, (void *) position);
      list_push(patterns, top.items[i]);
    }
  }
}

/* The constructors at the top of the cases of a match all have the type of
   the matched value (and those at the same position in tuples, the type of
   that component): record their names in each of them
   (PConstruct.siblings). */
static void record_siblings(struct list cases)
{
  struct pointers positions = {0, 0, NULL};
  struct list patterns = {0, 0, NULL};
  for (int i = 0; i < cases.length; i++)
    positioned_constructors(cases.items[i]->case_.pat, "", &positions,
                            &patterns);
  for (int i = 0; i < patterns.length; i++) {
    /* the names of the constructors at the same position (once each) */
    struct strings siblings = {0, 0, NULL};
    for (int j = 0; j < patterns.length; j++) {
      if (strcmp(positions.items[i], positions.items[j]) != 0) continue;
      const char *name = last_component(patterns.items[j]->pconstruct.name);
      int seen = 0;
      for (int k = 0; k < siblings.length; k++)
        if (strcmp(siblings.items[k], name) == 0) seen = 1;
      if (!seen) strings_push(&siblings, name);
    }
    patterns.items[i]->pconstruct.siblings_kind = SIBLINGS_NAMES;
    patterns.items[i]->pconstruct.siblings = siblings;
  }
}

/* The constructors at the top of the cases of an exception handler are
   exceptions (see S.EXCEPTION). */
static void mark_exception_cases(struct list *cases)
{
  for (int i = 0; i < cases->length; i++) {
    struct list top = {0, 0, NULL};
    top_constructors(cases->items[i]->case_.pat, &top);
    for (int j = 0; j < top.length; j++)
      top.items[j]->pconstruct.siblings_kind = SIBLINGS_EXCEPTION;
  }
}

/* The modules of the stdlib whose functions have labels only in their
   interface (e.g. BytesLabels.blit_string, OCaml 5.6's utf8_lexeme.ml):
   the implementation is `include Bytes`, compiled with -nolabels. The type
   checker orders the arguments as the labels of the interface, which we do
   not know: we take them in the order of the source. (Were they not in
   that order, the rebuilt compiler would differ: this cannot make a check
   succeed wrongly.) */
static int is_labels_module(const char *name)
{
  return strcmp(name, "ArrayLabels") == 0 ||
    strcmp(name, "BytesLabels") == 0 || strcmp(name, "ListLabels") == 0 ||
    strcmp(name, "StringLabels") == 0 ||
    strcmp(name, "FloatArrayLabels") == 0;
}

/* For an application `head args` (with these labels): record, in the
   constructors among the arguments of `M.f`, that they may be of a type of
   M (Construct.applied_in). Returns the labels to use (see
   is_labels_module). */
static struct strings *application_hints(struct node *head,
                                         struct list args,
                                         struct strings labels)
{
  struct strings *result = xmalloc(sizeof *result);
  *result = labels;
  if (head->kind != NK_Var || head->var.path == NULL ||
      head->var.path->length == 0)
    return result;
  const char *module = head->var.path->items[0];
  for (int i = 0; i < args.length; i++)
    if (args.items[i]->kind == NK_Construct)
      args.items[i]->construct.applied_in = module;
  if (is_labels_module(module)) {
    for (int i = 0; i < labels.length; i++)
      if (labels.items[i][0] != '\0' && labels.items[i][0] != '~')
        return result;
    struct strings *unlabelled = xmalloc(sizeof *unlabelled);
    for (int i = 0; i < labels.length; i++) strings_push(unlabelled, "");
    return unlabelled;
  }
  return result;
}

/* Record the type of the expression e given by an annotation (the path of
   its head type constructor, or NULL): on the constructors it may
   evaluate to (they are then disambiguated by that type). */
static void annotate(struct node *e, struct strings *path)
{
  if (path == NULL) return;
  switch (e->kind) {
  case NK_Construct:
    if (e->construct.annot == NULL) e->construct.annot = path;
    break;
  case NK_If:
    annotate(e->if_.then_, path);
    if (e->if_.else_ != NULL) annotate(e->if_.else_, path);
    break;
  case NK_Match:
    for (int i = 0; i < e->match.cases.length; i++)
      annotate(e->match.cases.items[i]->case_.body, path);
    if (e->match.exn_cases != NULL)
      for (int i = 0; i < e->match.exn_cases->length; i++)
        annotate(e->match.exn_cases->items[i]->case_.body, path);
    break;
  case NK_Try:
    annotate(e->try_.body, path);
    for (int i = 0; i < e->try_.cases.length; i++)
      annotate(e->try_.cases.items[i]->case_.body, path);
    break;
  case NK_Sequence:
    annotate(e->sequence.second, path);
    break;
  case NK_Let: annotate(e->let.body, path); break;
  case NK_LetOpen: annotate(e->let_open.body, path); break;
  case NK_LetModule: annotate(e->let_module.body, path); break;
  case NK_LetException: annotate(e->let_exception.body, path); break;
  default: break;
  }
}

/* The same for a pattern. */
static void annotate_pattern(struct node *pat, struct strings *path)
{
  if (path == NULL) return;
  switch (pat->kind) {
  case NK_PConstruct:
    if (pat->pconstruct.annot == NULL) pat->pconstruct.annot = path;
    break;
  case NK_PVar:
    if (pat->pvar.annot == NULL) pat->pvar.annot = path;
    break;
  case NK_POr:
    annotate_pattern(pat->por.left, path);
    annotate_pattern(pat->por.right, path);
    break;
  case NK_PAlias:
    annotate_pattern(pat->palias.pat, path);
    break;
  default: break;
  }
}

/* If the tokens of a type are `[params] M.N.t` (and nothing else), the path
   of the type constructor ("M", "N", "t"), else NULL. */
static struct strings *type_name(struct token *tokens, long length)
{
  if (length == 0 || tokens[length - 1].kind != TK_LIDENT) return NULL;
  for (long i = 0; i < length; i++)
    if (tokens[i].kind == TK_MINUSGREATER || tokens[i].kind == TK_STAR ||
        tokens[i].kind == TK_AS)
      return NULL;
  /* the names, from the last one back */
  struct strings reversed = {0, 0, NULL};
  strings_push(&reversed, value(&tokens[length - 1]));
  long i = length - 2;
  while (i >= 1 && tokens[i].kind == TK_DOT && tokens[i - 1].kind == TK_UIDENT) {
    strings_push(&reversed, value(&tokens[i - 1]));
    i -= 2;
  }
  struct strings names = {0, 0, NULL};
  for (int j = reversed.length - 1; j >= 0; j--)
    strings_push(&names, reversed.items[j]);
  return path_of(names);
}

/* -- Entry points ----------------------------------------------------------- */

static struct parser make_parser(const char *text, size_t length,
                                 const char *file)
{
  struct parser p;
  size_t count;
  p.tokens = tokenize(text, length, file, &count);
  p.count = count;
  p.pos = 0;
  p.file = file;
  p.type_head = NULL;
  return p;
}

struct list parse_implementation(const char *text, size_t length,
                                 const char *file)
{
  struct parser p = make_parser(text, length, file);
  return parse_structure(&p, TK_EOF);
}

struct list parse_interface(const char *text, size_t length,
                            const char *file)
{
  struct parser p = make_parser(text, length, file);
  return parse_signature(&p, TK_EOF);
}
