/* Expressions and patterns compiled to trees of C closures: a translation
   of camlpyrun/compiler.py, whose docstring explains the scheme. In
   short:

   `compile(expr, sc, tail)` turns an expression into a `struct code`: a C
   function and its data (one struct per kind of code, starting with a
   struct code), which computes the value of the expression in a frame.
   The syntax tree is examined once, not each time the expression is
   evaluated. Patterns are compiled the same way (`compile_pattern`) into
   matchers.

   Variables. Each call of a function has a frame: an array on the C
   stack whose slot 0 is the closure being run, and the other slots the
   values of the variables bound in the function (parameters, `let`,
   `match`, `for`...): each binding of a variable in the source has its
   own slot, known when compiling (struct scope, struct frame_scope).
   Closures are flat: they copy, when they are made, the values of the
   variables of enclosing functions that the function uses (and the
   functions inside it), and the code reads them from the fields of the
   closure (struct getter). As variables are immutable, the copy is the
   variable; a closure made in a loop has the values of its iteration.
   Unlike camlpyrun, which captures frames, nothing refers to a frame
   once its call returns. `let rec` fills the closures again once all the
   values of the group are made (run_let_rec).

   What is not a local variable (the components of structures,
   constructors, types, modules) is looked up in an environment (struct
   env), which is also in a slot: the frame of an expression at the level
   of a structure holds the environment of the structure, and `let open`,
   `let module` and `let exception` put an extended environment in a new
   slot. In `let open M in e`, a local variable of e bound outside the
   `open` may be hidden by a component of M: this is checked when the
   variable is used. Module expressions (`let module M = struct ... end`,
   first-class modules) see the local variables in an environment made of
   their values (`module_env`).

   Tail calls: an application in tail position (`tail`: the body of a
   function, and the branches, bodies and second parts of what is in tail
   position) does not call the function: it returns TAIL_CALL, with the
   function, its closure and its arguments in `tail`, and whatever runs
   the body of a function (`run`) loops until it gets a value, with a new
   frame each time.

   Exceptions are OCaml's: raised with caml_raise, caught with TRY (see
   runtime.h).

   Evaluation order follows ocamlc: the arguments of an application, and
   the components of tuples and constructors, right to left (then the
   function, for applications); `let ... and ...` left to right; the
   components of a tuple that is matched (without exception cases) left to
   right. */

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "compile.h"
#include "disambiguate.h"
#include "modules.h"
#include "prims.h"

#include <caml/custom.h>

/* -- Compiled code ----------------------------------------------------------- */

/* Compiled code: `run` computes the value in the frame f. Code that can
   take the type of the expected value (a constructor, see hinted) also
   has `typed`. */
struct code;
struct scope;
typedef value (*run_fn)(struct code *c, value *f);
typedef value (*typed_fn)(struct code *c, value *f, struct type_info *t);
struct code {
  run_fn run;
  typed_fn typed;
};

#define RUN(c, f) ((c)->run((c), (f)))

static value run_with_type(struct code *c, value *f, struct type_info *t)
{
  return c->typed != NULL ? c->typed(c, f, t) : c->run(c, f);
}

/* A new struct of the given type (a kind of code), its fields zero. */
#define NEW(type) ((type *) xmalloc(sizeof(type)))

static struct code *compile(struct node *e, struct scope *sc, int tail);

/* Values that are not values of the program, as blocks of their own:
   TAIL_CALL (see the top of this file) and NO_MATCH (see
   compile_cases). */
static value sentinels[4] = {
  Make_header(1, Abstract_tag, 0), 0, Make_header(1, Abstract_tag, 0), 0
};
#define TAIL_CALL ((value) &sentinels[1])
#define NO_MATCH ((value) &sentinels[3])

/* -- Frames ------------------------------------------------------------------ */

/* A frame: the variables of a call of a function (or of an expression at
   the level of a structure), in slots 1...; slot 0 is the closure being
   run (0 at the level of a structure), whose fields hold the values of
   the variables of enclosing functions that it uses (see closure). A
   frame is an array local to the C function that runs the code (run,
   eval_expr, eval_let): nothing refers to it once the call returns, as
   closures copy the values they use. */
#define FRAME_CLOSURE(f) ((f)[0])

/* -- Scopes (when compiling) ------------------------------------------------- */

/* The frame of a function (or of an expression at the level of a
   structure), when compiling: the frame of the enclosing function, the
   number of its slots (slot 0: the closure), and the variables of
   enclosing frames that the function uses: the values its closures
   capture, by frame and slot, in the order of the fields of the closure.
   `closed` once the code that makes its closures is compiled: no
   variable can be captured after that. */
struct frame_scope {
  struct frame_scope *parent;
  int size;
  struct pointers captured_frames;
  struct pointers captured_slots;       /* (slots as pointers) */
  int closed;
};

static int alloc_slot(struct frame_scope *frame)
{
  return frame->size++;
}

/* What is in scope at a point of the source, when compiling: a chain of
   variables (VAR: `name` is in `slot` of `frame`) and of environments
   (OPEN or ENV: the environment is in `slot` of `frame`; OPEN for `let
   open`, whose module may hide the variables before it), innermost first.
   `frame` is the frame of the code being compiled; `env_frame` and
   `env_slot` where the current environment is. */
enum scope_kind { VAR, OPEN, ENV };
struct scope {
  struct frame_scope *frame;
  enum scope_kind kind;
  const char *name;
  int slot;
  struct frame_scope *env_frame;
  int env_slot;
  struct scope *next;
  struct strings *annot;        /* VAR: the path of its type, if annotated */
};

static struct scope *new_scope(struct frame_scope *frame, enum scope_kind kind,
                               const char *name, int slot,
                               struct frame_scope *env_frame, int env_slot,
                               struct scope *next)
{
  struct scope *s = NEW(struct scope);
  s->frame = frame;
  s->kind = kind;
  s->name = name;
  s->slot = slot;
  s->env_frame = env_frame;
  s->env_slot = env_slot;
  s->next = next;
  return s;
}

static struct scope *bind(struct scope *sc, const char *name, int slot,
                          struct strings *annot)
{
  struct scope *s = new_scope(sc->frame, VAR, name, slot, sc->env_frame,
                              sc->env_slot, sc);
  s->annot = annot;
  return s;
}

/* The environment is now in `slot` of the current frame. */
static struct scope *with_env(struct scope *sc, int slot, int opened)
{
  return new_scope(sc->frame, opened ? OPEN : ENV, NULL, slot, sc->frame,
                   slot, sc);
}

/* The scope of the body of a function, which runs in a new frame, inside
   the current one. */
static struct scope *new_frame_scope(struct scope *sc)
{
  struct frame_scope *frame = NEW(struct frame_scope);
  frame->parent = sc->frame;
  frame->size = 1;
  return new_scope(frame, ENV, NULL, 0, sc->env_frame, sc->env_slot, sc);
}

/* The scope of an expression at the level of a structure: a frame whose
   slot 1 is the environment. */
static struct scope *toplevel_scope(void)
{
  struct frame_scope *frame = NEW(struct frame_scope);
  frame->size = 1;
  int slot = alloc_slot(frame);
  return new_scope(frame, ENV, NULL, slot, frame, slot, NULL);
}

/* Where the value of a variable (or an environment) is, from code running
   in a frame: in slot `index` of the frame, or, if `captured`, the value
   number `index` captured by its closure. */
struct getter {
  int captured, index;
};

/* The number of the value of slot `slot` of the frame `target` among
   those captured by the closures of `frame` (a function inside target):
   added if it is new. */
static int capture(struct frame_scope *frame, struct frame_scope *target,
                   int slot)
{
  for (int i = 0; i < frame->captured_frames.length; i++)
    if (frame->captured_frames.items[i] == target
        && (long) frame->captured_slots.items[i] == slot)
      return i;
  if (frame->closed)
    fatal("internal error: a variable captured after the closures that "
          "capture it were compiled");
  push(&frame->captured_frames, target);
  push(&frame->captured_slots, (void *) (long) slot);
  return frame->captured_frames.length - 1;
}

static struct getter getter(struct frame_scope *frame,
                            struct frame_scope *target, int slot)
{
  struct getter g = {0, slot};
  if (frame != target) {
    g.captured = 1;
    g.index = capture(frame, target, slot);
  }
  return g;
}

static value get(value *f, struct getter g)
{
  return g.captured ? Field(FRAME_CLOSURE(f), CLOSURE_FIELDS + g.index)
                    : f[g.index];
}

static struct getter env_getter(struct scope *sc)
{
  return getter(sc->frame, sc->env_frame, sc->env_slot);
}

static struct env *get_env(value *f, struct getter g)
{
  return (struct env *) get(f, g);
}

/* The variable `name`, if it is a local variable: the scope that binds
   it, and the OPEN scopes between, that may hide it (in *opens). NULL
   otherwise. */
static struct scope *resolve(struct scope *sc, const char *name,
                             struct pointers *opens)
{
  for (; sc != NULL; sc = sc->next) {
    if (sc->kind == VAR) {
      if (strcmp(sc->name, name) == 0) return sc;
    } else if (sc->kind == OPEN) {
      push(opens, sc);
    }
  }
  return NULL;
}

/* The getters of the OPEN scopes `opens`, from the current frame. */
static struct getter *hiding_getters(struct scope *sc, struct pointers *opens)
{
  struct getter *hiding = xmalloc(opens->length * sizeof *hiding);
  for (int i = 0; i < opens->length; i++) {
    struct scope *o = opens->items[i];
    hiding[i] = getter(sc->frame, o->frame, o->slot);
  }
  return hiding;
}

/* Is `name` a component of the module opened by one of the `hiding`
   environments? */
static int hidden(value *f, int n, struct getter *hiding, const char *name,
                  void **result)
{
  for (int i = 0; i < n; i++)
    if (table_get(get_env(f, hiding[i])->vars, name, result)) return 1;
  return 0;
}

/* The environment in which a module expression is evaluated: the current
   one, and, if the module expression can use them, the local variables in
   scope (made into an environment of their values). */
struct local_entry {
  const char *name;
  struct getter get;
  int n_hiding;
  struct getter *hiding;
};

struct module_env {
  struct getter env;
  int n;
  struct local_entry *entries;
};

/* Can a module expression use local variables? */
static int needs_locals(struct node *mexpr)
{
  switch (mexpr->kind) {
  case NK_MPath: return 0;
  case NK_MApply:
    return needs_locals(mexpr->mapply.func)
      || (mexpr->mapply.arg != NULL && needs_locals(mexpr->mapply.arg));
  case NK_MConstraint: return needs_locals(mexpr->mconstraint.mexpr);
  default: return 1;
  }
}

static struct module_env *module_env(struct scope *sc, struct node *mexpr)
{
  struct module_env *me = NEW(struct module_env);
  me->env = env_getter(sc);
  if (!needs_locals(mexpr)) return me;
  struct pointers entries = {0}, opens = {0};
  struct table *seen = new_table();
  for (struct scope *s = sc; s != NULL; s = s->next) {
    if (s->kind == VAR && !table_has(seen, s->name)) {
      table_set(seen, s->name, NULL);
      struct local_entry *e = NEW(struct local_entry);
      e->name = s->name;
      e->get = getter(sc->frame, s->frame, s->slot);
      e->n_hiding = opens.length;
      e->hiding = hiding_getters(sc, &opens);
      push(&entries, e);
    } else if (s->kind == OPEN) {
      push(&opens, s);
    }
  }
  me->n = entries.length;
  me->entries = xmalloc(me->n * sizeof *me->entries);
  for (int i = 0; i < me->n; i++)
    me->entries[i] = *(struct local_entry *) entries.items[i];
  return me;
}

static struct env *make_module_env(struct module_env *me, value *f)
{
  struct env *env = get_env(f, me->env);
  if (me->n == 0) return env;
  struct table *vars = new_table();
  for (int i = me->n - 1; i >= 0; i--) {
    struct local_entry *e = &me->entries[i];
    void *ignored;
    if (!hidden(f, e->n_hiding, e->hiding, e->name, &ignored))
      table_set(vars, e->name, (void *) get(f, e->get));
  }
  return new_env(vars, env);
}

/* Several tables here are keyed by the address of a node of the syntax
   tree (the memos of `contains`, COMPILED, SOME_CONSTANTS). */

/* Does a piece of syntax contain nodes of the kinds `kinds` (a predicate
   of the kind)? (`memo`: the answers so far, by node.) */
static int contains(struct node *node, int (*kinds)(enum node_kind),
                    struct ptrmap *memo)
{
  if (node == NULL) return 0;
  if (kinds(node->kind)) return 1;
  void *answer;
  if (ptrmap_get(memo, node, &answer)) return answer == (void *) 2;
  struct pointers children = {0};
  node_children(node, &children);
  int result = 0;
  for (int i = 0; i < children.length && !result; i++)
    result = contains(children.items[i], kinds, memo);
  ptrmap_set(memo, node, (void *) (long) (result ? 2 : 1));
  return result;
}

static int is_binder_kind(enum node_kind k)
{
  return k == NK_Let || k == NK_Match || k == NK_Try || k == NK_For
    || k == NK_While || k == NK_Fun || k == NK_Lazy || k == NK_LetModule
    || k == NK_LetOpen || k == NK_LetException;
}

/* Does a piece of syntax bind variables (let, match, fun...), or allocate
   slots of the frame? */
static int binds_variables(struct node *node)
{
  static struct ptrmap *memo;
  if (memo == NULL) memo = new_ptrmap();
  return contains(node, is_binder_kind, memo);
}

/* The location of a pattern. */
static struct loc pattern_loc(struct node *p)
{
  switch (p->kind) {
  case NK_PAny: return p->pany.loc;
  case NK_PVar: return p->pvar.loc;
  case NK_PConst: return p->pconst.loc;
  case NK_PRange: return p->prange.loc;
  case NK_PTuple: return p->ptuple.loc;
  case NK_PConstruct: return p->pconstruct.loc;
  case NK_PVariant: return p->pvariant.loc;
  case NK_PRecord: return p->precord.loc;
  case NK_PArray: return p->parray.loc;
  case NK_PLazy: return p->plazy.loc;
  case NK_PException: return p->pexception.loc;
  case NK_PUnpack: return p->punpack.loc;
  case NK_PLocalOpen: return p->plocal_open.loc;
  case NK_PType: return p->ptype.loc;
  case NK_PAlias: return p->palias.loc;
  case NK_POr: return p->por.loc;
  default: { struct loc none = {0}; return none; }
  }
}

/* -- Patterns: declarations (they are compiled at the end) ------------------- */

/* A pattern is compiled to a matcher: a function of the value, the frame
   where it binds its variables (in slots allocated when compiling), the
   environment (where constructors and fields are looked up) and the type
   of the value if known (else NULL: see pattern_construct). It returns
   whether the value matched. */
