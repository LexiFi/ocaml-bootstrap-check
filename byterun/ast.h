/* The syntax tree: a translation of camlpyrun/syntax.py (see its docstring:
   what is kept of OCaml's syntax, and why). Each class there is a kind of
   node here, with the same fields in the same order; astdump.c prints a
   tree in the same text form as byterun/compare_parser.py prints
   camlpyrun's, to compare the two parsers.

   A node is a `struct node`: its kind, then the fields of that kind, in a
   union (n->var.name, n->apply.func...). "None" in Python is NULL here (or
   a location whose file is NULL). Nodes are never freed. */

#ifndef BYTERUN_AST_H
#define BYTERUN_AST_H

#include "lexer.h"

/* The kinds of nodes, named as the classes of syntax.py (the same "X macro"
   as in lexer.h: the enum NK_Const... and the table node_kind_name). */
#define NODE_KINDS(X) \
  /* expressions */ \
  X(Const) X(Var) X(Construct) X(Tuple) X(Variant) X(Record) X(Field) \
  X(SetField) X(Array) X(While) X(For) X(Assert) X(Lazy) X(Apply) X(Param) \
  X(Fun) X(Binding) X(Let) X(Case) X(Match) X(Try) X(LetModule) X(LetOpen) \
  X(Pack) X(Object) X(ExtensionConstructor) X(AtomicLoc) X(LetException) \
  X(If) X(Sequence) \
  /* patterns */ \
  X(PAny) X(PVar) X(PConst) X(PRange) X(PTuple) X(PConstruct) X(PVariant) \
  X(PRecord) X(PArray) X(PLazy) X(PException) X(PUnpack) X(PLocalOpen) \
  X(PType) X(PAlias) X(POr) \
  /* type declarations */ \
  X(ConstructorDecl) X(FieldDecl) X(TypeDecl) \
  /* module expressions */ \
  X(MStruct) X(MPath) X(MFunctor) X(MApply) X(MConstraint) X(MUnpack) \
  /* module types */ \
  X(MTSig) X(MTPath) X(MTFunctor) X(MTWith) X(MTTypeOf) X(MTAlias) \
  /* signature items */ \
  X(SigValue) X(SigType) X(SigException) X(SigTypeExtension) X(SigModule) \
  X(SigModuleType) X(SigInclude) X(SigOpen) \
  /* structure items */ \
  X(SType) X(SException) X(SExternal) X(SModule) X(SModuleType) \
  X(SRecModules) X(SOpen) X(SInclude) X(STypeExtension) X(SLet) X(SEval)

#define NODE_ENUM(name) NK_##name,
enum node_kind { NODE_KINDS(NODE_ENUM) };
#undef NODE_ENUM

extern const char *node_kind_name[];

struct node;

/* A list of nodes (a Python list). */
struct list {
  int length, size;
  struct node **items;
};

/* A list of strings: a Python list (labels, tags...) or tuple (paths). */
struct strings {
  int length, size;
  const char **items;
};

/* Filled when the program runs (not printed by astdump; `cache` and
   `shared` in syntax.py): the value of a constant expression (see
   compile.c, is_static), and what a constructor was resolved to (see
   disambiguate.c, node_constructor). For a Const, `shared` is its OCaml
   value, made once (in camlpyrun, the parser makes it). */
enum shared_state { SHARED_UNKNOWN, SHARED_NOT, SHARED_VALUE };
struct shared {
  enum shared_state state;
  unsigned long value;          /* an OCaml value */
};

/* A location (file, line, column), and for identifiers (Var) the column
   after them; file is NULL for None. */
struct loc {
  const char *file;
  long line;
  int col, end_col;
};

/* A constant: an int (also a char: its code), a float, a string, or a
   boxed integer. */
enum constant_kind {
  CONST_INT, CONST_FLOAT, CONST_STRING, CONST_INT32, CONST_INT64,
  CONST_NATIVEINT
};
struct constant {
  enum constant_kind kind;
  long i;               /* CONST_INT and the boxed integers */
  double f;             /* CONST_FLOAT */
  struct bytes s;       /* CONST_STRING */
};

/* A (name, node) pair: a field of a record expression or pattern. */
struct named_node {
  const char *name;
  struct node *node;
};

/* For `#t` patterns, what a type declaration says of its tags (see
   TypeDecl in syntax.py): (tags, paths of included types). */
struct variant_info {
  struct strings tags;
  int n_includes;
  struct strings **includes;
};

/* A parameter of an external, as given by its type: (label, optional). */
struct external_param {
  const char *label;
  int optional;
};

/* `module rec M : S = me`: (name, mtype, mexpr). */
struct rec_module {
  const char *name;
  struct node *mtype, *mexpr;
};

/* `with module M.N = P` (destructive: `:=`): (path, destructive). */
struct with_module {
  struct strings *path;
  int destructive;
};

/* The siblings of a constructor pattern (see PConstruct in syntax.py):
   none, a set of names, or "exception". */
enum siblings_kind { SIBLINGS_NONE, SIBLINGS_NAMES, SIBLINGS_EXCEPTION };