struct matcher;
typedef int (*match_fn)(struct matcher *m, value v, value *f, struct env *env,
                        struct type_info *t);
struct matcher {
  match_fn match;
};

#define MATCH(m, v, f, env) ((m)->match((m), (v), (f), (env), NULL))

/* What to do after a pattern that binds modules (`(module M)`) matched:
   put them in a new environment, in slot `env_slot`. */
struct post {
  int env_slot;
  int n;
  const char **keys;
  int *slots;
};

static void run_post(struct post *post, value *f, struct env *env)
{
  struct table *vars = new_table();
  for (int i = 0; i < post->n; i++)
    table_set(vars, post->keys[i], value_module(f[post->slots[i]]));
  f[post->env_slot] = (value) new_env(vars, env);
}

static struct scope *bind_pattern(struct node *pat, struct scope *sc,
                                  struct matcher **matcher,
                                  struct post **post);

/* -- Functions --------------------------------------------------------------- */

/* How to bind a parameter that is not a simple variable: the code of its
   default value (or NULL), its matcher, its pattern, where the
   environment is, and its post (see bind_pattern). */
struct binder {
  struct code *default_;
  struct matcher *matcher;
  struct node *pat;
  struct getter env;
  struct post *post;
};

/* A function, compiled: its parameters (Param nodes), whether some are
   labelled, the code of its body (in tail position), the size of its
   frames, and how to bind its parameters: if they are all variables
   without default value (`simple`), to slots 1, 2...; else with
   `binders`. Its closures capture `n_captured` values (see frame_scope):
   `captured`, from the frame where they are made.

   `plain_arity`: its number of parameters if none is labelled, else -1.
   The common case, a closure not partially applied, without labels, given
   exactly its arguments, is then `plain_arity == n` (see the fast paths
   of call, apply and apply_values). */
struct funcode {
  struct function header;
  int n_params;
  struct node **params;
  int labelled, plain_arity;
  struct code *body;
  int size;
  int simple;
  struct binder *binders;
  int n_captured;
  struct getter *captured;
};

static struct funcode *new_funcode(struct list *params, struct node *body,
                                   struct scope *sc)
{
  struct funcode *fc = new_function(sizeof *fc);
  fc->header.kind = FUNCTION_CODE;
  fc->n_params = params->length;
  fc->params = params->items;
  fc->simple = 1;
  for (int i = 0; i < fc->n_params; i++) {
    struct node *p = fc->params[i];
    if (p->param.label[0] != '\0') fc->labelled = 1;
    if (p->param.pat->kind != NK_PVar || p->param.default_ != NULL)
      fc->simple = 0;
  }
  fc->plain_arity = fc->labelled ? -1 : fc->n_params;
  struct frame_scope *outer = sc->frame;
  sc = new_frame_scope(sc);
  struct frame_scope *frame = sc->frame;
  if (fc->simple) {
    for (int i = 0; i < fc->n_params; i++) {
      struct node *pat = fc->params[i]->param.pat;
      sc = bind(sc, pat->pvar.name, alloc_slot(frame), pat->pvar.annot);
    }
  } else {
    fc->binders = xmalloc(fc->n_params * sizeof *fc->binders);
    for (int i = 0; i < fc->n_params; i++) {
      struct node *p = fc->params[i];
      struct binder *b = &fc->binders[i];
      if (p->param.default_ != NULL)
        b->default_ = compile(p->param.default_, sc, 0);
      b->env = env_getter(sc);
      b->pat = p->param.pat;
      sc = bind_pattern(p->param.pat, sc, &b->matcher, &b->post);
    }
  }
  fc->body = compile(body, sc, 1);
  fc->size = frame->size;
  /* what its closures capture, and where they find it in the frame where
     they are made (which may then capture it in turn) */
  frame->closed = 1;
  fc->n_captured = frame->captured_frames.length;
  fc->captured = xmalloc(fc->n_captured * sizeof *fc->captured);
  for (int i = 0; i < fc->n_captured; i++)
    fc->captured[i] = getter(outer, frame->captured_frames.items[i],
                             (long) frame->captured_slots.items[i]);
  return fc;
}

/* Make `f` (fc->size slots) the frame in which to evaluate the body of
   the function `fc` for its closure `closure`, with its parameters bound
   to `values` (one per parameter). Default values of optional parameters
   are computed here, in order, in the scope of the previous parameters. */
static void bind_params(struct funcode *fc, value closure, value *values,
                        value *f)
{
  memset(f, 0, fc->size * sizeof(value));
  FRAME_CLOSURE(f) = closure;
  if (fc->simple) {
    memcpy(f + 1, values, fc->n_params * sizeof(value));
    return;
  }
  /* (values may be the arguments of a tail call, which the code of default
     values may overwrite: see tail_call) */
  value args[fc->n_params > 0 ? fc->n_params : 1];
  memcpy(args, values, fc->n_params * sizeof(value));
  for (int i = 0; i < fc->n_params; i++) {
    struct binder *b = &fc->binders[i];
    value v = args[i];
    if (b->default_ != NULL)
      v = v == Val_none ? RUN(b->default_, f) : Field(v, 0);
    struct env *e = get_env(f, b->env);
    if (!MATCH(b->matcher, v, f, e))
      raise_location(EXN_MATCH_FAILURE, pattern_loc(b->pat));
    if (b->post != NULL) run_post(b->post, f, e);
  }
}

/* A tail call (see the top of this file): the function, its closure, and
   its arguments, copied (the frame of the caller goes away). */
static struct {
  struct funcode *code;
  value closure;
  int size;
  value *args;
} tail;

/* Where the C stack ends, with a margin: beyond, OCaml's Stack_overflow
   is raised (see set_stack_limit). */
static uintptr_t stack_limit;

void set_stack_limit(size_t size)
{
  char here;
  stack_limit = (uintptr_t) &here - size + STACK_MARGIN;
}

/* Call the function `fc` (of the closure `closure`) with the values of its
   parameters, then the tail calls it ends with: each in a frame here. */
static value run(struct funcode *fc, value closure, value *args)
{
  char here;
  if ((uintptr_t) &here < stack_limit)
    raise_exception(predefined_slot(EXN_STACK_OVERFLOW));
  for (;;) {
    value frame[fc->size];
    bind_params(fc, closure, args, frame);
    value result = RUN(fc->body, frame);
    if (result != TAIL_CALL) return result;
    fc = tail.code;
    closure = tail.closure;
    args = tail.args;
  }
}

static value tail_call(struct funcode *fc, value closure, value *args)
{
  if (fc->n_params > tail.size) {
    free(tail.args);
    tail.size = 2 * fc->n_params;
    tail.args = heap_alloc(tail.size * sizeof(value));
  }
  memcpy(tail.args, args, fc->n_params * sizeof(value));
  tail.code = fc;
  tail.closure = closure;
  return TAIL_CALL;
}

/* Function values (see values.h): a closure, its code and the values it
   captured; a partially applied closure (PARTIAL): the closure, the
   arguments of its parameters so far (`filled`, MISSING where there is
   none yet) and those for the function it returns (`pending`); or a
   primitive, and its arguments so far. */
struct pending {
  int n;
  const char **labels;
  value *values;
};

static struct function *PARTIAL;

static int is_partial(value g)
{
  return is_function(g) && closure_function(g)->kind == FUNCTION_PARTIAL;
}

/* (a closure, partially applied or not) */
static int is_code(value g)
{
  return is_function(g) && (closure_function(g)->kind == FUNCTION_CODE
                            || closure_function(g)->kind == FUNCTION_PARTIAL);
}

static int is_prim(value g)
{
  return is_function(g) && closure_function(g)->kind == FUNCTION_PRIM;
}

/* The closure, its code, and what it has of its arguments */
static value closure_of(value g)
{
  return is_partial(g) ? Field(g, CLOSURE_FIELDS) : g;
}

static struct funcode *closure_code(value g)
{
  return (struct funcode *) Field(closure_of(g), 0);
}

static value *closure_filled(value g)
{
  return is_partial(g) ? (value *) Field(g, CLOSURE_FIELDS + 1) : NULL;
}

static struct pending *closure_pending(value g)
{
  return is_partial(g) ? (struct pending *) Field(g, CLOSURE_FIELDS + 2)
                       : NULL;
}

static value partial(value g, value *filled, struct pending *pending)
{
  if (PARTIAL == NULL) {
    PARTIAL = new_function(sizeof *PARTIAL);
    PARTIAL->kind = FUNCTION_PARTIAL;
  }
  value p = make_function(PARTIAL, 3);
  Field(p, CLOSURE_FIELDS) = closure_of(g);
  Field(p, CLOSURE_FIELDS + 1) = (value) filled;
  Field(p, CLOSURE_FIELDS + 2) = (value) pending;
  return p;
}

#define PRIM(g) ((struct prim *) Field(g, 0))
#define PRIM_ARGS(g) ((value *) Field(g, CLOSURE_FIELDS))
#define PRIM_N_ARGS(g) ((long) Field(g, CLOSURE_FIELDS + 1))

/* The values a closure of `fc` captures, from the frame f where it is made
   (see frame_scope). */
static void capture_values(value c, struct funcode *fc, value *f)
{
  for (int i = 0; i < fc->n_captured; i++)
    Field(c, CLOSURE_FIELDS + i) = get(f, fc->captured[i]);
}

static value closure(struct funcode *fc, value *f)
{
  value c = make_function(&fc->header, fc->n_captured);
  capture_values(c, fc, f);
  return c;
}

/* -- Labelled and optional arguments ----------------------------------------- */

/* Labelled and optional arguments are matched with parameters at run time,
   following what the type checker does at compile time
   (collect_apply_args in typing/typecore.ml), with the parameters of the
   closure being applied standing for the type of the function:

   - each parameter, in order, takes the first argument with its label
     (the first unlabelled argument for an unlabelled parameter); `~l:e`
     given for an optional parameter `?l` is passed as `Some e`;
   - an optional parameter without an argument is "eliminated" (gets None)
     if an unlabelled argument remains to be matched at that point;
   - other parameters without an argument stay missing: the result is a
     partial application;
   - arguments not matched by any parameter are for the result of the
     function;
   - as an exception, if all arguments are unlabelled and there are at
     least as many of them as (non-optional) parameters, at least one of
     which is labelled, labels are ignored: arguments are matched in order,
     and optional parameters are eliminated. */

/* An entry of an assignment (below): the parameter has no argument, or is
   an optional parameter that gets None. */
#define NOT_ASSIGNED (-1)
#define ELIMINATED (-2)

/* The name of an argument's label: "l" for "~l" or "?l", "" for "". */
static const char *label_name(const char *label)
{
  return label[0] == '\0' ? label : label + 1;
}

/* Match `n` arguments (given by their labels) with the parameters of a
   closure (those still missing, if `filled` is not NULL): sets
   assignment[i], for each parameter i, to the index of its argument (or
   NOT_ASSIGNED or ELIMINATED). The arguments left over are those of no
   parameter. */
static void assign(struct funcode *fc, value *filled, const char **labels,
                   int n, int *assignment)
{
  int remaining[n > 0 ? n : 1];
  int n_remaining = n;
  for (int j = 0; j < n; j++) remaining[j] = j;
  int all_unlabelled = 1;
  for (int j = 0; j < n; j++)
    if (labels[j][0] != '\0') all_unlabelled = 0;
  int labelled_required = 0, required = 0;
  for (int i = 0; i < fc->n_params; i++) {
    assignment[i] = NOT_ASSIGNED;
    if (filled != NULL && filled[i] != MISSING) continue;
    struct node *p = fc->params[i];
    if (!p->param.optional) {
      required++;
      if (p->param.label[0] != '\0') labelled_required = 1;
    }
  }
  int ignore_labels = all_unlabelled && labelled_required && n >= required;
  for (int i = 0; i < fc->n_params; i++) {
    if (filled != NULL && filled[i] != MISSING) continue;
    if (n_remaining == 0) break;
    struct node *p = fc->params[i];
    if (ignore_labels) {
      if (p->param.optional) {
        assignment[i] = ELIMINATED;
      } else {
        assignment[i] = remaining[0];
        memmove(remaining, remaining + 1, --n_remaining * sizeof(int));
      }
      continue;
    }
    int k;
    for (k = 0; k < n_remaining; k++)
      if (strcmp(label_name(labels[remaining[k]]), p->param.label) == 0)
        break;
    if (k < n_remaining) {
      assignment[i] = remaining[k];
      memmove(remaining + k, remaining + k + 1,
              (--n_remaining - k) * sizeof(int));
    } else if (p->param.optional) {
      for (k = 0; k < n_remaining; k++)
        if (labels[remaining[k]][0] == '\0') {
          assignment[i] = ELIMINATED;
          break;
        }
    }
  }
}

static int is_static(struct node *e, value v);

/* `Some v`, for an argument `~l:e` (of value v) given for an optional
   parameter `?l`: the type checker wraps it in `Some`, which is a constant
   if e is (see is_static), the same value each time. */
static value some(struct node *e, value v)
{
  static struct ptrmap *constants;
  if (e == NULL || !is_static(e, v)) return make_block(0, 1, &v);
  if (constants == NULL) constants = new_ptrmap();
  void *c;
  if (!ptrmap_get(constants, e, &c)) {
    c = (void *) make_block(0, 1, &v);
    ptrmap_set(constants, e, c);
  }
  return (value) c;
}

/* The result of giving arguments to a closure (saturate): it has all its
   arguments, and `code` is to run (for `closure`) with the values of its
   parameters `args` (to free after, if `args_owned`), then applied to the
   `rest` of the arguments, if any; or it does not, and `partial` is the
   closure partially applied. */
struct saturated {
  struct funcode *code;
  value closure;
  value *args;
  int args_owned;
  int n_rest;
  value *rest;
  const char **rest_labels;
  value partial;
};

/* Give arguments to the closure `g`: returns 1 if all its parameters then
   have one. `assignment` is the result of `assign` for these arguments if
   already known, else NULL; `exprs`, the expressions of the arguments, if
   known (see some). */
static int saturate(value g, int n, value *values, const char **labels,
                    int *assignment, struct node **exprs,
                    struct saturated *s)
{
  struct funcode *fc = closure_code(g);
  int np = fc->n_params;
  value *old = closure_filled(g);
  struct pending *pending = closure_pending(g);
  s->code = fc;
  s->closure = closure_of(g);
  if (old == NULL && labels == NULL && !fc->labelled) {
    /* Fast path: no labels */
    if (n < np) {
      value *filled = xmalloc(np * sizeof(value));
      for (int i = 0; i < np; i++) filled[i] = i < n ? values[i] : MISSING;
      s->partial = partial(g, filled, NULL);
      return 0;
    }
    s->args = values;
    s->args_owned = 0;
    s->n_rest = n - np;
    s->rest = values + np;
    s->rest_labels = NULL;
    return 1;
  }
  const char *unlabelled[n > 0 ? n : 1];
  if (labels == NULL) {
    for (int j = 0; j < n; j++) unlabelled[j] = "";
    labels = unlabelled;
  }
  int computed[np > 0 ? np : 1];
  if (assignment == NULL) {
    assign(fc, old, labels, n, computed);
    assignment = computed;
  }
  value *filled = heap_alloc(np * sizeof(value));
  for (int i = 0; i < np; i++) filled[i] = old != NULL ? old[i] : MISSING;
  int used[n > 0 ? n : 1];
  memset(used, 0, sizeof used);
  for (int i = 0; i < np; i++) {
    int j = assignment[i];
    if (j == NOT_ASSIGNED) continue;
    if (j == ELIMINATED) {
      filled[i] = Val_none;
      continue;
    }
    used[j] = 1;
    if (fc->params[i]->param.optional && labels[j][0] == '~')
      filled[i] = some(exprs != NULL ? exprs[j] : NULL, values[j]);
    else
      filled[i] = values[j];
  }
  /* the rest: the pending arguments, then those left over */
  struct pending *rest = heap_alloc(sizeof *rest);
  int n_old = pending != NULL ? pending->n : 0;
  rest->labels = heap_alloc((n_old + n + 1) * sizeof(const char *));
  rest->values = heap_alloc((n_old + n + 1) * sizeof(value));
  for (int k = 0; k < n_old; k++) {
    rest->labels[rest->n] = pending->labels[k];
    rest->values[rest->n++] = pending->values[k];
  }
  for (int j = 0; j < n; j++)
    if (!used[j]) {
      rest->labels[rest->n] = labels[j];
      rest->values[rest->n++] = values[j];
    }
  for (int i = 0; i < np; i++)
    if (filled[i] == MISSING) {
      s->partial = partial(g, filled, rest);
      return 0;
    }
  int all_unlabelled = 1;
  for (int k = 0; k < rest->n; k++)
    if (rest->labels[k][0] != '\0') all_unlabelled = 0;
  /* (made for each call: filled is freed after it, and rest now if empty,
     the usual case) */
  s->args = filled;
  s->args_owned = 1;
  s->n_rest = rest->n;
  s->rest = rest->values;
  s->rest_labels = all_unlabelled ? NULL : rest->labels;
  if (rest->n == 0) {
    free(rest->labels);
    free(rest->values);
    free(rest);
    s->rest = NULL;
    s->rest_labels = NULL;
  }
  return 1;
}

/* Apply the function value `g` to the values of the arguments of an
   application (see saturate for `assignment` and `exprs`). All calls but
   the last are made here; the last one is a tail call if `tail`. */
static value call(value g, int n, value *values, const char **labels,
                  int *assignment, struct node **exprs, int tail)
{
  while (is_code(g)) {
    struct funcode *fc = closure_code(g);
    if (labels == NULL && !is_partial(g) && fc->plain_arity == n)
      /* Fast path: exactly its arguments, no labels */
      return tail ? tail_call(fc, g, values) : run(fc, g, values);
    struct saturated s;
    if (!saturate(g, n, values, labels, assignment, exprs, &s))
      return s.partial;
    assignment = NULL;
    exprs = NULL;
    value result = s.n_rest == 0 && tail
      ? tail_call(s.code, s.closure, s.args)
      : run(s.code, s.closure, s.args);
    if (s.args_owned) free(s.args);
    if (s.n_rest == 0) return result;
    g = result;
    n = s.n_rest;
    values = s.rest;
    labels = s.rest_labels;
  }
  return apply(g, n, values, labels);
}

value apply(value g, int n, value *values, const char **labels)
{
  value buffer[16];             /* (for the arguments of primitives) */
  for (;;) {
    value result;
    if (is_code(g)) {
      struct funcode *fc = closure_code(g);
      if (labels == NULL && !is_partial(g) && fc->plain_arity == n)
        return run(fc, g, values);
      struct saturated s;
      if (!saturate(g, n, values, labels, NULL, NULL, &s)) return s.partial;
      result = run(s.code, s.closure, s.args);
      if (s.args_owned) free(s.args);
      n = s.n_rest;
      values = s.rest;
      labels = s.rest_labels;
    } else if (is_prim(g)) {
      struct prim *p = PRIM(g);
      if (labels != NULL) fatal("labelled arguments for primitive %s", p->name);
      int k = PRIM_N_ARGS(g);
      if (k > 0) {
        /* the arguments it has, then these */
        value *all = k + n <= 16 ? buffer : xmalloc((k + n) * sizeof(value));
        memmove(all + k, values, n * sizeof(value));
        memcpy(all, PRIM_ARGS(g), k * sizeof(value));
        values = all;
        n += k;
      }
      if (n < p->arity) {
        value *args = xmalloc(n * sizeof(value));
        memcpy(args, values, n * sizeof(value));
        value f = make_function(&p->header, 2);
        Field(f, CLOSURE_FIELDS) = (value) args;
        Field(f, CLOSURE_FIELDS + 1) = (value) (long) n;
        return f;
      }
      result = call_prim(p, values);
      values += p->arity;
      n -= p->arity;
    } else {
      fatal("applying a non-function value");
    }
    if (n == 0) return result;
    g = result;
  }
}

/* An application, once the function and its arguments are evaluated (n
   values, without labels). */
static value apply_values(value g, int n, value *values, int tail)
{
  if (is_prim(g) && PRIM_N_ARGS(g) == 0 && PRIM(g)->arity == n)
    return call_prim(PRIM(g), values);
  if (is_code(g) && !is_partial(g)) {
    struct funcode *fc = closure_code(g);
    if (fc->plain_arity == n)
      return tail ? tail_call(fc, g, values) : run(fc, g, values);
  }
  return call(g, n, values, NULL, NULL, NULL, tail);
}

struct code_fun {
  struct code base;
  struct funcode *fc;
};

static value run_fun(struct code *c, value *f)
{
  return closure(((struct code_fun *) c)->fc, f);
}

static struct code *compile_fun(struct node *e, struct scope *sc, int tail)
{
  struct code_fun *c = NEW(struct code_fun);
  c->base.run = run_fun;
  c->fc = new_funcode(&e->fun.params, e->fun.body, sc);
  return &c->base;
}

value function(struct list *params, struct node *body, struct env *env)
{
  struct scope *sc = toplevel_scope();
  struct funcode *fc = new_funcode(params, body, sc);
  value frame[sc->frame->size];
  memset(frame, 0, sizeof frame);
  frame[1] = (value) env;
  return closure(fc, frame);
}

/* -- Applications ------------------------------------------------------------ */

struct code_apply {
  struct code base;
  struct code *func;
  int n;
  struct code **args;
  struct node **exprs;          /* the arguments */
  const char **labels;          /* NULL if none */
  int is_var, tail;
  /* e1 && e2 and the like (see run_special) */
  struct code *a1_tail;
  enum prim_special revapply;
};

/* f e1 ... en, without labels: the arguments right to left, then the
   function. */
static value run_apply(struct code *code, value *f)
{
  struct code_apply *c = (struct code_apply *) code;
  value values[c->n];
  for (int i = c->n - 1; i >= 0; i--) values[i] = RUN(c->args[i], f);
  return apply_values(RUN(c->func, f), c->n, values, c->tail);
}

/* e1 && e2 and e1 || e2 (if && and || are the primitives): the second
   operand is in tail position, and only evaluated if needed. x |> f and
   f @@ x: ocamlc compiles them as f x, x first. */
static value run_special(struct code *code, value *f)
{
  struct code_apply *c = (struct code_apply *) code;
  value g = RUN(c->func, f);
  if (is_prim(g) && PRIM_N_ARGS(g) == 0) {
    enum prim_special special = PRIM(g)->special;
    if (special == PRIM_SEQUAND || special == PRIM_SEQUOR) {
      int is_and = special == PRIM_SEQUAND;
      if (Bool_val(RUN(c->args[0], f)) != is_and) return Val_bool(!is_and);
      return RUN(c->a1_tail, f);
    }
    if (c->revapply != PRIM_ORDINARY && special == c->revapply) {
      value x, h;
      if (special == PRIM_REVAPPLY) {
        x = RUN(c->args[0], f);
        h = RUN(c->args[1], f);
      } else {
        x = RUN(c->args[1], f);
        h = RUN(c->args[0], f);
      }
      return apply_values(h, 1, &x, c->tail);
    }
  }
  /* Not one of those primitives: an ordinary application (the arguments
     right to left; the function, a variable, was looked up first, which
     has no effect) */
  value values[2];
  values[1] = RUN(c->args[1], f);
  values[0] = RUN(c->args[0], f);
  return apply_values(g, 2, values, c->tail);
}

/* An application with labels. As in ocamlc, arguments are evaluated right
   to left in the order of the parameters they are matched with (whatever
   their order in the source), after the arguments that are for the result
   of the function. To know that order, the function is evaluated first,
   if this has no side effect (it is a variable); otherwise, the arguments
   are evaluated right to left in the order of the source, then the
   function. */
static value run_labelled(struct code *code, value *f)
{
  struct code_apply *c = (struct code_apply *) code;
  int n = c->n;
  value values[n];
  value g;
  if (c->is_var) {
    g = RUN(c->func, f);
    if (is_code(g)) {
      struct funcode *fc = closure_code(g);
      int assignment[fc->n_params > 0 ? fc->n_params : 1];
      assign(fc, closure_filled(g), c->labels, n, assignment);
      int used[n];
      memset(used, 0, sizeof used);
      for (int i = 0; i < fc->n_params; i++)
        if (assignment[i] >= 0) used[assignment[i]] = 1;
      /* the arguments left over, right to left, then those of the
         parameters, from the last one */
      for (int j = n - 1; j >= 0; j--)
        if (!used[j]) values[j] = RUN(c->args[j], f);
      for (int i = fc->n_params - 1; i >= 0; i--)
        if (assignment[i] >= 0)
          values[assignment[i]] = RUN(c->args[assignment[i]], f);
      return call(g, n, values, c->labels, assignment, c->exprs, c->tail);
    }
    for (int j = n - 1; j >= 0; j--) values[j] = RUN(c->args[j], f);
  } else {
    for (int j = n - 1; j >= 0; j--) values[j] = RUN(c->args[j], f);
    g = RUN(c->func, f);
  }
  return call(g, n, values, c->labels, NULL, c->exprs, c->tail);
}

static int is_special_name(const char *name)
{
  static const char *names[] = { "&&", "||", "&", "or", "|>", "@@", NULL };
  for (int i = 0; names[i] != NULL; i++)
    if (strcmp(name, names[i]) == 0) return 1;
  return 0;
}

static struct code *compile_apply(struct node *e, struct scope *sc, int tail)
{
  struct code_apply *c = NEW(struct code_apply);
  struct node *func = e->apply.func;
  c->func = compile(func, sc, 0);
  c->n = e->apply.args.length;
  c->exprs = e->apply.args.items;
  c->args = xmalloc(c->n * sizeof *c->args);
  for (int i = 0; i < c->n; i++) c->args[i] = compile(c->exprs[i], sc, 0);
  c->is_var = func->kind == NK_Var;
  c->tail = tail;
  if (e->apply.labels != NULL) {
    c->labels = e->apply.labels->items;
    c->base.run = run_labelled;
  } else if (c->is_var && c->n == 2 && is_special_name(func->var.name)) {
    /* (compiled again in tail position only if needed: compiling it twice
       at every level of e1 && e2 && ... would be exponential) */
    c->a1_tail = tail ? compile(c->exprs[1], sc, 1) : c->args[1];
    if (strcmp(func->var.name, "|>") == 0) c->revapply = PRIM_REVAPPLY;
    else if (strcmp(func->var.name, "@@") == 0) c->revapply = PRIM_APPLY;
    c->base.run = run_special;
  } else {
    c->base.run = run_apply;
  }
  return &c->base;
}

/* -- Variables and constants ------------------------------------------------- */

/* The value of __LOC__ and the like at location `loc` (as computed by
   Translprim.lambda_of_loc): a constant (see is_static), the same value
   each time. */
static value compute_location_value(const char *kind, struct loc loc)
{
  if (strcmp(kind, "FILE") == 0) return ocaml_string(loc.file);
  if (strcmp(kind, "LINE") == 0) return Val_long(loc.line);
  if (strcmp(kind, "LOC") == 0) {
    char *s = xmalloc(strlen(loc.file) + 100);
    sprintf(s, "File \"%s\", line %ld, characters %d-%d", loc.file, loc.line,
            loc.col, loc.end_col);
    return ocaml_string(s);
  }
  if (strcmp(kind, "POS") == 0) {
    value fields[4] = {
      ocaml_string(loc.file), Val_long(loc.line), Val_long(loc.col),
      Val_long(loc.end_col)
    };
    return make_block(0, 4, fields);
  }
  if (strcmp(kind, "MODULE") == 0) {
    const char *base = strrchr(loc.file, '/');
    char *name = copy_string(base == NULL ? loc.file : base + 1);
    char *dot = strchr(name, '.');
    if (dot != NULL) *dot = '\0';
    if (name[0] >= 'a' && name[0] <= 'z') name[0] += 'A' - 'a';
    return ocaml_string(name);
  }
  fatal("unsupported primitive %%loc_%s", kind);
}

static value location_value(const char *kind, struct loc loc)
{
  static struct table *values;
  if (values == NULL) values = new_table();
  char *key = xmalloc(strlen(loc.file) + strlen(kind) + 80);
  sprintf(key, "%s %s:%ld:%d:%d", kind, loc.file, loc.line, loc.col,
          loc.end_col);
  void *v;
  if (!table_get(values, key, &v)) {
    v = (void *) compute_location_value(kind, loc);
    table_set(values, key, v);
  }
  return (value) v;
}

/* The value v of a variable used at `loc`; for __LOC__ and the like, its
   value there: it depends on where it is used. */
static value located(value v, struct loc loc)
{
  const char *kind = loc_prim_kind(v);
  return kind == NULL ? v : location_value(kind, loc);
}

/* The value v of a variable at a use: for an external without
   parameters, the value of its primitive now. */
static value used(value v)
{
  value prim = prim_at_use_function(v);
  if (prim == 0) return v;
  value unit = Val_unit;
  return call_prim((struct prim *) closure_function(prim), &unit);
}

/* For what is looked up in an environment: the last environment and
   value (environments do not change once made, and code usually runs in
   the same environment, e.g. that of the structure where a function is
   defined). */
struct code_var {
  struct code base;
  const char *name;
  struct strings *path;
  struct loc loc;
  struct getter env;
  struct env *last_env;
  value last;
  /* a local variable, and the opened modules that may hide it */
  struct getter local;
  int n_hiding;
  struct getter *hiding;
};