struct node {
  enum node_kind kind;
  union {
    /* -- expressions -- */
    struct {
      struct constant value;
      struct shared shared;     /* its OCaml value, once made */
    } const_;
    struct { const char *name; struct strings *path; struct loc loc; } var;
    struct {
      const char *name;
      struct node *arg;
      struct loc where;
      struct strings *annot;
      const char *applied_in;
      void *cache;
      struct shared shared;
    } construct;
    struct { struct list items; struct shared shared; } tuple;
    struct {
      const char *tag;
      struct node *arg;
      struct shared shared;
    } variant;
    struct {
      int n_fields;
      struct named_node *fields;
      struct node *base;
      struct shared shared;
    } record;
    struct { struct node *expr; const char *name; struct loc where; } field;
    struct {
      struct node *expr;
      const char *name;
      struct node *value;
    } set_field;
    struct { struct list items; } array;
    struct { struct node *cond, *body; } while_;
    struct {
      const char *var;
      struct node *start, *stop;
      int upward;
      struct node *body;
    } for_;
    struct { struct node *cond; struct loc keyword_loc; } assert_;
    struct { struct node *expr; } lazy;
    struct {
      struct node *func;
      struct list args;
      struct strings *labels;
    } apply;
    struct {
      const char *label;
      int optional;
      struct node *pat, *default_;
    } param;
    struct { struct list params; struct node *body; } fun;
    struct { struct node *pat, *expr; } binding;
    struct {
      int rec;
      struct list bindings;
      struct node *body;
      struct loc loc;
    } let;
    struct { struct node *pat, *guard, *body; } case_;
    struct {
      struct node *scrutinee;
      struct list cases;
      struct loc loc;
      struct list *exn_cases;
    } match;
    struct { struct node *body; struct list cases; } try_;
    struct {
      const char *name;
      struct node *mexpr, *body;
    } let_module;
    struct { struct node *mexpr, *body; } let_open;
    struct { struct node *mexpr; } pack;
    struct { struct list vals; } object;
    struct { const char *name; } extension_constructor;
    struct { struct node *expr; const char *field; } atomic_loc;
    struct { struct node *decl, *body; } let_exception;
    struct { struct node *cond, *then_, *else_; } if_;
    struct { struct node *first, *second; } sequence;

    /* -- patterns -- */
    struct { struct loc loc; } pany;
    struct {
      const char *name;
      struct loc loc;
      struct strings *annot;
    } pvar;
    struct { struct constant value; struct loc loc; } pconst;
    struct { long low, high; struct loc loc; } prange;
    struct { struct list items; struct loc loc; } ptuple;
    struct {
      const char *name;
      struct node *arg;
      struct loc loc;
      enum siblings_kind siblings_kind;
      struct strings siblings;
      struct strings *annot;
      struct loc where;
      void *cache;
    } pconstruct;
    struct {
      const char *tag;
      struct node *arg;
      struct loc loc;
    } pvariant;
    struct {
      int n_fields;
      struct named_node *fields;
      struct loc loc;
    } precord;
    struct { struct list items; struct loc loc; } parray;
    struct { struct node *pat; struct loc loc; } plazy;
    struct { struct node *pat; struct loc loc; } pexception;
    struct { const char *name; struct loc loc; } punpack;
    struct {
      struct node *mexpr, *pat;
      struct loc loc;
    } plocal_open;
    struct { struct strings *names; struct loc loc; } ptype;
    struct {
      struct node *pat;
      const char *name;
      struct loc loc;
    } palias;
    struct { struct node *left, *right; struct loc loc; } por;

    /* -- type declarations -- */
    struct {
      const char *name;
      int arity;
      struct list *record;                  /* of FieldDecl */
      int n_arg_types;                      /* -1: None */
      struct strings **arg_types;
    } constructor_decl;
    struct {
      const char *name;
      int mutable_, is_float;
      struct strings *type_path;
    } field_decl;
    struct {
      const char *name;
      struct list *constructors;            /* of ConstructorDecl */
      struct list *fields;                  /* of FieldDecl */
      struct variant_info *variant;
      int unboxed;
      const char *file;
    } type_decl;

    /* -- module expressions -- */
    struct { struct list items; } mstruct;
    struct { struct strings *names; } mpath;
    struct {
      const char *param;
      struct node *mtype, *body;
    } mfunctor;
    struct { struct node *func, *arg; } mapply;
    struct { struct node *mexpr, *mtype; } mconstraint;
    struct { struct node *expr; } munpack;

    /* -- module types -- */
    struct { struct list items; } mtsig;
    struct { struct strings *names; } mtpath;
    struct {
      const char *param;
      struct node *param_type, *result;
    } mtfunctor;
    struct {
      struct node *mtype;
      int n_modules;
      struct with_module *modules;
    } mtwith;
    struct { struct node *mexpr; } mttypeof;
    struct { struct strings *names; } mtalias;

    /* -- signature items -- */
    struct { const char *name; } sig_value;
    struct { struct list decls; } sig_type;
    struct { struct node *decl; } sig_exception;
    struct { struct list decls; } sig_type_extension;
    struct { const char *name; struct node *mtype; } sig_module;
    struct { const char *name; struct node *mtype; } sig_module_type;
    struct { struct node *mtype; } sig_include;
    struct { struct strings *names; } sig_open;

    /* -- structure items -- */
    struct { struct list decls; } s_type;
    struct { struct node *decl; const char *alias; } s_exception;
    struct {
      const char *name;
      int n_params;
      struct external_param *params;
      const char *prim;
    } s_external;
    struct { const char *name; struct node *mexpr; } s_module;
    struct { const char *name; struct node *mtype; } s_module_type;
    struct { int n_bindings; struct rec_module *bindings; } s_rec_modules;
    struct { struct node *mexpr; } s_open;
    struct { struct node *mexpr; } s_include;
    struct { struct list decls; } s_type_extension;
    struct { int rec; struct list bindings; } s_let;
    struct { struct node *expr; } s_eval;
  };
};

/* A new node of that kind, its fields zero (None). */
struct node *new_node(enum node_kind kind);

void list_push(struct list *l, struct node *n);

/* The nodes in the fields of a node (all its children), in the order of
   the fields; for the walks of compile.c and deps.c. */
struct pointers;
void node_children(struct node *n, struct pointers *out);
void strings_push(struct strings *s, const char *item);

#endif