static value run_var_path(struct code *code, value *f)
{
  struct code_var *c = (struct code_var *) code;
  struct env *e = get_env(f, c->env);
  if (e != c->last_env) {
    struct module *m = module_path(e, c->path->items, c->path->length);
    c->last = located((value) lookup_component(m, "", c->name), c->loc);
    c->last_env = e;
  }
  return used(c->last);
}

/* a component of a structure, or a primitive */
static value run_var_global(struct code *code, value *f)
{
  struct code_var *c = (struct code_var *) code;
  struct env *e = get_env(f, c->env);
  if (e != c->last_env) {
    void *v;
    if (!env_find(e, c->name, &v))
      fatal_at(c->loc, "Unbound value %s", c->name);
    c->last = located((value) v, c->loc);
    c->last_env = e;
  }
  return used(c->last);
}

static value run_var_local(struct code *code, value *f)
{
  struct code_var *c = (struct code_var *) code;
  return get(f, c->local);
}

static value run_var_hidden(struct code *code, value *f)
{
  struct code_var *c = (struct code_var *) code;
  void *v;
  if (hidden(f, c->n_hiding, c->hiding, c->name, &v))
    return used(located((value) v, c->loc));
  return get(f, c->local);
}

static struct code *compile_var(struct node *e, struct scope *sc, int tail)
{
  struct code_var *c = NEW(struct code_var);
  c->name = e->var.name;
  c->path = e->var.path;
  c->loc = e->var.loc;
  c->env = env_getter(sc);
  if (c->path != NULL) {
    c->base.run = run_var_path;
    return &c->base;
  }
  struct pointers opens = {0};
  struct scope *binding = resolve(sc, c->name, &opens);
  if (binding == NULL) {
    c->base.run = run_var_global;
    return &c->base;
  }
  c->local = getter(sc->frame, binding->frame, binding->slot);
  if (opens.length == 0) {
    c->base.run = run_var_local;
    return &c->base;
  }
  c->n_hiding = opens.length;
  c->hiding = hiding_getters(sc, &opens);
  c->base.run = run_var_hidden;
  return &c->base;
}

/* The OCaml value of a constant of the syntax tree, made once (it is
   physically the same each time, as in OCaml). */
static value constant_value(struct node *e)
{
  struct shared *s = &e->const_.shared;
  if (s->state != SHARED_VALUE) {
    struct constant k = e->const_.value;
    value v = Val_unit;
    switch (k.kind) {
    case CONST_INT: v = Val_long(k.i); break;
    case CONST_FLOAT: v = caml_copy_double(k.f); break;
    case CONST_STRING: v = ocaml_bytes(k.s.data, k.s.length); break;
    case CONST_INT32: v = caml_copy_int32(k.i); break;
    case CONST_INT64: v = caml_copy_int64(k.i); break;
    case CONST_NATIVEINT: v = caml_copy_nativeint(k.i); break;
    }
    s->state = SHARED_VALUE;
    s->value = v;
  }
  return s->value;
}

struct code_const {
  struct code base;
  value value;
};

static value run_const(struct code *code, value *f)
{
  return ((struct code_const *) code)->value;
}

static struct code *constant_code(value v)
{
  struct code_const *c = NEW(struct code_const);
  c->base.run = run_const;
  c->value = v;
  return &c->base;
}

static struct code *compile_const(struct node *e, struct scope *sc, int tail)
{
  return constant_code(constant_value(e));
}

/* -- Constructors, tuples, records ------------------------------------------- */

static int shared_is(struct shared *s, value v)
{
  return s->state == SHARED_VALUE && s->value == v;
}

/* Is the expression e, whose value is v, a constant? As ocamlc compiles
   them (Translcore), constructors (but extension constructors), tuples,
   polymorphic variants and immutable records whose arguments are
   constants are constants: the same block each time they are evaluated
   (this matters for Marshal, which shares physically equal values). The
   nodes of such expressions keep their value (`shared`). */
static int is_static(struct node *e, value v)
{
  switch (e->kind) {
  case NK_Const: return 1;
  case NK_Construct:
    return (e->construct.arg == NULL && Is_long(v))
      || shared_is(&e->construct.shared, v);
  case NK_Variant:
    return (e->variant.arg == NULL && Is_long(v))
      || shared_is(&e->variant.shared, v);
  case NK_Tuple: return shared_is(&e->tuple.shared, v);
  case NK_Record: return shared_is(&e->record.shared, v);
  default: return 0;
  }
}

/* Is the record expression e (without base), whose value is `v`, of type
   `record`, a constant (see is_static)? */
static int static_record(struct node *e, struct record_type *record, value v)
{
  if (e->record.base != NULL || record->unboxed || record->offset) return 0;
  for (int i = 0; i < record->n; i++)
    if (record->mutable_[i]) return 0;
  for (int i = 0; i < e->record.n_fields; i++) {
    struct named_node *f = &e->record.fields[i];
    if (!is_static(f->node, get_field(v, field_index(record, f->name))))
      return 0;
  }
  return 1;
}

/* Remember whether an expression is a constant, once evaluated. */
static void set_shared(struct shared *s, int is_constant, value v)
{
  s->state = is_constant ? SHARED_VALUE : SHARED_NOT;
  s->value = v;
}

/* For an expression whose expected type may be known (an argument of a
   constructor, a field of a record): its code, and whether it takes that
   type (typed). A constructor there has that type (type-directed
   disambiguation). */
static struct code *hinted(struct node *e, struct scope *sc, int *typed)
{
  *typed = e->kind == NK_Construct && e->construct.annot == NULL;
  return compile(e, sc, 0);
}

/* `{ f1 = e1; ... }` or `{ base with f1 = e1; ... }`: builds the record,
   given the record type and the tag of the block (see build_record). */
struct field_code {
  const char *name;
  struct code *code;
  int typed;
};

/* For a record type, the fields in the order of evaluation: their
   indices in the block, and in `fields`. */
struct record_order {
  struct record_type *record;
  int *indices, *which;
  struct record_order *next;
};

struct record_builder {
  int n;
  struct field_code *fields;
  struct code *base;
  struct record_order *orders;
};

static struct record_builder *record_builder(struct node *e, struct scope *sc)
{
  struct record_builder *b = NEW(struct record_builder);
  b->n = e->record.n_fields;
  b->fields = xmalloc(b->n * sizeof *b->fields);
  for (int i = 0; i < b->n; i++) {
    b->fields[i].name = e->record.fields[i].name;
    b->fields[i].code = hinted(e->record.fields[i].node, sc,
                               &b->fields[i].typed);
  }
  if (e->record.base != NULL) b->base = compile(e->record.base, sc, 0);
  return b;
}

static value field_value(struct field_code *fc, value *f,
                         struct record_type *record)
{
  if (fc->typed)
    return run_with_type(fc->code, f, field_type(record, fc->name));
  return RUN(fc->code, f);
}

/* As in ocamlc, the base is evaluated first (unless given: `base`, else
   0), then the fields in reverse order of the type definition (whatever
   their order in the source). */
static value build_record(struct record_builder *b, value *f,
                          struct record_type *record, tag_t tag, value base)
{
  if (b->base != NULL && base == 0) base = RUN(b->base, f);
  if (record->unboxed)          /* a single field: the record is its value */
    return field_value(&b->fields[0], f, record);
  struct record_order *order;
  for (order = b->orders; order != NULL; order = order->next)
    if (order->record == record) break;
  if (order == NULL) {
    order = NEW(struct record_order);
    order->record = record;
    order->indices = xmalloc(b->n * sizeof(int));
    order->which = xmalloc(b->n * sizeof(int));
    for (int i = 0; i < b->n; i++) {
      order->indices[i] = field_index(record, b->fields[i].name);
      order->which[i] = i;
    }
    /* by decreasing index (insertion sort) */
    for (int i = 1; i < b->n; i++)
      for (int j = i; j > 0 && order->indices[j] > order->indices[j - 1]; j--) {
        int t = order->indices[j];
        order->indices[j] = order->indices[j - 1];
        order->indices[j - 1] = t;
        t = order->which[j];
        order->which[j] = order->which[j - 1];
        order->which[j - 1] = t;
      }
    order->next = b->orders;
    b->orders = order;
  }
  int size;
  if (b->base == NULL) {
    if (b->n != record->n) fatal("some record fields are undefined");
    size = record_size(record);
  } else {
    size = block_size(base);
  }
  value values[size];
  for (int i = 0; i < size; i++)
    values[i] = b->base == NULL ? Val_unit : get_field(base, i);
  for (int k = 0; k < b->n; k++)
    values[order->indices[k]] =
      field_value(&b->fields[order->which[k]], f, record);
  if (record->float_ && tag == 0) tag = Double_array_tag;
  value block = make_block(tag, size, values);
  set_record_type(block, record);
  return block;
}

/* For a constructor with an argument: builds its value, once the
   constructor is resolved (each part of the argument is compiled once:
   that code is built from the code of the components of a tuple or
   record). */
struct construct_builder {
  struct node *expr;
  struct record_builder *record;        /* the argument is a record */
  int n_items;                          /* or a tuple */
  struct code **items;
  int *items_typed;
  struct code *whole;                   /* the argument */
  int whole_typed;
};

static struct code *compile_tuple_codes(struct node *e, struct code **codes);
static struct code *compile_record_with(struct node *e, struct scope *sc,
                                        struct record_builder *b);

static struct construct_builder *construct_builder(struct node *e,
                                                   struct scope *sc)
{
  struct construct_builder *b = NEW(struct construct_builder);
  struct node *arg = e->construct.arg;
  b->expr = e;
  if (arg->kind == NK_Record) {
    b->record = record_builder(arg, sc);
    b->whole = compile_record_with(arg, sc, b->record);
  } else if (arg->kind == NK_Tuple) {
    b->n_items = arg->tuple.items.length;
    b->items = xmalloc(b->n_items * sizeof *b->items);
    b->items_typed = xmalloc(b->n_items * sizeof *b->items_typed);
    for (int i = 0; i < b->n_items; i++)
      b->items[i] = hinted(arg->tuple.items.items[i], sc, &b->items_typed[i]);
    b->whole = compile_tuple_codes(arg, b->items);
  } else {
    b->whole = hinted(arg, sc, &b->whole_typed);
  }
  return b;
}

/* (c is not unboxed without a record: see run_construct) */
static value build_construct(struct construct_builder *b,
                             struct constructor *c, value *f)
{
  if (c->arity == 0)
    fatal_at(b->expr->construct.where, "constructor %s applied to an "
             "argument (wrong constructor of that name?)", c->name);
  if (c->record != NULL) {
    if (b->record == NULL) fatal("constructor %s expects a record", c->name);
    value block = build_record(b->record, f, c->record, c->tag, 0);
    if (c->slot != 0) Field(block, 0) = c->slot;
    return block;
  }
  int offset = c->slot != 0 ? 1 : 0;
  value args[offset + c->arity];
  if (c->arity == 1) {
    args[offset] = b->whole_typed
      ? run_with_type(b->whole, f, argument_type(c, 0)) : RUN(b->whole, f);
  } else if (b->items == NULL || b->n_items != c->arity) {
    fatal("constructor %s expects %d arguments", c->name, c->arity);
  } else {
    for (int i = c->arity - 1; i >= 0; i--)
      args[offset + i] = b->items_typed[i]
        ? run_with_type(b->items[i], f, argument_type(c, i))
        : RUN(b->items[i], f);
  }
  if (c->slot != 0) {
    args[0] = c->slot;
    return make_block(0, 1 + c->arity, args);
  }
  return make_block(c->tag, c->arity, args);
}

/* A constructor (applied or not). It takes the type of the expected value,
   if known from the context: see hinted. */
struct code_construct {
  struct code base;
  struct node *expr;
  struct getter env;
  struct construct_builder *build;
  struct code *arg;
};

/* A constructor without argument. */
static value construct_constant(struct constructor *c, struct node *e)
{
  if (c->arity != 0)
    fatal_at(e->construct.where, "constructor %s used without its argument "
             "(wrong constructor of that name?)", c->name);
  value v = c->slot == 0 ? Val_long(c->tag) : c->slot;
  if (e->construct.shared.state == SHARED_UNKNOWN)
    set_shared(&e->construct.shared, c->slot == 0, v);
  return v;
}

static value run_construct_typed(struct code *code, value *f,
                                 struct type_info *t)
{
  struct code_construct *c = (struct code_construct *) code;
  struct node *e = c->expr;
  struct node *arg = e->construct.arg;
  struct env *env = get_env(f, c->env);
  struct hint *hint = t == NULL ? NULL : &t->as_hint;
  if (e->construct.annot != NULL) hint = annotation_hint(e->construct.annot, env);
  struct constructor *x = node_constructor(e, arg, hint, env,
                                           e->construct.where);
  if (arg == NULL) return construct_constant(x, e);
  if (x->unboxed && x->record == NULL)
    return RUN(c->arg, f);              /* the value is the argument */
  struct shared *shared = &e->construct.shared;
  if (shared->state == SHARED_VALUE) return shared->value;
  value v = build_construct(c->build, x, f);
  if (shared->state == SHARED_UNKNOWN) {
    int is_constant = x->slot == 0 && !x->unboxed;
    if (is_constant) {
      if (x->record != NULL) {
        is_constant = static_record(arg, x->record, v);
      } else if (x->arity == 1) {
        is_constant = is_static(arg, Field(v, 0));
      } else {
        for (int i = 0; i < x->arity && is_constant; i++)
          is_constant = is_static(arg->tuple.items.items[i], Field(v, i));
      }
    }
    set_shared(shared, is_constant, v);
  }
  return v;
}

static value run_construct(struct code *code, value *f)
{
  return run_construct_typed(code, f, NULL);
}

/* The code of e, compiled when first used (for code that is seldom needed:
   compiling it each time would make compilation exponential in the nesting
   of constructors). As compilation allocates slots in the frame, which
   must be done before the frame is created, this is only for code that
   binds no variable. */
struct code_deferred {
  struct code base;
  struct node *e;
  struct scope *sc;
  int tail;
  struct code *compiled;
};

static value run_deferred_typed(struct code *code, value *f,
                                struct type_info *t)
{
  struct code_deferred *c = (struct code_deferred *) code;
  if (c->compiled == NULL) c->compiled = compile(c->e, c->sc, c->tail);
  return run_with_type(c->compiled, f, t);
}

static value run_deferred(struct code *code, value *f)
{
  return run_deferred_typed(code, f, NULL);
}

static struct code *deferred(struct node *e, struct scope *sc, int tail)
{
  if (binds_variables(e)) return compile(e, sc, tail);
  struct code_deferred *c = NEW(struct code_deferred);
  c->base.run = run_deferred;
  c->base.typed = run_deferred_typed;
  c->e = e;
  c->sc = sc;
  c->tail = tail;
  return &c->base;
}

static struct code *compile_construct(struct node *e, struct scope *sc,
                                      int tail)
{
  struct code_construct *c = NEW(struct code_construct);
  c->base.run = run_construct;
  c->base.typed = run_construct_typed;
  c->expr = e;
  c->env = env_getter(sc);
  if (e->construct.arg != NULL) {
    c->build = construct_builder(e, sc);
    /* for an unboxed constructor (rare): its argument is in tail
       position */
    c->arg = tail ? deferred(e->construct.arg, sc, tail) : c->build->whole;
  }
  return &c->base;
}

struct code_tuple {
  struct code base;
  struct node *expr;
  int n;
  struct code **codes;
};

static value run_tuple(struct code *code, value *f)
{
  struct code_tuple *c = (struct code_tuple *) code;
  struct shared *shared = &c->expr->tuple.shared;
  if (shared->state == SHARED_VALUE) return shared->value;
  value values[c->n];
  for (int i = c->n - 1; i >= 0; i--) values[i] = RUN(c->codes[i], f);
  value block = make_block(0, c->n, values);
  if (shared->state == SHARED_UNKNOWN) {
    int is_constant = 1;
    for (int i = 0; i < c->n && is_constant; i++)
      is_constant = is_static(c->expr->tuple.items.items[i], values[i]);
    set_shared(shared, is_constant, block);
  }
  return block;
}

/* (`codes`: those of the components, already compiled.) */
static struct code *compile_tuple_codes(struct node *e, struct code **codes)
{
  struct code_tuple *c = NEW(struct code_tuple);
  c->base.run = run_tuple;
  c->expr = e;
  c->n = e->tuple.items.length;
  c->codes = codes;
  return &c->base;
}

static struct code *compile_tuple(struct node *e, struct scope *sc, int tail)
{
  int n = e->tuple.items.length;
  struct code **codes = xmalloc(n * sizeof *codes);
  for (int i = 0; i < n; i++) codes[i] = compile(e->tuple.items.items[i], sc, 0);
  return compile_tuple_codes(e, codes);
}

struct code_record {
  struct code base;
  struct node *expr;
  struct record_builder *build;
  int n;
  const char **names;
  struct getter env;
};

static value run_record(struct code *code, value *f)
{
  struct code_record *c = (struct code_record *) code;
  struct shared *shared = &c->expr->record.shared;
  if (shared->state == SHARED_VALUE) return shared->value;
  struct env *e = get_env(f, c->env);
  struct record_type *record = record_type(e, c->names, c->n, 1, -1);
  value v = build_record(c->build, f, record, 0, 0);
  if (shared->state == SHARED_UNKNOWN)
    set_shared(shared, static_record(c->expr, record, v), v);
  return v;
}

/* { base with ... }: the base is evaluated first; its record type is that
   of the result */
static value run_record_with_base(struct code *code, value *f)
{
  struct code_record *c = (struct code_record *) code;
  value b = RUN(c->build->base, f);
  struct env *e = get_env(f, c->env);
  struct record_type *record = is_block(b) ? record_type_of(b) : NULL;
  for (int i = 0; i < c->n && record != NULL; i++)
    if (!has_field(record, short_name(c->names[i]))) record = NULL;
  if (record == NULL)
    record = record_type(e, c->names, c->n, 0, is_block(b) ? block_size(b) : -1);
  return build_record(c->build, f, record, 0, b);
}

/* (`b`: its record_builder, already made.) */
static struct code *compile_record_with(struct node *e, struct scope *sc,
                                        struct record_builder *b)
{
  struct code_record *c = NEW(struct code_record);
  c->expr = e;
  c->build = b;
  c->n = e->record.n_fields;
  c->names = xmalloc(c->n * sizeof *c->names);
  for (int i = 0; i < c->n; i++) c->names[i] = e->record.fields[i].name;
  c->env = env_getter(sc);
  c->base.run = e->record.base == NULL ? run_record : run_record_with_base;
  return &c->base;
}

static struct code *compile_record(struct node *e, struct scope *sc, int tail)
{
  return compile_record_with(e, sc, record_builder(e, sc));
}

struct code_variant {
  struct code base;
  struct node *expr;
  value hash;
  struct code *arg;
};

static value run_variant(struct code *code, value *f)
{
  struct code_variant *c = (struct code_variant *) code;
  struct shared *shared = &c->expr->variant.shared;
  if (shared->state == SHARED_VALUE) return shared->value;
  value fields[2] = { c->hash, RUN(c->arg, f) };
  value block = make_block(0, 2, fields);
  if (shared->state == SHARED_UNKNOWN)
    set_shared(shared, is_static(c->expr->variant.arg, fields[1]), block);
  return block;
}

static struct code *compile_variant(struct node *e, struct scope *sc, int tail)
{
  value h = caml_hash_variant(e->variant.tag);
  if (e->variant.arg == NULL) return constant_code(h);
  struct code_variant *c = NEW(struct code_variant);
  c->base.run = run_variant;
  c->expr = e;
  c->hash = h;
  c->arg = compile(e->variant.arg, sc, 0);
  return &c->base;
}

/* `x.f` where x is a parameter `(x : M.t)`: f is a field of M.t (as the
   type checker would pick, e.g. for a record read from a .cmi, which does
   not remember its type): `annot`, and the position of the field
   (`annotated_position`) in the environment last looked up. */
struct code_field {
  struct code base;
  struct code *record;
  const char *name, *short_;
  struct loc where;
  struct getter env;
  struct strings *annot;
  struct env *annotated_env;
  int annotated_position;
};

static int annotated_position(struct code_field *c, struct env *e)
{
  if (c->annotated_env != e) {
    int position = -1;
    void *t;
    if (env_find_in(e, TYPE, join_path(c->annot), &t) && t != NULL) {
      struct type_info *info = resolve_type(t);
      void *p;
      if (info->record != NULL
          && table_get(info->record->positions, c->short_, &p))
        position = (long) p;
    }
    c->annotated_env = e;
    c->annotated_position = position;
  }
  return c->annotated_position;
}

static value run_field(struct code *code, value *f)
{
  struct code_field *c = (struct code_field *) code;
  value r = RUN(c->record, f);
  long size = is_block(r) ? (long) block_size(r) : -1;
  if (size >= 0) {
    struct record_type *rtype = record_type_of(r);
    void *p;
    if (rtype != NULL && table_get(rtype->positions, c->short_, &p))
      return get_field(r, (long) p);
    if (c->annot != NULL) {
      int position = annotated_position(c, get_env(f, c->env));
      if (position >= 0 && position < size) return get_field(r, position);
    }
  }
  struct field *fld = field(get_env(f, c->env), c->name, size);
  if (fld->record->unboxed) return r;
  if (fld->index >= size)
    fatal_at(c->where, "field %s: no record type with this field has %ld "
             "fields", c->name, size);
  return get_field(r, fld->index);
}

static struct code *compile_field(struct node *e, struct scope *sc, int tail)
{
  struct code_field *c = NEW(struct code_field);
  c->base.run = run_field;
  c->record = compile(e->field.expr, sc, 0);
  c->name = e->field.name;
  c->short_ = short_name(c->name);
  c->where = e->field.where;
  c->env = env_getter(sc);
  struct node *x = e->field.expr;
  if (x->kind == NK_Var && x->var.path == NULL
      && strchr(c->name, '.') == NULL) {
    struct pointers opens = {0};
    struct scope *binding = resolve(sc, x->var.name, &opens);
    if (binding != NULL && opens.length == 0) c->annot = binding->annot;
  }
  return &c->base;
}

struct code_set_field {
  struct code base;
  struct code *record, *value;
  const char *name;
  struct getter env;
};

static value run_set_field(struct code *code, value *f)
{
  struct code_set_field *c = (struct code_set_field *) code;
  value v = RUN(c->value, f);
  value r = RUN(c->record, f);
  struct record_type *rtype = record_type_of(r);
  void *p;
  if (rtype != NULL && table_get(rtype->positions, short_name(c->name), &p))
    set_field(r, (long) p, v);
  else
    set_field(r, field(get_env(f, c->env), c->name, block_size(r))->index, v);
  return Val_unit;
}

static struct code *compile_set_field(struct node *e, struct scope *sc,
                                      int tail)
{
  struct code_set_field *c = NEW(struct code_set_field);
  c->base.run = run_set_field;
  c->record = compile(e->set_field.expr, sc, 0);
  c->value = compile(e->set_field.value, sc, 0);
  c->name = e->set_field.name;
  c->env = env_getter(sc);
  return &c->base;
}

/* Several codes, evaluated in turn: an array, an object. */
struct code_items {
  struct code base;
  int n;
  struct code **codes;
};

static struct code_items *compile_items(struct list *items, struct scope *sc)
{
  struct code_items *c = NEW(struct code_items);
  c->n = items->length;
  c->codes = xmalloc(c->n * sizeof *c->codes);
  for (int i = 0; i < c->n; i++) c->codes[i] = compile(items->items[i], sc, 0);
  return c;
}

static value run_array(struct code *code, value *f)
{
  struct code_items *c = (struct code_items *) code;
  value values[c->n > 0 ? c->n : 1];
  for (int i = c->n - 1; i >= 0; i--) values[i] = RUN(c->codes[i], f);
  return make_array(c->n, values);
}

static struct code *compile_array(struct node *e, struct scope *sc, int tail)
{
  struct code_items *c = compile_items(&e->array.items, sc);
  c->base.run = run_array;
  return &c->base;
}

/* As built by CamlinternalOO: [methods; id; variables...] (there are no
   methods) */
static value run_object(struct code *code, value *f)
{
  struct code_items *c = (struct code_items *) code;
  value values[c->n + 2];
  for (int i = 0; i < c->n; i++) values[i + 2] = RUN(c->codes[i], f);
  values[0] = Val_long(0);
  values[1] = caml_fresh_oo_id(Val_unit);
  return make_block(Object_tag, c->n + 2, values);
}

static struct code *compile_object(struct node *e, struct scope *sc, int tail)
{
  struct code_items *c = compile_items(&e->object.vals, sc);
  c->base.run = run_object;
  return &c->base;
}

struct code_named {
  struct code base;
  const char *name;
  struct getter env;
  struct code *expr;
};

static value run_extension_constructor(struct code *code, value *f)
{
  struct code_named *c = (struct code_named *) code;
  struct loc none = {0};
  return constructor(get_env(f, c->env), c->name, NULL, ARITY_UNKNOWN,
                     none)->slot;
}

static struct code *compile_extension_constructor(struct node *e,
                                                  struct scope *sc, int tail)
{
  struct code_named *c = NEW(struct code_named);
  c->base.run = run_extension_constructor;
  c->name = e->extension_constructor.name;
  c->env = env_getter(sc);
  return &c->base;
}

static value run_atomic_loc(struct code *code, value *f)
{
  struct code_named *c = (struct code_named *) code;
  value fields[2];
  fields[0] = RUN(c->expr, f);
  fields[1] = Val_long(field(get_env(f, c->env), c->name, -1)->index);
  return make_block(0, 2, fields);
}

static struct code *compile_atomic_loc(struct node *e, struct scope *sc,
                                       int tail)
{
  struct code_named *c = NEW(struct code_named);
  c->base.run = run_atomic_loc;
  c->name = e->atomic_loc.field;
  c->env = env_getter(sc);
  c->expr = compile(e->atomic_loc.expr, sc, 0);
  return &c->base;
}

/* -- Control ----------------------------------------------------------------- */

struct code_if {
  struct code base;
  struct code *cond, *then_, *else_;
};

static value run_if(struct code *code, value *f)
{
  struct code_if *c = (struct code_if *) code;
  if (RUN(c->cond, f) != Val_false) return RUN(c->then_, f);
  return c->else_ == NULL ? Val_unit : RUN(c->else_, f);
}

static struct code *compile_if(struct node *e, struct scope *sc, int tail)
{
  struct code_if *c = NEW(struct code_if);
  c->base.run = run_if;
  c->cond = compile(e->if_.cond, sc, 0);
  c->then_ = compile(e->if_.then_, sc, tail);
  if (e->if_.else_ != NULL) c->else_ = compile(e->if_.else_, sc, tail);
  return &c->base;
}

struct code_sequence {
  struct code base;
  struct code *first, *second;
};

static value run_sequence(struct code *code, value *f)
{
  struct code_sequence *c = (struct code_sequence *) code;
  RUN(c->first, f);
  return RUN(c->second, f);
}

static struct code *compile_sequence(struct node *e, struct scope *sc,
                                     int tail)
{
  struct code_sequence *c = NEW(struct code_sequence);
  c->base.run = run_sequence;
  c->first = compile(e->sequence.first, sc, 0);
  c->second = compile(e->sequence.second, sc, tail);
  return &c->base;
}

/* A loop: its condition or bounds, and its body. (The closures made in
   the body capture the values of the variables of their iteration.) */
struct code_loop {
  struct code base;
  struct code *cond;                    /* while */
  struct code *start, *stop;            /* for */
  int upward;
  struct code *body;
  int slot;                             /* of the loop variable */
};

static void loop_body(struct code_loop *c, struct node *body,
                      struct scope *sc, const char *var)
{
  c->slot = -1;
  if (var != NULL) {
    c->slot = alloc_slot(sc->frame);
    sc = bind(sc, var, c->slot, NULL);
  }
  c->body = compile(body, sc, 0);
}

static value run_while(struct code *code, value *f)
{
  struct code_loop *c = (struct code_loop *) code;
  while (RUN(c->cond, f) != Val_false)
    RUN(c->body, f);
  return Val_unit;
}

static struct code *compile_while(struct node *e, struct scope *sc, int tail)
{
  struct code_loop *c = NEW(struct code_loop);
  c->base.run = run_while;
  c->cond = compile(e->while_.cond, sc, 0);
  loop_body(c, e->while_.body, sc, NULL);
  return &c->base;
}

static value run_for(struct code *code, value *f)
{
  struct code_loop *c = (struct code_loop *) code;
  /* the bounds are evaluated left to right (as in ocamlc) */
  intnat start = Long_val(RUN(c->start, f));
  intnat stop = Long_val(RUN(c->stop, f));
  for (intnat i = start; c->upward ? i <= stop : i >= stop;
       c->upward ? i++ : i--) {
    if (c->slot >= 0) f[c->slot] = Val_long(i);
    RUN(c->body, f);
  }
  return Val_unit;
}

static struct code *compile_for(struct node *e, struct scope *sc, int tail)
{
  struct code_loop *c = NEW(struct code_loop);
  c->base.run = run_for;
  c->start = compile(e->for_.start, sc, 0);
  c->stop = compile(e->for_.stop, sc, 0);
  c->upward = e->for_.upward;
  loop_body(c, e->for_.body, sc, e->for_.var);
  return &c->base;
}

struct code_assert {
  struct code base;
  struct code *cond;
  struct loc loc;
};

/* (`assert false` always raises, even with -noassert) */
static value run_assert(struct code *code, value *f)
{
  struct code_assert *c = (struct code_assert *) code;
  if (RUN(c->cond, f) == Val_false) raise_location(EXN_ASSERT_FAILURE, c->loc);
  return Val_unit;
}

static struct code *compile_assert(struct node *e, struct scope *sc, int tail)
{
  struct code_assert *c = NEW(struct code_assert);
  c->base.run = run_assert;
  c->cond = compile(e->assert_.cond, sc, 0);
  c->loc = e->assert_.keyword_loc;
  return &c->base;
}

/* `lazy e`. As in the compiler (Translcore, Typeopt.classify_lazy_argument),
   no thunk is created when `e` needs no computation: constants and
   functions are their own lazy value, and identifiers too, unless their
   value is a float or a lazy value (then they are wrapped in a Forward
   block). The compiler decides this last case from the type of the
   identifier, we do from its value. */
struct code_lazy {
  struct code base;
  struct code *var;
  struct funcode *fc;
};

static value forward(value v)
{
  return make_block(Forward_tag, 1, &v);
}

static value run_lazy_var(struct code *code, value *f)
{
  value v = RUN(((struct code_lazy *) code)->var, f);
  if (is_float(v) || (Is_block(v) && (Tag_val(v) == Lazy_tag
                                      || Tag_val(v) == Forward_tag
                                      || Tag_val(v) == Forcing_tag)))
    return forward(v);
  return v;
}

static value run_lazy(struct code *code, value *f)
{
  value thunk = closure(((struct code_lazy *) code)->fc, f);
  return make_block(Lazy_tag, 1, &thunk);
}

static struct code *compile_lazy(struct node *e, struct scope *sc, int tail)
{
  struct node *x = e->lazy.expr;
  if (x->kind == NK_Const) {
    value v = constant_value(x);
    return constant_code(is_float(v) ? forward(v) : v);
  }
  if (x->kind == NK_Fun || (x->kind == NK_Construct && x->construct.arg == NULL))
    return compile(x, sc, 0);
  struct code_lazy *c = NEW(struct code_lazy);
  if (x->kind == NK_Var) {
    c->base.run = run_lazy_var;
    c->var = compile(x, sc, 0);
    return &c->base;
  }
  /* fun () -> e */
  struct node *unit = new_node(NK_PConstruct);
  unit->pconstruct.name = "()";
  struct node *param = new_node(NK_Param);
  param->param.label = "";
  param->param.pat = unit;
  struct list *params = NEW(struct list);
  list_push(params, param);
  c->base.run = run_lazy;
  c->fc = new_funcode(params, x, sc);
  return &c->base;
}

/* -- Let, match, try --------------------------------------------------------- */

/* The bindings of a `let`, compiled: a code that binds the variables (its
   value is ()). */

/* `let rec`: the right-hand sides see the variables. For values other
   than functions (e.g. `let rec l = 1 :: l`), as in OCaml, a dummy block
   is bound first, then updated in place with the contents of the actual
   value. The closures of the functions are made next (they capture the
   dummies), then capture their values again, now that the closures of
   the others exist; and again at the end if a value was not a block
   (which cannot be updated in place, e.g. an integer). */
struct code_let_rec {
  struct code base;
  int n_functions;
  int *function_slots;
  struct funcode **functions;
  int n_others;
  int *other_slots;
  struct code **others;
};

/* The size of the dummy blocks of `let rec`: the value must not be larger
   (it is checked). Nothing looks at what is left after it, so the block is
   shrunk to the size of the value. */
#define DUMMY_SIZE 256

static value run_let_rec(struct code *code, value *f)
{
  struct code_let_rec *c = (struct code_let_rec *) code;
  for (int i = 0; i < c->n_others; i++)
    f[c->other_slots[i]] = caml_alloc(DUMMY_SIZE, 0);
  for (int i = 0; i < c->n_functions; i++)
    f[c->function_slots[i]] = closure(c->functions[i], f);
  for (int i = 0; i < c->n_functions; i++)
    capture_values(f[c->function_slots[i]], c->functions[i], f);
  int replaced = 0;
  for (int i = 0; i < c->n_others; i++) {
    value dummy = f[c->other_slots[i]];
    value v = RUN(c->others[i], f);
    if (Is_block(v)) {
      mlsize_t size = Wosize_val(v);
      if (size > DUMMY_SIZE) fatal("let rec: a value too large");
      for (mlsize_t k = 0; k < size; k++) Field(dummy, k) = Field(v, k);
      *Hp_val(dummy) = Make_header(size, Tag_val(v), 0);
    } else {
      f[c->other_slots[i]] = v;
      replaced = 1;
    }
  }
  if (replaced)
    for (int i = 0; i < c->n_functions; i++)
      capture_values(f[c->function_slots[i]], c->functions[i], f);
  return Val_unit;
}

/* `let x = e`. */
struct code_let_var {
  struct code base;
  int slot;
  struct code *value;
};

static value run_let_var(struct code *code, value *f)
{
  struct code_let_var *c = (struct code_let_var *) code;
  f[c->slot] = RUN(c->value, f);
  return Val_unit;
}

/* Other bindings: each value is matched with its pattern. */
struct pattern_binding {
  struct code *value;
  struct matcher *matcher;
  struct post *post;
  struct loc failure_loc;
};

struct code_let_patterns {
  struct code base;
  struct getter env;
  int n;
  struct pattern_binding *bindings;
};

/* (the values don't see the variables: they are compiled in the scope
   before them) */
static value run_let_patterns(struct code *code, value *f)
{
  struct code_let_patterns *c = (struct code_let_patterns *) code;
  struct env *e = get_env(f, c->env);
  for (int i = 0; i < c->n; i++) {
    struct pattern_binding *b = &c->bindings[i];
    if (!MATCH(b->matcher, RUN(b->value, f), f, e))
      raise_location(EXN_MATCH_FAILURE, b->failure_loc);
    if (b->post != NULL) run_post(b->post, f, e);
  }
  return Val_unit;
}

/* The bindings of a `let`: the code that binds the variables, and the
   scope where they are bound (in *inner). If a pattern does not match,
   Match_failure is raised with the location `loc` of the `let ... in`
   expression if it has a single binding, and the location of the pattern
   otherwise (as ocamlc does). */
static struct code *compile_bindings(int rec, struct list *bindings,
                                     struct scope *sc, struct loc *loc,
                                     struct scope **inner)
{
  struct frame_scope *frame = sc->frame;
  int n = bindings->length;
  if (rec) {
    struct code_let_rec *c = NEW(struct code_let_rec);
    c->base.run = run_let_rec;
    int slots[n];
    for (int i = 0; i < n; i++) {
      struct node *b = bindings->items[i];
      if (b->binding.pat->kind != NK_PVar)
        fatal("unsupported `let rec` pattern");
      slots[i] = alloc_slot(frame);
      sc = bind(sc, b->binding.pat->pvar.name, slots[i], NULL);
    }
    c->function_slots = xmalloc(n * sizeof(int));
    c->functions = xmalloc(n * sizeof *c->functions);
    c->other_slots = xmalloc(n * sizeof(int));
    c->others = xmalloc(n * sizeof *c->others);
    for (int i = 0; i < n; i++) {
      struct node *x = ((struct node *) bindings->items[i])->binding.expr;
      if (x->kind == NK_Fun) {
        c->function_slots[c->n_functions] = slots[i];
        c->functions[c->n_functions++] =
          new_funcode(&x->fun.params, x->fun.body, sc);
      }
    }
    for (int i = 0; i < n; i++) {
      struct node *x = ((struct node *) bindings->items[i])->binding.expr;
      if (x->kind != NK_Fun) {
        c->other_slots[c->n_others] = slots[i];
        c->others[c->n_others++] = compile(x, sc, 0);
      }
    }
    *inner = sc;
    return &c->base;
  }
  struct code *values[n];
  for (int i = 0; i < n; i++)
    values[i] = compile(((struct node *) bindings->items[i])->binding.expr,
                        sc, 0);
  struct node *first = bindings->items[0];
  if (n == 1 && first->binding.pat->kind == NK_PVar) {
    struct code_let_var *c = NEW(struct code_let_var);
    c->base.run = run_let_var;
    c->slot = alloc_slot(frame);
    c->value = values[0];
    *inner = bind(sc, first->binding.pat->pvar.name, c->slot, NULL);
    return &c->base;
  }
  struct code_let_patterns *c = NEW(struct code_let_patterns);
  c->base.run = run_let_patterns;
  c->env = env_getter(sc);
  c->n = n;
  c->bindings = xmalloc(n * sizeof *c->bindings);
  struct scope *s = sc;
  for (int i = 0; i < n; i++) {
    struct node *b = bindings->items[i];
    struct pattern_binding *pb = &c->bindings[i];
    pb->value = values[i];
    s = bind_pattern(b->binding.pat, s, &pb->matcher, &pb->post);
    pb->failure_loc = loc != NULL && n == 1 ? *loc
                                            : pattern_loc(b->binding.pat);
  }
  *inner = s;
  return &c->base;
}

struct code_let {
  struct code base;
  struct code *bind, *body;
};

static value run_let(struct code *code, value *f)
{
  struct code_let *c = (struct code_let *) code;
  RUN(c->bind, f);
  return RUN(c->body, f);
}

static struct code *compile_let(struct node *e, struct scope *sc, int tail)
{
  struct code_let *c = NEW(struct code_let);
  c->base.run = run_let;
  struct scope *inner;
  c->bind = compile_bindings(e->let.rec, &e->let.bindings, sc, &e->let.loc,
                             &inner);
  c->body = compile(e->let.body, inner, tail);
  return &c->base;
}

/* The cases of a match: `select` evaluates the first case whose pattern
   matches (and whose guard is true), or returns NO_MATCH. */
struct compiled_case {
  struct matcher *matcher;
  struct post *post;
  struct code *guard;                   /* or NULL */
  struct code *body;
};

struct cases {
  struct getter env;
  int n;
  struct compiled_case *cases;
};

static struct cases *compile_cases(struct list *cases, struct scope *sc,
                                   int tail)
{
  struct cases *cs = NEW(struct cases);
  cs->env = env_getter(sc);
  cs->n = cases->length;
  cs->cases = xmalloc(cs->n * sizeof *cs->cases);
  for (int i = 0; i < cs->n; i++) {
    struct node *c = cases->items[i];
    struct compiled_case *cc = &cs->cases[i];
    struct scope *inner = bind_pattern(c->case_.pat, sc, &cc->matcher,
                                       &cc->post);
    if (c->case_.guard != NULL) cc->guard = compile(c->case_.guard, inner, 0);
    cc->body = compile(c->case_.body, inner, tail);
  }
  return cs;
}

static value select_case(struct cases *cs, value v, value *f)
{
  struct env *e = get_env(f, cs->env);
  for (int i = 0; i < cs->n; i++) {
    struct compiled_case *cc = &cs->cases[i];
    if (MATCH(cc->matcher, v, f, e)) {
      if (cc->post != NULL) run_post(cc->post, f, e);
      if (cc->guard == NULL || RUN(cc->guard, f) != Val_false)
        return RUN(cc->body, f);
    }
  }
  return NO_MATCH;
}

struct code_match {
  struct code base;
  struct code *scrutinee;
  int n_items;                          /* match (e1, ..., en) */
  struct code **items;
  struct cases *cases, *exn_cases;
  struct loc loc;
};

static value run_match(struct code *code, value *f)
{
  struct code_match *c = (struct code_match *) code;
  value result = select_case(c->cases, RUN(c->scrutinee, f), f);
  if (result == NO_MATCH) raise_location(EXN_MATCH_FAILURE, c->loc);
  return result;
}

/* match (e1, ..., en) with ...: ocamlc evaluates the components left to
   right (Matching.for_multiple_match; with exception cases, right to
   left, as tuples) */
static value run_match_tuple(struct code *code, value *f)
{
  struct code_match *c = (struct code_match *) code;
  value values[c->n_items];
  for (int i = 0; i < c->n_items; i++) values[i] = RUN(c->items[i], f);
  value result = select_case(c->cases, make_block(0, c->n_items, values), f);
  if (result == NO_MATCH) raise_location(EXN_MATCH_FAILURE, c->loc);
  return result;
}

/* match ... with exception p -> ...: only exceptions raised by the
   scrutinee are caught. */
static value run_match_exn(struct code *code, value *f)
{
  struct code_match *c = (struct code_match *) code;
  struct handler h;
  value v;
  if (TRY(h)) {
    v = RUN(c->scrutinee, f);
    end_try(&h);
  } else {
    end_try(&h);
    value exn = h.exn;
    value result = select_case(c->exn_cases, exn, f);
    if (result == NO_MATCH) raise_exception(exn);
    return result;
  }
  value result = select_case(c->cases, v, f);
  if (result == NO_MATCH) raise_location(EXN_MATCH_FAILURE, c->loc);
  return result;
}

static struct code *compile_match(struct node *e, struct scope *sc, int tail)
{
  struct code_match *c = NEW(struct code_match);
  struct node *scrutinee = e->match.scrutinee;
  c->cases = compile_cases(&e->match.cases, sc, tail);
  c->loc = e->match.loc;
  if (e->match.exn_cases != NULL) {
    c->base.run = run_match_exn;
    c->scrutinee = compile(scrutinee, sc, 0);
    c->exn_cases = compile_cases(e->match.exn_cases, sc, tail);
  } else if (scrutinee->kind == NK_Tuple) {
    c->base.run = run_match_tuple;
    c->n_items = scrutinee->tuple.items.length;
    c->items = xmalloc(c->n_items * sizeof *c->items);
    for (int i = 0; i < c->n_items; i++)
      c->items[i] = compile(scrutinee->tuple.items.items[i], sc, 0);
  } else {
    c->base.run = run_match;
    c->scrutinee = compile(scrutinee, sc, 0);
  }
  return &c->base;
}

struct code_try {
  struct code base;
  struct code *body;
  struct cases *cases;
};

static value run_try(struct code *code, value *f)
{
  struct code_try *c = (struct code_try *) code;
  struct handler h;
  if (TRY(h)) {
    value v = RUN(c->body, f);
    end_try(&h);
    return v;
  }
  end_try(&h);
  value exn = h.exn;
  value result = select_case(c->cases, exn, f);
  if (result == NO_MATCH) raise_exception(exn);
  return result;
}

static struct code *compile_try(struct node *e, struct scope *sc, int tail)
{
  struct code_try *c = NEW(struct code_try);
  c->base.run = run_try;
  c->body = compile(e->try_.body, sc, 0);
  c->cases = compile_cases(&e->try_.cases, sc, tail);
  return &c->base;
}

/* -- Modules in expressions -------------------------------------------------- */

struct code_module {
  struct code base;
  struct node *mexpr;
  const char *key;
  struct module_env *menv;
  struct getter env;
  int slot;
  struct node *decl;
  struct code *body;
};

/* Exceptions in a `let module` are not qualified by a path. */
static value run_let_module(struct code *code, value *f)
{
  struct code_module *c = (struct code_module *) code;
  struct module *m = eval_module_expr(c->mexpr, make_module_env(c->menv, f),
                                      NULL);
  struct table *vars = new_table();
  table_set(vars, c->key, m);
  f[c->slot] = (value) new_env(vars, get_env(f, c->env));
  return RUN(c->body, f);
}

static struct code *compile_let_module(struct node *e, struct scope *sc,
                                       int tail)
{
  struct code_module *c = NEW(struct code_module);
  c->base.run = run_let_module;
  c->mexpr = e->let_module.mexpr;
  c->key = concat(MODULE, e->let_module.name);
  c->menv = module_env(sc, c->mexpr);
  c->env = env_getter(sc);
  c->slot = alloc_slot(sc->frame);
  c->body = compile(e->let_module.body, with_env(sc, c->slot, 0), tail);
  return &c->base;
}

static value run_pack(struct code *code, value *f)
{
  struct code_module *c = (struct code_module *) code;
  return module_value(eval_module_expr(c->mexpr,
                                       make_module_env(c->menv, f), NULL));
}

static struct code *compile_pack(struct node *e, struct scope *sc, int tail)
{
  struct code_module *c = NEW(struct code_module);
  c->base.run = run_pack;
  c->mexpr = e->pack.mexpr;
  c->menv = module_env(sc, c->mexpr);
  return &c->base;
}

static value run_let_open(struct code *code, value *f)
{
  struct code_module *c = (struct code_module *) code;
  struct module *m = eval_module_expr(c->mexpr, make_module_env(c->menv, f),
                                      NULL);
  f[c->slot] = (value) new_env(m->vars, get_env(f, c->env));
  return RUN(c->body, f);
}

static struct code *compile_let_open(struct node *e, struct scope *sc,
                                     int tail)
{
  struct code_module *c = NEW(struct code_module);
  c->base.run = run_let_open;
  c->mexpr = e->let_open.mexpr;
  c->menv = module_env(sc, c->mexpr);
  c->env = env_getter(sc);
  c->slot = alloc_slot(sc->frame);
  c->body = compile(e->let_open.body, with_env(sc, c->slot, 1), tail);
  return &c->base;
}

static value run_let_exception(struct code *code, value *f)
{
  struct code_module *c = (struct code_module *) code;
  struct list decls = {0};
  list_push(&decls, c->decl);
  f[c->slot] = (value) declare_extension_constructors(&decls,
                                                      get_env(f, c->env),
                                                      NULL);
  return RUN(c->body, f);
}

static struct code *compile_let_exception(struct node *e, struct scope *sc,
                                          int tail)
{
  struct code_module *c = NEW(struct code_module);
  c->base.run = run_let_exception;
  c->decl = e->let_exception.decl;
  c->env = env_getter(sc);
  c->slot = alloc_slot(sc->frame);
  c->body = compile(e->let_exception.body, with_env(sc, c->slot, 0), tail);
  return &c->base;
}

static struct code *compile(struct node *e, struct scope *sc, int tail)
{
  switch (e->kind) {
  case NK_Var: return compile_var(e, sc, tail);
  case NK_Apply: return compile_apply(e, sc, tail);
  case NK_Const: return compile_const(e, sc, tail);
  case NK_Construct: return compile_construct(e, sc, tail);
  case NK_Field: return compile_field(e, sc, tail);
  case NK_Let: return compile_let(e, sc, tail);
  case NK_Match: return compile_match(e, sc, tail);
  case NK_If: return compile_if(e, sc, tail);
  case NK_Sequence: return compile_sequence(e, sc, tail);
  case NK_Tuple: return compile_tuple(e, sc, tail);
  case NK_Fun: return compile_fun(e, sc, tail);
  case NK_Record: return compile_record(e, sc, tail);
  case NK_Variant: return compile_variant(e, sc, tail);
  case NK_SetField: return compile_set_field(e, sc, tail);
  case NK_Object: return compile_object(e, sc, tail);
  case NK_ExtensionConstructor:
    return compile_extension_constructor(e, sc, tail);
  case NK_AtomicLoc: return compile_atomic_loc(e, sc, tail);
  case NK_Array: return compile_array(e, sc, tail);
  case NK_While: return compile_while(e, sc, tail);
  case NK_For: return compile_for(e, sc, tail);
  case NK_Assert: return compile_assert(e, sc, tail);
  case NK_Lazy: return compile_lazy(e, sc, tail);
  case NK_Try: return compile_try(e, sc, tail);
  case NK_LetModule: return compile_let_module(e, sc, tail);
  case NK_Pack: return compile_pack(e, sc, tail);
  case NK_LetOpen: return compile_let_open(e, sc, tail);
  case NK_LetException: return compile_let_exception(e, sc, tail);
  default: fatal("cannot evaluate %s", node_kind_name[e->kind]);
  }
}

/* -- Entry points ------------------------------------------------------------ */

/* Expressions and `let` items of structures, compiled once (by node): the
   code, the size of its frame, and for a `let`, where its variables are:
   names[i] in slot slots[i]; and the slots of the environments of the
   modules it binds (see bind_pattern). */
struct compiled {
  struct code *code;
  int size;
  int n_names;
  const char **names;
  int *slots;
  int n_envs;
  int *env_slots;
};

static struct ptrmap *COMPILED;

static struct compiled *compiled(void *node)
{
  void *c;
  if (COMPILED == NULL) COMPILED = new_ptrmap();
  return ptrmap_get(COMPILED, node, &c) ? c : NULL;
}

/* (the frame of an expression at the level of a structure: slot 1 is the
   environment) */
static void toplevel_frame(value *f, int size, struct env *env)
{
  memset(f, 0, size * sizeof(value));
  f[1] = (value) env;
}

value eval_expr(struct node *expr, struct env *env)
{
  struct compiled *c = compiled(expr);
  if (c == NULL) {
    struct scope *sc = toplevel_scope();
    c = NEW(struct compiled);
    c->code = compile(expr, sc, 0);
    c->size = sc->frame->size;
    ptrmap_set(COMPILED, expr, c);
  }
  value frame[c->size];
  toplevel_frame(frame, c->size, env);
  return RUN(c->code, frame);
}

struct env *eval_let(int rec, struct list *bindings, struct env *env)
{
  struct compiled *c = compiled(bindings);
  if (c == NULL) {
    struct scope *sc = toplevel_scope(), *inner;
    c = NEW(struct compiled);
    c->code = compile_bindings(rec, bindings, sc, NULL, &inner);
    int n = 0;
    for (struct scope *s = inner; s != sc; s = s->next) n++;
    c->names = xmalloc(n * sizeof *c->names);
    c->slots = xmalloc(n * sizeof(int));
    c->env_slots = xmalloc(n * sizeof(int));
    for (struct scope *s = inner; s != sc; s = s->next) {
      if (s->kind == VAR) {
        c->names[c->n_names] = s->name;
        c->slots[c->n_names++] = s->slot;
      } else {
        c->env_slots[c->n_envs++] = s->slot;    /* modules: see bind_pattern */
      }
    }
    c->size = sc->frame->size;
    ptrmap_set(COMPILED, bindings, c);
  }
  value frame[c->size];
  toplevel_frame(frame, c->size, env);
  RUN(c->code, frame);
  struct table *vars = new_table();
  for (int i = 0; i < c->n_envs; i++)
    table_update(vars, ((struct env *) frame[c->env_slots[i]])->vars);
  for (int i = 0; i < c->n_names; i++)
    table_set(vars, c->names[i], (void *) frame[c->slots[i]]);
  return new_env(vars, env);
}

/* -- Format strings ---------------------------------------------------------- */

/* When the expected type of a string literal is a format type, the type
   checker turns it into a format value `Format (fmt, "...")`
   (CamlinternalFormatBasics), where `fmt` is computed by
   CamlinternalFormat.fmt_ebb_of_string. Without types, we do this when a
   string is matched against the constructor Format, which is how the
   functions using formats (Printf.fprintf, (^^), string_of_format...)
   take them apart. (Once per string.) */
static value string_to_format(value s, struct constructor *format)
{
  static struct ptrmap *formats;
  if (formats == NULL) formats = new_ptrmap();
  void *v;
  if (ptrmap_get(formats, (void *) s, &v)) return (value) v;
  if (fmt_ebb_of_string == 0)
    fatal("format string without CamlinternalFormat");
  /* fmt_ebb_of_string ~legacy_behavior:false s (-strict-formats is the
     default), which returns Fmt_EBB fmt */
  value no = Val_false;
  value args[2] = { make_block(0, 1, &no), s };
  const char *labels[2] = { "?legacy_behavior", "" };
  value ebb = apply(fmt_ebb_of_string, 2, args, labels);
  value fields[2] = { Field(ebb, 0), s };
  value result = make_block(format->tag, 2, fields);
  ptrmap_set(formats, (void *) s, (void *) result);
  return result;
}

/* -- Patterns ---------------------------------------------------------------- */

/* When compiling a pattern: the frame and the slots of its variables (the
   two sides of an or-pattern bind the same ones), and the modules it
   binds (keys and slots). */
struct pattern_scope {
  struct frame_scope *frame;
  struct table *slots;                  /* name -> slot (as a long) */
  struct pointers module_keys;
  struct pointers module_slots;
};

static int pattern_slot(struct pattern_scope *ps, const char *name)
{
  void *slot;
  if (!table_get(ps->slots, name, &slot)) {
    slot = (void *) (long) alloc_slot(ps->frame);
    table_set(ps->slots, name, slot);
  }
  return (long) slot;
}

static struct matcher *compile_pattern(struct node *pat,
                                       struct pattern_scope *ps);

/* Compile a pattern that binds variables in the current frame: returns
   the scope where they are bound, its matcher, and, if it binds modules
   (`(module M)`), the post that puts them in a new environment, after
   the match (else NULL). */
static struct scope *bind_pattern(struct node *pat, struct scope *sc,
                                  struct matcher **matcher,
                                  struct post **post)
{
  struct pattern_scope ps = { sc->frame, new_table(), {0}, {0} };
  *matcher = compile_pattern(pat, &ps);
  for (int i = 0; i < table_length(ps.slots); i++)
    sc = bind(sc, table_key(ps.slots, i), (long) table_value(ps.slots, i),
              NULL);
  *post = NULL;
  if (ps.module_keys.length == 0) return sc;
  struct post *p = NEW(struct post);
  p->env_slot = alloc_slot(sc->frame);
  p->n = ps.module_keys.length;
  p->keys = (const char **) ps.module_keys.items;
  p->slots = xmalloc(p->n * sizeof(int));
  for (int i = 0; i < p->n; i++) p->slots[i] = (long) ps.module_slots.items[i];
  *post = p;
  return with_env(sc, p->env_slot, 0);
}

/* A matcher with a slot (variables, aliases, unpacks) and a sub-pattern. */
struct matcher_slot {
  struct matcher base;
  int slot;
  struct matcher *inner;
};

static int match_var(struct matcher *m, value v, value *f, struct env *env,
                     struct type_info *t)
{
  f[((struct matcher_slot *) m)->slot] = v;
  return 1;
}

static int match_any(struct matcher *m, value v, value *f, struct env *env,
                     struct type_info *t)
{
  return 1;
}

static struct matcher *new_matcher(match_fn fn)
{
  struct matcher *m = NEW(struct matcher);
  m->match = fn;
  return m;
}

static struct matcher *pattern_var(struct node *pat, struct pattern_scope *ps)
{
  struct matcher_slot *m = NEW(struct matcher_slot);
  m->base.match = match_var;
  m->slot = pattern_slot(ps, pat->pvar.name);
  return &m->base;
}

/* The fields of a record pattern, with their matchers (and whether they
   take the type of the field). */
struct field_matcher {
  const char *name;
  struct matcher *matcher;
  int typed;
};

struct record_matchers {
  int n;
  struct field_matcher *fields;
};

static struct record_matchers *record_matchers(struct node *pat,
                                               struct pattern_scope *ps)
{
  struct record_matchers *r = NEW(struct record_matchers);
  r->n = pat->precord.n_fields;
  r->fields = xmalloc(r->n * sizeof *r->fields);
  for (int i = 0; i < r->n; i++) {
    struct node *p = pat->precord.fields[i].node;
    r->fields[i].name = pat->precord.fields[i].name;
    r->fields[i].matcher = compile_pattern(p, ps);
    r->fields[i].typed = p->kind == NK_PConstruct;
  }
  return r;
}

/* Match the fields of a record pattern against a block of the given record
   type. A constructor there has the type of the field. */
static int match_record(struct record_matchers *r, value v, value *f,
                        struct env *env, struct record_type *record)
{
  for (int i = 0; i < r->n; i++) {
    struct field_matcher *fm = &r->fields[i];
    value x = record->unboxed ? v : get_field(v, field_index(record, fm->name));
    struct type_info *t = fm->typed ? field_type(record, fm->name) : NULL;
    if (!fm->matcher->match(fm->matcher, x, f, env, t)) return 0;
  }
  return 1;
}

struct matcher_construct {
  struct matcher base;
  struct node *pat;
  struct hint *siblings;
  struct matcher *whole;                /* the argument */
  int whole_typed;
  struct node *record;                  /* the argument, if a record */
  struct record_matchers *record_fields;
  int n_items;                          /* the argument, if a tuple */
  struct matcher **items;
  int *items_typed;
  int arg_is_any;
};

static int match_construct(struct matcher *matcher, value v, value *f,
                           struct env *env, struct type_info *t)
{
  struct matcher_construct *m = (struct matcher_construct *) matcher;
  struct node *pat = m->pat;
  struct node *arg = pat->pconstruct.arg;
  struct hint *hint = m->siblings;
  if (pat->pconstruct.annot != NULL) {
    struct hint *h = annotation_hint(pat->pconstruct.annot, env);
    if (h != NULL) hint = h;
  } else if (hint == NULL && t != NULL && table_length(t->constructors) > 0) {
    hint = constructor_names(t);
  }
  struct constructor *c = node_constructor(pat, arg, hint, env,
                                           pat->pconstruct.where);
  if (is_string(v) && strcmp(c->name, "Format") == 0 && c->arity == 2)
    v = string_to_format(v, c);
  if (c->unboxed) {
    if (c->record != NULL && m->record != NULL)
      return match_record(m->record_fields, v, f, env, c->record);
    return MATCH(m->whole, v, f, env);
  }
  int offset;
  if (c->slot == 0) {
    if (c->arity == 0) return Is_long(v) && Long_val(v) == c->tag;
    if (!is_block(v) || Tag_val(v) != c->tag) return 0;
    offset = 0;
  } else {
    if (c->arity == 0) return v == c->slot;
    if (!is_block(v) || Tag_val(v) != 0 || Field(v, 0) != c->slot) return 0;
    offset = 1;
  }
  if (c->record != NULL) {
    if (m->record != NULL) {
      if (record_size(c->record) != (long) block_size(v))
        fatal_at(pat->pconstruct.loc, "constructor %s: its inline record has "
                 "%d fields, not %ld (wrong constructor?)", c->name,
                 record_size(c->record), (long) block_size(v));
      return match_record(m->record_fields, v, f, env, c->record);
    }
    return MATCH(m->whole, v, f, env);  /* C r: r is the block itself */
  }
  if (c->arity == 1)
    return m->whole->match(m->whole, get_field(v, offset), f, env,
                           m->whole_typed ? argument_type(c, 0) : NULL);
  if (m->arg_is_any) return 1;          /* C _ for any number of args */
  if (m->items == NULL || m->n_items != c->arity)
    fatal("constructor %s expects %d arguments", c->name, c->arity);
  for (int i = 0; i < c->arity; i++) {
    struct matcher *item = m->items[i];
    struct type_info *it = m->items_typed[i] ? argument_type(c, i) : NULL;
    if (!item->match(item, get_field(v, offset + i), f, env, it)) return 0;
  }
  return 1;
}

/* (the sub-patterns that use the declared type of the argument: see the
   matchers of constructors and records) */
static int typed_pattern(struct node *p)
{
  return p->kind == NK_PConstruct || p->kind == NK_PRecord;
}

static struct matcher *pattern_construct(struct node *pat,
                                         struct pattern_scope *ps)
{
  struct matcher_construct *m = NEW(struct matcher_construct);
  m->base.match = match_construct;
  m->pat = pat;
  if (pat->pconstruct.siblings_kind == SIBLINGS_EXCEPTION) {
    m->siblings = &EXCEPTION_HINT;
  } else if (pat->pconstruct.siblings_kind == SIBLINGS_NAMES) {
    m->siblings = NEW(struct hint);
    m->siblings->kind = HINT_NAMES;
    m->siblings->names = pat->pconstruct.siblings;
  }
  struct node *arg = pat->pconstruct.arg;
  if (arg == NULL) return &m->base;
  m->whole = compile_pattern(arg, ps);
  m->whole_typed = typed_pattern(arg);
  if (arg->kind == NK_PRecord) {
    m->record = arg;
    m->record_fields = record_matchers(arg, ps);
  }
  if (arg->kind == NK_PTuple) {
    m->n_items = arg->ptuple.items.length;
    m->items = xmalloc(m->n_items * sizeof *m->items);
    m->items_typed = xmalloc(m->n_items * sizeof(int));
    for (int i = 0; i < m->n_items; i++) {
      struct node *p = arg->ptuple.items.items[i];
      m->items[i] = compile_pattern(p, ps);
      m->items_typed[i] = typed_pattern(p);
    }
  }
  m->arg_is_any = arg->kind == NK_PAny;
  return &m->base;
}

struct matcher_const {
  struct matcher base;
  struct constant k;
};

static int match_const(struct matcher *matcher, value v, value *f,
                       struct env *env, struct type_info *t)
{
  struct constant k = ((struct matcher_const *) matcher)->k;
  switch (k.kind) {
  case CONST_INT: return Is_long(v) && Long_val(v) == k.i;
  case CONST_FLOAT: return is_float(v) && Double_val(v) == k.f;
  case CONST_STRING:
    return is_string(v) && caml_string_length(v) == k.s.length
      && memcmp(String_val(v), k.s.data, k.s.length) == 0;
  case CONST_INT32:
    return Is_block(v) && Tag_val(v) == Custom_tag
      && Custom_ops_val(v) == &caml_int32_ops && Int32_val(v) == k.i;
  case CONST_INT64:
    return Is_block(v) && Tag_val(v) == Custom_tag
      && Custom_ops_val(v) == &caml_int64_ops && Int64_val(v) == k.i;
  case CONST_NATIVEINT:
    return Is_block(v) && Tag_val(v) == Custom_tag
      && Custom_ops_val(v) == &caml_nativeint_ops && Nativeint_val(v) == k.i;
  }
  return 0;
}

static struct matcher *pattern_const(struct node *pat,
                                     struct pattern_scope *ps)
{
  struct matcher_const *m = NEW(struct matcher_const);
  m->base.match = match_const;
  m->k = pat->pconst.value;
  return &m->base;
}

struct matcher_items {
  struct matcher base;
  int n;
  struct matcher **items;
};

static struct matcher_items *compile_items_patterns(struct list *items,
                                                    struct pattern_scope *ps)
{
  struct matcher_items *m = NEW(struct matcher_items);
  m->n = items->length;
  m->items = xmalloc(m->n * sizeof *m->items);
  for (int i = 0; i < m->n; i++) m->items[i] = compile_pattern(items->items[i], ps);
  return m;
}

static int match_tuple(struct matcher *matcher, value v, value *f,
                       struct env *env, struct type_info *t)
{
  struct matcher_items *m = (struct matcher_items *) matcher;
  for (int i = 0; i < m->n; i++)
    if (!MATCH(m->items[i], get_field(v, i), f, env)) return 0;
  return 1;
}

static struct matcher *pattern_tuple(struct node *pat,
                                     struct pattern_scope *ps)
{
  struct matcher_items *m = compile_items_patterns(&pat->ptuple.items, ps);
  m->base.match = match_tuple;
  return &m->base;
}

static int match_array(struct matcher *matcher, value v, value *f,
                       struct env *env, struct type_info *t)
{
  struct matcher_items *m = (struct matcher_items *) matcher;
  if (!is_block(v) || (Tag_val(v) != 0 && Tag_val(v) != Double_array_tag)
      || (long) block_size(v) != m->n)
    return 0;
  for (int i = 0; i < m->n; i++)
    if (!MATCH(m->items[i], get_field(v, i), f, env)) return 0;
  return 1;
}

static struct matcher *pattern_array(struct node *pat,
                                     struct pattern_scope *ps)
{
  struct matcher_items *m = compile_items_patterns(&pat->parray.items, ps);
  m->base.match = match_array;
  return &m->base;
}

struct matcher_record {
  struct matcher base;
  struct record_matchers *fields;
  int n;
  const char **names;
};

/* Do all the fields `names` belong to the record type? */
static int has_fields(struct record_type *r, int n, const char **names)
{
  for (int i = 0; i < n; i++)
    if (!has_field(r, short_name(names[i]))) return 0;
  return 1;
}

static int match_record_pattern(struct matcher *matcher, value v, value *f,
                                struct env *env, struct type_info *t)
{
  struct matcher_record *m = (struct matcher_record *) matcher;
  long size = is_block(v) ? (long) block_size(v) : -1;
  struct record_type *rtype = size >= 0 ? record_type_of(v) : NULL;
  if (rtype != NULL && has_fields(rtype, m->n, m->names))
    return match_record(m->fields, v, f, env, rtype);
  /* The type of the value, if known (`C {f = ...}`, from the declared type
     of the argument of C), e.g. Val_prim {prim_name = ...} in 5.6's
     typecore.ml, where another record with a prim_name field, and as
     many fields, is in scope (Typedtree.primitive_description) */
  if (t != NULL && t->record != NULL && size >= 0
      && has_fields(t->record, m->n, m->names)
      && (t->record->unboxed || record_size(t->record) == size))
    return match_record(m->fields, v, f, env, t->record);
  return match_record(m->fields, v, f, env,
                      record_type(env, m->names, m->n, 0, size));
}

static struct matcher *pattern_record(struct node *pat,
                                      struct pattern_scope *ps)
{
  struct matcher_record *m = NEW(struct matcher_record);
  m->base.match = match_record_pattern;
  m->fields = record_matchers(pat, ps);
  m->n = pat->precord.n_fields;
  m->names = xmalloc(m->n * sizeof *m->names);
  for (int i = 0; i < m->n; i++) m->names[i] = pat->precord.fields[i].name;
  return &m->base;
}

static int match_alias(struct matcher *matcher, value v, value *f,
                       struct env *env, struct type_info *t)
{
  struct matcher_slot *m = (struct matcher_slot *) matcher;
  if (!MATCH(m->inner, v, f, env)) return 0;
  f[m->slot] = v;
  return 1;
}

static struct matcher *pattern_alias(struct node *pat,
                                     struct pattern_scope *ps)
{
  struct matcher_slot *m = NEW(struct matcher_slot);
  m->base.match = match_alias;
  m->inner = compile_pattern(pat->palias.pat, ps);
  m->slot = pattern_slot(ps, pat->palias.name);
  return &m->base;
}

struct matcher_or {
  struct matcher base;
  struct matcher *left, *right;
};

/* Both sides bind the same variables (in the same slots), so bindings
   left over by a failed attempt on the left are overwritten on the
   right. */
static int match_or(struct matcher *matcher, value v, value *f,
                    struct env *env, struct type_info *t)
{
  struct matcher_or *m = (struct matcher_or *) matcher;
  return MATCH(m->left, v, f, env) || MATCH(m->right, v, f, env);
}

static struct matcher *pattern_or(struct node *pat, struct pattern_scope *ps)
{
  struct matcher_or *m = NEW(struct matcher_or);
  m->base.match = match_or;
  m->left = compile_pattern(pat->por.left, ps);
  m->right = compile_pattern(pat->por.right, ps);
  return &m->base;
}

struct matcher_range {
  struct matcher base;
  long low, high;
};

static int match_range(struct matcher *matcher, value v, value *f,
                       struct env *env, struct type_info *t)
{
  struct matcher_range *m = (struct matcher_range *) matcher;
  return Is_long(v) && m->low <= Long_val(v) && Long_val(v) <= m->high;
}

static struct matcher *pattern_range(struct node *pat,
                                     struct pattern_scope *ps)
{
  struct matcher_range *m = NEW(struct matcher_range);
  m->base.match = match_range;
  m->low = pat->prange.low;
  m->high = pat->prange.high;
  return &m->base;
}

struct matcher_variant {
  struct matcher base;
  value hash;
  struct matcher *arg;
};

static int match_variant(struct matcher *matcher, value v, value *f,
                         struct env *env, struct type_info *t)
{
  struct matcher_variant *m = (struct matcher_variant *) matcher;
  if (m->arg == NULL) return Is_long(v) && v == m->hash;
  return is_block(v) && Field(v, 0) == m->hash
    && MATCH(m->arg, Field(v, 1), f, env);
}

static struct matcher *pattern_variant(struct node *pat,
                                       struct pattern_scope *ps)
{
  struct matcher_variant *m = NEW(struct matcher_variant);
  m->base.match = match_variant;
  m->hash = caml_hash_variant(pat->pvariant.tag);
  if (pat->pvariant.arg != NULL) m->arg = compile_pattern(pat->pvariant.arg, ps);
  return &m->base;
}

static int match_lazy(struct matcher *matcher, value v, value *f,
                      struct env *env, struct type_info *t)
{
  struct matcher_slot *m = (struct matcher_slot *) matcher;
  return MATCH(m->inner, lazy_force(v), f, env);
}

static struct matcher *pattern_lazy(struct node *pat, struct pattern_scope *ps)
{
  struct matcher_slot *m = NEW(struct matcher_slot);
  m->base.match = match_lazy;
  m->inner = compile_pattern(pat->plazy.pat, ps);
  return &m->base;
}

struct matcher_local_open {
  struct matcher base;
  struct node *mexpr;
  struct matcher *inner;
};

static int match_local_open(struct matcher *matcher, value v, value *f,
                            struct env *env, struct type_info *t)
{
  struct matcher_local_open *m = (struct matcher_local_open *) matcher;
  struct module *module = eval_module_expr(m->mexpr, env, NULL);
  return MATCH(m->inner, v, f, new_env(module->vars, env));
}

static struct matcher *pattern_local_open(struct node *pat,
                                          struct pattern_scope *ps)
{
  struct matcher_local_open *m = NEW(struct matcher_local_open);
  m->base.match = match_local_open;
  m->mexpr = pat->plocal_open.mexpr;
  m->inner = compile_pattern(pat->plocal_open.pat, ps);
  return &m->base;
}

struct matcher_type {
  struct matcher base;
  const char *path;
};

static int match_type(struct matcher *matcher, value v, value *f,
                      struct env *env, struct type_info *t)
{
  struct matcher_type *m = (struct matcher_type *) matcher;
  struct type_info *type = env_lookup_in(env, TYPE, m->path);
  if (type == NULL)
    fatal("#%s: not a polymorphic variant type", m->path);
  return type_has_tag(type, Is_long(v) ? v : Field(v, 0));
}

static struct matcher *pattern_type(struct node *pat, struct pattern_scope *ps)
{
  struct matcher_type *m = NEW(struct matcher_type);
  m->base.match = match_type;
  m->path = join_path(pat->ptype.names);
  return &m->base;
}

static struct matcher *pattern_unpack(struct node *pat,
                                      struct pattern_scope *ps)
{
  if (pat->punpack.name == NULL) return new_matcher(match_any);
  struct matcher_slot *m = NEW(struct matcher_slot);
  m->base.match = match_var;
  m->slot = alloc_slot(ps->frame);
  push(&ps->module_keys, concat(MODULE, pat->punpack.name));
  push(&ps->module_slots, (void *) (long) m->slot);
  return &m->base;
}

static struct matcher *compile_pattern(struct node *pat,
                                       struct pattern_scope *ps)
{
  switch (pat->kind) {
  case NK_PVar: return pattern_var(pat, ps);
  case NK_PAny: return new_matcher(match_any);
  case NK_PConstruct: return pattern_construct(pat, ps);
  case NK_PConst: return pattern_const(pat, ps);
  case NK_PTuple: return pattern_tuple(pat, ps);
  case NK_PRecord: return pattern_record(pat, ps);
  case NK_PAlias: return pattern_alias(pat, ps);
  case NK_POr: return pattern_or(pat, ps);
  case NK_PRange: return pattern_range(pat, ps);
  case NK_PVariant: return pattern_variant(pat, ps);
  case NK_PArray: return pattern_array(pat, ps);
  case NK_PLazy: return pattern_lazy(pat, ps);
  case NK_PLocalOpen: return pattern_local_open(pat, ps);
  case NK_PType: return pattern_type(pat, ps);
  case NK_PUnpack: return pattern_unpack(pat, ps);
  default: fatal("cannot match pattern %s", node_kind_name[pat->kind]);
  }
}
