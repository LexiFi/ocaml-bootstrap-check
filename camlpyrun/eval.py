"""The evaluator.

`eval_expr` is a loop rather than a plain recursive function: expressions in
tail position (branches of `if`, body of `let`, second part of `;`, and
calls in tail position) are evaluated by going around the loop instead of
by a recursive call. OCaml programs rely heavily on tail calls for loops, so
without this a long loop would exhaust the Python stack.

Evaluation order follows ocamlc: the arguments of an application, and the
components of tuples and constructor arguments, are evaluated right to left
(then the function, for applications); `let ... and ...` bindings left to
right.
"""

import collections
import os

from . import prims
from . import syntax as S
from .values import (DOUBLE_ARRAY_TAG, FORCING_TAG, FORWARD_TAG, LAZY_TAG,
                     MISSING, PREDEFINED_EXCEPTIONS, PREDEFINED_SLOTS, Block,
                     Closure, Functor, FunctorSig, LocPrim, Module,
                     Signature, ocaml_string,
                     OBJECT_TAG, OCamlError, OCamlException, Prim,
                     exception_slot, fresh_oo_id,
                     hash_variant, location_exception, make_array)

# Namespaces other than values are distinguished by a prefix of the key
# in environments. (Prefixes contain a space, so they can't clash with
# identifiers.)
CONSTRUCTOR = "constructor "
FIELD = "field "
MODULE = "module "
MODTYPE = "modtype "
TYPE = "type "              # see TypeInfo
# Exceptions are also bound in this namespace, where types declared after
# them (with a constructor of the same name) do not hide them: for
# interfaces (see coerce)
EXCEPTION = "exception "


class Env:
    """An environment: a chain of frames, each mapping names to values (or
    to descriptions of constructors and fields).

    Each item of a structure adds frames, so the chain can be long (the
    compiler's units have hundreds of items). The frame of an item, once
    evaluated, has a `cache` of what is found beyond it (see eval_items):
    the frames it chains to do not change any more."""
    __slots__ = ("vars", "parent", "cache")

    def __init__(self, vars, parent):
        self.vars = vars
        self.parent = parent
        self.cache = None

    def lookup(self, name):
        """The value of the value identifier `name`."""
        env = self
        while env is not None:
            vars = env.vars
            if name in vars:
                return vars[name]
            cache = env.cache
            if cache is not None:
                if name in cache:
                    return cache[name]
                value = env.parent.lookup(name)
                cache[name] = value
                return value
            env = env.parent
        raise OCamlError("Unbound value %s" % name)

    def lookup_in(self, namespace, name):
        """Look up `name` (possibly qualified: "M.N.x") in a namespace."""
        if "." in name:
            *path, name = name.split(".")
            return lookup_component(self.module_path(path), namespace, name)
        try:
            return self.lookup(namespace + name)
        except OCamlError:
            raise OCamlError("Unbound %s%s" % (namespace, name)) from None

    def module_path(self, names):
        """The module `M.N...` given as a sequence of names."""
        module = self.lookup_in(MODULE, names[0])
        if type(module) is LazyModule:
            module = module.resolve()
        for name in names[1:]:
            module = lookup_component(module, MODULE, name)
            if type(module) is LazyModule:
                module = module.resolve()
        return module

    def constructor(self, name, hint=None, arity=None, where=None):
        """The constructor `name`. As the type checker, which knows the
        expected type, may pick a constructor that is not in scope, or not
        the last one defined with that name (type-directed
        disambiguation), we use what we know of the expected type, if
        anything (`hint`): the names of the other constructors of the type
        (a frozenset, from the other cases of a match), or the type itself
        (a TypeInfo, from the declaration of a record field or constructor
        argument); and the number of arguments it is written with (`arity`,
        None if unknown, -1 if some, see written_arity).

        The constructor in scope is used if it is compatible with that
        (it has arguments or not as written, and the type in `hint`).
        Otherwise we look for one that is, among all the constructors with
        that name: first those declared in the same file as the one in scope
        (shadowed by it), then those declared in the file where the name is
        used (`where`) or in the units it mentions, then all; preferring the
        exact number of arguments written (but a constructor with one
        argument may be given a tuple).

        See also node_constructor."""
        try:
            c = self.lookup_in(CONSTRUCTOR, name)
        except OCamlError:
            c = None
        return self.resolve_constructor(name, c, hint, arity, where)

    def resolve_constructor(self, name, c, hint, arity, where):
        """See `constructor`: `c` is the constructor in scope (or None)."""

        short = name.rpartition(".")[2]

        def variant_fits():
            # Does the hint describe a variant type with this constructor?
            # (Not if it is only the name itself, e.g. the siblings of
            # Error in `function Error e -> ... | _ -> ...`)
            if type(hint) is frozenset and hint <= {short}:
                return False
            return any(y.slot is None and has_type(y, hint)
                       for y in ALL_CONSTRUCTORS.get(short, ()))

        def fits(x, exact):
            if hint is S.EXCEPTION:
                if x.slot is None:
                    return False
            elif hint is not None:
                if x.slot is None:
                    if not has_type(x, hint):
                        return False
                # Exceptions and other extension constructors have no
                # TypeInfo: they fit a hint unless a variant type does
                elif variant_fits():
                    return False
            if arity is None:
                return True
            if arity == 0 or x.arity == 0:
                return arity == x.arity
            # (inexact: a constructor with one argument given a tuple)
            return x.arity == arity or arity == -1 or \
                (not exact and x.arity == 1)
        if HINTS:
            x, _ = hinted_constructor(HINTS, name, where)
            if x is not None:
                return x
        if (hint is not None or arity is not None) and \
                (c is None or not fits(c, False)):
            # an exception hidden by a type declared after it
            try:
                e = self.lookup_in(EXCEPTION, name)
            except OCamlError:
                e = None
            if e is not None and e is not c and fits(e, True):
                return e
            everywhere = ALL_CONSTRUCTORS.get(name.rpartition(".")[2], [])
            same_file = [x for x in everywhere if c is not None
                         and c.origin is not None and x.origin == c.origin]
            visible = visible_origins(where)
            mentioned = [x for x in everywhere if x.origin in visible]
            for group in (same_file, mentioned, everywhere):
                for exact in (True, False):
                    candidates = [x for x in group if fits(x, exact)]
                    if len({(x.tag, x.arity) for x in candidates}) == 1:
                        return candidates[-1]
        if c is not None:
            return c
        return out_of_scope(ALL_CONSTRUCTORS, name, "constructor",
                            lambda c: (c.tag, c.arity))

    def field(self, name, size=None):
        """The field `name`. If the record it is accessed in is known
        (`size`: its number of fields), and the field in scope belongs to a
        record type of another size, a field of that name in a record type
        of that size (type-directed disambiguation)."""
        try:
            f = self.lookup_in(FIELD, name)
        except OCamlError:
            f = None
        if f is not None and (size is None or f.record.unboxed
                              or record_size(f.record) == size):
            return f
        candidates = [x for x in ALL_FIELDS.get(name.rpartition(".")[2], [])
                      if size is None or (not x.record.unboxed
                                          and record_size(x.record) == size)]
        if candidates and len({x.index for x in candidates}) == 1:
            return candidates[-1]
        if f is not None:
            return f
        return out_of_scope(ALL_FIELDS, name, "field", lambda f: f.index)

    def record_type(self, names, exact, size=None):
        """The record type of a record expression (`exact`: it must have
        exactly the fields `names`) or pattern (it must have them all, and
        `size` fields if given: that of the value matched). The type of the
        first field in scope, if it fits; otherwise, as the type checker
        would do using the expected type (type-directed disambiguation), the
        most recently defined type that fits."""
        def fits(record):
            have = set(record.names)
            want = {name.rpartition(".")[2] for name in names}
            if size is not None and not record.unboxed and \
                    record_size(record) != size:
                return False
            return have == want if exact else want <= have
        try:
            record = self.field(names[0]).record
        except OCamlError:
            record = None
        if record is not None and fits(record):
            return record
        for f in reversed(ALL_FIELDS.get(names[0].rpartition(".")[2], [])):
            if fits(f.record):
                return f.record
        raise OCamlError("no record type with fields %s" % ", ".join(names))


# Type-directed disambiguation: the type checker can resolve a constructor
# or field name that is not in scope (warning 40, disabled when compiling
# the compiler) using the expected type. Without types, we look such names
# up in a registry of all the variant and record types declared so far,
# and accept them if all the candidates have the same representation.
ALL_CONSTRUCTORS = {}       # name -> list of Constructor
ALL_FIELDS = {}             # name -> list of Field


def written_arity(arg):
    """The number of arguments a constructor is written with: 0, n for a
    tuple of n, 1 for another expression or pattern, or -1 if it has some
    but we can't tell how many (a record: an inline record has one per
    field; `_` in a pattern)."""
    if arg is None:
        return 0
    if type(arg) in (S.Tuple, S.PTuple):
        return len(arg.items)
    if type(arg) in (S.Record, S.PRecord, S.PAny):
        return -1
    return 1


def record_size(record):
    """The number of fields of the blocks of a record type."""
    return record.offset + len(record.names)


def located_error(e, loc):
    """The error e, with the location loc (file, line, column) added."""
    if loc is None:
        return e
    return OCamlError("%s:%d:%d: %s" % (loc[0], loc[1], loc[2], e))


# Hints for type-directed disambiguation, where nothing else can tell which
# constructor a name refers to (see load_hints): (constructor name, line,
# column) -> list of (file suffix, unit, type name).
HINTS = {}

# For development (see tools/check_hints.py): the same, for all the uses of
# constructors in a program, given by the real type checker (an oracle);
# each resolution of a constructor is checked against it, and when they
# differ, the hint that would fix it is written to ORACLE_LOG.
ORACLE = {}
ORACLE_LOG = None


def load_hints(path, table=HINTS):
    """Read a file of hints: lines `FILE:LINE:COLUMN NAME UNIT.PATH`,
    meaning that the constructor NAME used at FILE:LINE:COLUMN (FILE: a
    suffix of the path) is that of the type PATH (e.g. t or M.t, possibly
    a suffix of its path) declared in the compilation unit UNIT; `#`
    starts a comment. (For the oracle, lines also have TAG/ARITY, the
    representation of the constructor.)"""
    with open(path) as f:
        for line in f:
            line = line.split("#")[0].split()
            if not line:
                continue
            where, name, typ, *repr = line
            file, l, c = where.rsplit(":", 2)
            unit, _, typ = typ.partition(".")
            if repr:
                tag, arity = repr[0].split("/")
                repr = (int(tag), int(arity))
            table.setdefault((name, int(l), int(c)), []).append(
                (file, unit, typ, repr or None))


def set_oracle(path, log):
    global ORACLE_LOG
    load_hints(path, ORACLE)
    ORACLE_LOG = log


def unit_file(unit):
    """The source file (without extension) of a compilation unit."""
    if unit in UNIT_FILES:
        return UNIT_FILES[unit]
    if unit.startswith("Stdlib__"):
        return UNIT_FILES.get(unit[len("Stdlib__"):].capitalize())
    return None


def representation(c):
    """(tag, arity) of a constructor, as the type checker counts: an inline
    record is one argument."""
    return c.tag, 1 if c.record is not None else c.arity


def hinted_constructor(table, name, where):
    """The constructor `name` used at `where`, if `table` has a hint for
    it, else None; also returns the hint line."""
    if where is None:
        return None, None
    short = name.rpartition(".")[2]
    for suffix, unit, typ, repr in table.get((short, where[1], where[2]), ()):
        if not where[0].endswith(suffix):
            continue
        origin = unit_file(unit)
        candidates = [x for x in ALL_CONSTRUCTORS.get(short, ())
                      if x.origin == origin and x.type_info is not None
                      and (x.type_info.name == typ or
                           x.type_info.name.endswith("." + typ))
                      and (repr is None or representation(x) == repr)]
        if len({(x.tag, x.arity) for x in candidates}) != 1:
            raise OCamlError("hint %s.%s for %s: %d candidates (in %s: %s)"
                             % (unit, typ, name, len(candidates), origin,
                                ", ".join("%s.%s" % (x.origin, x.type_info
                                                     and x.type_info.name)
                                          for x in ALL_CONSTRUCTORS.get(
                                              short, ()))))
        x = candidates[-1]
        hint = "%s:%d:%d %s %s.%s" % (suffix, where[1], where[2], short,
                                      unit, x.type_info.name)
        return x, hint
    return None, None


# Set by the driver: for each source file, the names of the units it
# mentions; for each unit, its source file (without extension).
FILE_UNITS = {}
UNIT_FILES = {}


def visible_origins(where):
    """The files (without extension) whose types a source file can use:
    itself and the units it mentions. `where` is a location in it."""
    if where is None:
        return ()
    file = where[0]
    origins = {os.path.splitext(file)[0]}
    for unit in FILE_UNITS.get(file, ()):
        if unit in UNIT_FILES:
            origins.add(UNIT_FILES[unit])
    return origins


def has_type(c, hint):
    """Does the constructor c have the type described by hint (see
    Env.constructor; not S.EXCEPTION)?"""
    t = c.type_info
    if t is None:
        return False
    if type(hint) is frozenset:
        return hint <= t.constructors.keys()
    return t is hint


def out_of_scope(registry, name, kind, representation):
    candidates = registry.get(name.rpartition(".")[2], [])
    if not candidates:
        raise OCamlError("Unbound %s %s" % (kind, name))
    if len({representation(c) for c in candidates}) > 1:
        raise OCamlError("ambiguous %s %s (out of scope, %d candidates)"
                         % (kind, name, len(candidates)))
    return candidates[-1]


class LazyModule:
    """A module computed when first used: `compute` is a function."""
    __slots__ = ("compute", "module")

    def __init__(self, compute):
        self.compute = compute
        self.module = None

    def resolve(self):
        if self.module is None:
            self.module = self.compute()
            self.compute = None
        return self.module


def ModuleAlias(names, env):
    """`module M = N.P`: as in OCaml with -no-alias-deps (as the standard
    library is compiled), the path is only looked up when M is used (e.g.
    stdlib.ml has aliases to all the units of the standard library, most of
    which are usually not linked)."""
    return LazyModule(lambda: env.module_path(names))


def lookup_component(module, namespace, name):
    try:
        return module.vars[namespace + name]
    except KeyError:
        raise OCamlError("Unbound %s%s in module" % (namespace, name)) \
            from None


# For debugging (CAMLPYRUN_TRACE=1): the last function applications
# evaluated, as (Var, env).
RECENT_CALLS = (collections.deque(maxlen=40)
                if os.environ.get("CAMLPYRUN_TRACE") else None)


# -- Constructors and records ------------------------------------------------

class Constructor:
    """A constructor of a variant type. A constant constructor (arity 0) is
    represented by the int `tag`; the others by a Block with that tag and
    one field per argument. Constant and non-constant constructors of a
    type are numbered separately, in the order of the type definition: for
    `type 'a option = None | Some of 'a`, None is 0 and Some has tag 0.

    For a constructor with an inline record argument (`C of { ... }`),
    `record` is its RecordType: the fields are those of the block.

    Exceptions and other constructors of extensible types have a `slot`
    (see values.py) instead of a tag: a constant one is represented by its
    slot, the others by Block(0, [slot, arg1, ..., argn]).

    The only constructor (with a single argument) of a type declared
    [@@unboxed] is represented by its argument (`unboxed`)."""
    __slots__ = ("name", "tag", "arity", "record", "slot", "unboxed",
                 "type_info", "arg_types", "env", "origin")

    def __init__(self, name, tag, arity, record=None, slot=None,
                 unboxed=False):
        self.type_info = None       # its TypeInfo, for variant types
        self.arg_types = None       # paths of the types of the arguments
        self.origin = None          # the file declaring it (no extension)
        self.env = None             # where they are looked up
        self.name = name
        self.tag = tag
        self.arity = arity
        self.record = record
        self.slot = slot
        self.unboxed = unboxed


class RecordType:
    """A record type: its fields in order. Records are blocks with tag 0
    and one field per record field, in the order of the definition.
    (Inline records of extension constructors are stored after the slot,
    hence `offset`.)

    As in OCaml, a record whose fields are all floats is a float array
    (tag 254), and a record with a single field declared [@@unboxed] is
    represented by the value of its field."""
    __slots__ = ("names", "mutable", "offset", "float", "unboxed",
                 "type_paths", "env")

    def __init__(self, field_decls, offset=0, unboxed=False):
        self.type_paths = [f.type_path for f in field_decls]
        self.env = None             # where the field types are looked up
        self.names = [f.name for f in field_decls]
        self.mutable = [f.mutable for f in field_decls]
        self.offset = offset
        self.float = offset == 0 and all(f.is_float for f in field_decls)
        self.unboxed = unboxed

    def field_type(self, name):
        """The TypeInfo of the type of a field, if known (else None)."""
        path = self.type_paths[self.names.index(name.rpartition(".")[2])]
        if path is None or self.env is None:
            return None
        try:
            t = self.env.lookup_in(TYPE, ".".join(path))
        except OCamlError:
            return None
        return None if t is None else t.resolve()

    def index(self, name):
        """The index of the field `name` (possibly qualified: "M.f") in the
        block."""
        name = name.rpartition(".")[2]
        try:
            return self.names.index(name) + self.offset
        except ValueError:
            raise OCamlError("no field %s in this record" % name) from None


class Field:
    """A record field: its record type and position."""
    __slots__ = ("record", "index")

    def __init__(self, record, index):
        self.record = record
        self.index = index


class TypeInfo:
    """What we know of a type t (in the TYPE namespace): its constructors,
    if it is a variant type (to disambiguate constructor names); for `#t`
    patterns, the polymorphic variant tags it has directly, and the types it
    includes or is an abbreviation of (paths looked up in `env`)."""
    __slots__ = ("constructors", "tags", "includes", "env", "names", "name")

    def __init__(self, constructors, tags, includes, env, name=None):
        self.name = name
        self.constructors = constructors    # name -> Constructor
        self.tags = tags
        self.includes = includes
        self.env = env
        self.names = None

    def constructor_names(self):
        """The names of its constructors (a frozenset; once declared)."""
        if self.names is None:
            self.names = frozenset(self.constructors)
        return self.names

    def resolve(self):
        """The type itself, or the one it abbreviates."""
        t, seen = self, set()
        while not t.constructors and len(t.includes) == 1 and not t.tags \
                and id(t) not in seen:
            seen.add(id(t))
            try:
                u = t.env.lookup_in(TYPE, ".".join(t.includes[0]))
            except OCamlError:
                return t
            if u is None:
                return t
            t = u
        return t

    def all_tags(self, seen=None):
        """The hashes of all the tags of the type."""
        result = {hash_variant(tag) for tag in self.tags}
        for names in self.includes:
            t = self.env.lookup_in(TYPE, ".".join(names))
            if t is not None and t not in (seen or ()):
                result |= t.all_tags((seen or set()) | {self})
        return result


def declare_types(decls, env, path=None):
    """Bring the constructors and fields of type declarations in scope;
    return the new environment. `path`: that of the structure declaring
    them (e.g. "Clflags.Compiler_pass"), if known."""
    # (the path of the types in their unit, e.g. "Compiler_pass.t")
    prefix = "" if path is None or "." not in path else \
        path.partition(".")[2] + "."
    vars = {}
    new_env = Env(vars, env)
    for decl in decls:
        # (types can be recursive: paths are looked up in the new env)
        tags, includes = decl.variant or ([], [])
        info = TypeInfo({}, tags, includes, new_env, prefix + decl.name)
        vars[TYPE + decl.name] = info
        if decl.constructors is not None:
            constant_tag = block_tag = 0
            for c in decl.constructors:
                if c.arity == 0:
                    tag, constant_tag = constant_tag, constant_tag + 1
                else:
                    tag, block_tag = block_tag, block_tag + 1
                unboxed = (decl.unboxed and len(decl.constructors) == 1
                           and c.arity == 1)
                record = inline_record(c, 0, vars, unboxed)
                constructor = Constructor(c.name, tag, c.arity, record,
                                          unboxed=unboxed)
                constructor.type_info = info
                constructor.arg_types = c.arg_types
                constructor.env = new_env
                if decl.file is not None:
                    constructor.origin = os.path.splitext(decl.file)[0]
                info.constructors[c.name] = constructor
                vars[CONSTRUCTOR + c.name] = constructor
                ALL_CONSTRUCTORS.setdefault(c.name, []).append(constructor)
        if decl.fields is not None:
            record = RecordType(decl.fields,
                                unboxed=decl.unboxed and len(decl.fields) == 1)
            record.env = new_env
            for name in record.names:
                field = Field(record, record.index(name))
                vars[FIELD + name] = field
                ALL_FIELDS.setdefault(name, []).append(field)
    return new_env


def inline_record(decl, offset, vars, unboxed=False):
    """The RecordType of the inline record argument of the constructor
    declaration `decl`, if it has one (else None). Its fields are added to
    `vars`.
    TODO: in OCaml, the fields of an inline record are not in scope;
    resolving `r.x` then needs type information."""
    if decl.record is None:
        return None
    record = RecordType(decl.record, offset, unboxed)
    for name in record.names:
        vars[FIELD + name] = Field(record, record.index(name))
    return record


def declare_extension_constructors(decls, env, path):
    """Exceptions and `type t += ...`: each constructor gets a fresh slot,
    named after its full path (e.g. "Foo.Not_here") if `path` is given (as
    for items of a structure), else after its name (as for `let
    exception`). Returns the new environment."""
    vars = {}
    for decl in decls:
        name = decl.name if path is None else path + "." + decl.name
        record = inline_record(decl, 1, vars)
        c = Constructor(decl.name, 0, decl.arity, record,
                        exception_slot(name))
        vars[CONSTRUCTOR + decl.name] = vars[EXCEPTION + decl.name] = c
    return Env(vars, env)


PREDEFINED_CONSTRUCTORS = [
    Constructor("false", 0, 0), Constructor("true", 1, 0),
    Constructor("()", 0, 0),
    Constructor("[]", 0, 0), Constructor("::", 0, 2),
    Constructor("None", 0, 0), Constructor("Some", 0, 1),
] + [
    Constructor(name, 0, arity, slot=PREDEFINED_SLOTS[name])
    for name, arity in PREDEFINED_EXCEPTIONS
]


def predefined_env(units):
    """The initial environment of a program linked with the real standard
    library: just the predefined constructors (Predef in the compiler),
    then the compilation units."""
    vars = {}
    for c in PREDEFINED_CONSTRUCTORS:
        vars[CONSTRUCTOR + c.name] = c
    return Env(vars, Env(units, None))


def initial_env(units=None):
    """The initial environment: predefined constructors and the (temporary)
    prelude. `units`, if given, is the dict of the compilation units loaded
    so far (see driver.py): they are looked up after everything else."""
    vars = {}
    for name, value in prims.prelude().items():
        if name[0].isupper():
            # e.g. "Array.get": component `get` of module Array
            module, name = name.split(".")
            vars.setdefault(MODULE + module, Module({})).vars[name] = value
        else:
            vars[name] = value
    for c in PREDEFINED_CONSTRUCTORS:
        vars[CONSTRUCTOR + c.name] = c
    vars[CONSTRUCTOR + "Exit"] = Constructor("Exit", 0, 0,
                                             slot=prims.EXIT_SLOT)
    vars[MODULE + "Lazy"].vars[CONSTRUCTOR + "Undefined"] = Constructor(
        "Undefined", 0, 0, slot=prims.UNDEFINED_SLOT)
    # type 'a ref = { mutable contents : 'a }
    ref = RecordType([S.FieldDecl("contents", True)])
    vars[FIELD + "contents"] = Field(ref, 0)
    return Env(vars, None if units is None else Env(units, None))


def match_failure(loc):
    return location_exception("Match_failure", loc)


def exception_value(e):
    """The OCaml exception value for a Python exception caught while
    evaluating OCaml code: an OCamlException, or a RecursionError, which
    is OCaml's Stack_overflow."""
    if type(e) is RecursionError:
        return PREDEFINED_SLOTS["Stack_overflow"]
    return e.value


def eval_expr(expr, env):
    """The value of the expression `expr` in the environment `env`. Tail
    positions (the body of a let, the branches of an if or a match, the
    call to a function...) loop instead of recursing. Cases are tested by
    decreasing frequency."""
    while True:
        t = type(expr)

        if t is S.Var:
            if expr.path is None:
                v = env.lookup(expr.name)
            else:
                v = lookup_component(env.module_path(expr.path), "",
                                     expr.name)
            return location_value(v.kind, expr.loc) \
                if type(v) is LocPrim else v

        elif t is S.Apply:
            func, args, labels = expr.func, expr.args, expr.labels
            if RECENT_CALLS is not None and type(func) is S.Var:
                RECENT_CALLS.append((func, env))
            special = type(func) is S.Var and func.name in SPECIAL_NAMES
            op = special and lazy_operator(func, args, env)
            if op:
                # e1 && e2, e1 || e2: the second operand is in tail
                # position, and only evaluated if needed.
                is_and = op == "%sequand"
                if bool(eval_expr(args[0], env)) != is_and:
                    return 1 - is_and
                expr = args[1]
                continue
            if special and labels is None and \
                    is_apply_operator(func, args, env):
                # x |> f and f @@ x are compiled as f x by ocamlc: x is
                # evaluated first, then f.
                x, f = args if func.name == "|>" else reversed(args)
                values = [eval_expr(x, env)]
                f = eval_expr(f, env)
                assignment = None
            elif labels is None:
                if len(args) == 1:
                    values = [eval_expr(args[0], env)]
                elif len(args) == 2:
                    second = eval_expr(args[1], env)
                    values = [eval_expr(args[0], env), second]
                else:
                    values = eval_right_to_left(args, env)
                f = eval_expr(func, env)
                assignment = None
            else:
                f, values, assignment = eval_labelled_args(func, args,
                                                           labels, env)
            # Fast path: a primitive with all its arguments
            if type(f) is Prim and labels is None and not f.args and \
                    len(values) == f.arity:
                return f.fn(*values)
            # Apply all but the last call; the last one is a tail call.
            call_env = None
            arg_exprs = args if labels is not None else None
            while type(f) is Closure:
                if labels is None and f.filled is None and \
                        not f.labelled and len(values) == len(f.params):
                    # Fast path: exactly its arguments, no labels
                    call_env, body = bind_params(f, values), f.body
                    values = []
                    break
                call_env, body, values, labels = saturate(
                    f, values, labels, assignment, arg_exprs)
                assignment = arg_exprs = None
                if call_env is None:
                    f = body            # partial application
                    break
                if not values:
                    break
                f = eval_expr(body, call_env)
            if type(f) is Closure and call_env is not None and not values:
                env, expr = call_env, body
            elif values:
                return apply(f, values, labels)
            else:
                return f

        elif t is S.Const:
            return expr.value

        elif t is S.Construct:
            arg = expr.arg
            hint = None if expr.annot is None else \
                annotation_hint(expr.annot, env)
            c = node_constructor(expr, arg, hint, env, expr.where)
            if c.unboxed and c.record is None and arg is not None:
                expr = arg              # the value is the argument
                continue
            return construct(c, arg, env, expr.where, expr)

        elif t is S.Field:
            e, name = expr.expr, expr.name
            r = eval_expr(e, env)
            if type(r) is Block and r.rtype is not None and \
                    name.rpartition(".")[2] in r.rtype.names:
                return r.fields[r.rtype.index(name)]
            field = env.field(name, len(r.fields) if type(r) is Block
                              else None)
            if field.record.unboxed:
                return r
            if field.index >= len(r.fields):
                candidates = ALL_FIELDS.get(name.rpartition(".")[2], [])
                raise located_error(OCamlError(
                    "field %s: no record type with this field has %d "
                    "fields (candidates: %s)" % (name, len(r.fields), ", ".join(
                        "{%s}" % "; ".join(x.record.names)
                        for x in candidates))), expr.where)
            return r.fields[field.index]

        elif t is S.Let:
            env = eval_let(expr.rec, expr.bindings, env, expr.loc)
            expr = expr.body

        elif t is S.Match:
            if expr.exn_cases is None:
                scrutinee = expr.scrutinee
                if type(scrutinee) is S.Tuple:
                    # match (e1, ..., en) with ...: ocamlc evaluates the
                    # components left to right (Matching.for_multiple_match;
                    # with exception cases, right to left, as tuples)
                    value = Block(0, [eval_expr(e, env)
                                      for e in scrutinee.items])
                else:
                    value = eval_expr(scrutinee, env)
            else:
                # match ... with exception p -> ...: only exceptions
                # raised by the scrutinee are caught.
                try:
                    value = eval_expr(expr.scrutinee, env)
                except (OCamlException, RecursionError) as e:
                    found = select_case(expr.exn_cases,
                                        exception_value(e), env)
                    if found is None:
                        raise
                    env, expr = found
                    continue
            found = select_case(expr.cases, value, env)
            if found is None:
                raise match_failure(expr.loc)
            env, expr = found

        elif t is S.If:
            if eval_expr(expr.cond, env):
                expr = expr.then_
            elif expr.else_ is not None:
                expr = expr.else_
            else:
                return 0

        elif t is S.Sequence:
            eval_expr(expr.first, env)
            expr = expr.second

        elif t is S.Tuple:
            shared = expr.shared
            if shared:
                return shared
            values = eval_right_to_left(expr.items, env)
            block = Block(0, values)
            if shared is None:
                expr.shared = block if all(
                    is_static(e, v) for e, v in zip(expr.items, values)) \
                    else False
            return block

        elif t is S.Fun:
            return Closure(expr.params, expr.body, env)

        elif t is S.Record:
            fields, base = expr.fields, expr.base
            if base is None:
                shared = expr.shared
                if shared:
                    return shared
                names = [name for name, _ in fields]
                record = env.record_type(names, True)
                value = eval_record(expr, env, record, 0)
                if shared is None:
                    expr.shared = value if static_record(
                        expr, record, value) else False
                return value
            # { base with ... }: the base is evaluated first; its
            # record type is that of the result
            b = eval_expr(base, env)
            names = [name for name, _ in fields]
            if type(b) is Block and b.rtype is not None and all(
                    n.rpartition(".")[2] in b.rtype.names
                    for n in names):
                record = b.rtype
            else:
                record = env.record_type(
                    names, False,
                    len(b.fields) if type(b) is Block else None)
            return eval_record(expr, env, record, 0, b)

        elif t is S.Variant:
            tag, arg = expr.tag, expr.arg
            if arg is None:
                return hash_variant(tag)
            shared = expr.shared
            if shared:
                return shared
            v = eval_expr(arg, env)
            block = Block(0, [hash_variant(tag), v])
            if shared is None:
                expr.shared = block if is_static(arg, v) else False
            return block

        elif t is S.SetField:
            e, name, value = expr.expr, expr.name, expr.value
            v = eval_expr(value, env)
            r = eval_expr(e, env)
            if r.rtype is not None and \
                    name.rpartition(".")[2] in r.rtype.names:
                r.fields[r.rtype.index(name)] = v
            else:
                r.fields[env.field(name, len(r.fields)).index] = v
            return 0

        elif t is S.Object:
            # As built by CamlinternalOO: [methods; id; variables...]
            # (there are no methods)
            values = [eval_expr(v, env) for v in expr.vals]
            return Block(OBJECT_TAG, [0, fresh_oo_id()] + values)

        elif t is S.ExtensionConstructor:
            return env.constructor(expr.name).slot

        elif t is S.AtomicLoc:
            return Block(0, [eval_expr(expr.expr, env),
                             env.field(expr.field).index])

        elif t is S.Array:
            return make_array(eval_right_to_left(expr.items, env))

        elif t is S.While:
            while eval_expr(expr.cond, env):
                eval_expr(expr.body, env)
            return 0

        elif t is S.For:
            # the bounds are evaluated left to right (as in ocamlc)
            start = eval_expr(expr.start, env)
            stop = eval_expr(expr.stop, env)
            indices = (range(start, stop + 1) if expr.upward
                       else range(start, stop - 1, -1))
            var, body = expr.var, expr.body
            for i in indices:
                eval_expr(body, Env({var: i}, env) if var else env)
            return 0

        elif t is S.Assert:
            # `assert false` always raises (even with -noassert)
            if not eval_expr(expr.cond, env):
                raise location_exception("Assert_failure", expr.keyword_loc)
            return 0

        elif t is S.Lazy:
            return eval_lazy(expr.expr, env)

        elif t is S.Try:
            try:
                return eval_expr(expr.body, env)
            except (OCamlException, RecursionError) as e:
                found = select_case(expr.cases, exception_value(e), env)
                if found is None:
                    raise
            env, expr = found

        elif t is S.LetModule:
            # Exceptions in a `let module` are not qualified by a path.
            module = eval_module_expr(expr.mexpr, env, None)
            env = Env({MODULE + expr.name: module}, env)
            expr = expr.body

        elif t is S.Pack:
            return eval_module_expr(expr.mexpr, env, None)

        elif t is S.LetOpen:
            env = Env(eval_module_expr(expr.mexpr, env, None).vars, env)
            expr = expr.body

        elif t is S.LetException:
            env = declare_extension_constructors([expr.decl], env, None)
            expr = expr.body

        else:
            raise OCamlError("cannot evaluate %r" % (expr,))


def eval_lazy(e, env):
    """`lazy e`. As in the compiler (Translcore, Typeopt.
    classify_lazy_argument), no thunk is created when `e` needs no
    computation: constants and functions are their own lazy value, and
    identifiers too, unless their value is a float or a lazy value (then
    they are wrapped in a Forward block). The compiler decides this last
    case from the type of the identifier, we do from its value."""
    if type(e) is S.Const:
        v = e.value
        return Block(FORWARD_TAG, [v]) if type(v) is float else v
    if type(e) is S.Fun or type(e) is S.Construct and e.arg is None:
        return eval_expr(e, env)
    if type(e) is S.Var:
        v = eval_expr(e, env)
        if type(v) is float or (type(v) is Block and v.tag in (
                LAZY_TAG, FORWARD_TAG, FORCING_TAG)):
            return Block(FORWARD_TAG, [v])
        return v
    unit_param = S.Param("", False, S.PConstruct("()", None))
    return Block(LAZY_TAG, [Closure([unit_param], e, env)])


def select_case(cases, value, env):
    """The first case whose pattern matches `value` (and whose guard is
    true): returns the environment and expression to evaluate next, or None
    if there is no such case."""
    for c in cases:
        vars = {}
        if match_pattern(c.pat, value, vars, env):
            case_env = Env(vars, env)
            if c.guard is None or eval_expr(c.guard, case_env):
                return case_env, c.body
    return None


class ResolvedConstructor:
    """What the constructor of a Construct or PConstruct node was resolved
    to, for each hint (see Env.constructor): it is the same as long as the
    constructor in scope and the candidates (with that name) are."""
    __slots__ = ("key", "short", "arity", "entries")

    def __init__(self, name, arg):
        self.key = None if "." in name else CONSTRUCTOR + name
        self.short = name.rpartition(".")[2]
        self.arity = written_arity(arg)
        self.entries = {}       # hint -> (in scope, candidates, result)


def check_with_oracle(name, where, result):
    """The constructor the oracle gives for `name` at `where`, if any (see
    ORACLE); logs the hint that would fix the resolution `result` if it
    has another representation."""
    try:
        x, hint = hinted_constructor(ORACLE, name, where)
    except OCamlError as e:
        with open(ORACLE_LOG, "a") as f:
            f.write("# %s:%d:%d: %s\n" % (where[0], where[1], where[2], e))
        x = None
    if x is None:
        if result is None:
            raise located_error(OCamlError("constructor %s: not found, "
                                           "and not in the oracle" % name),
                                where)
        return result
    if result is None or (result.tag, result.arity, result.slot) != \
            (x.tag, x.arity, x.slot):
        with open(ORACLE_LOG, "a") as f:
            f.write(hint + "\n")
    return x


def annotation_hint(path, env):
    """The hint (see Env.constructor) given by a type annotation: the names
    of the constructors of the type `path`, if it is a variant type."""
    try:
        t = env.lookup_in(TYPE, ".".join(path))
    except OCamlError:
        return None
    if t is None:
        return None
    t = t.resolve()
    return t.constructor_names() if t.constructors else None


def node_constructor(node, arg, hint, env, where):
    """The constructor of the Construct or PConstruct `node` (with the
    argument `arg`), as Env.constructor."""
    cache = node.cache
    if cache is None:
        cache = node.cache = ResolvedConstructor(node.name, arg)
    try:
        if cache.key is not None:
            c = env.lookup(cache.key)
        else:
            c = env.lookup_in(CONSTRUCTOR, node.name)
    except OCamlError:
        c = None
    candidates = len(ALL_CONSTRUCTORS.get(cache.short, ()))
    entry = cache.entries.get(hint)
    if entry is not None and entry[0] is c and entry[1] == candidates:
        return entry[2]
    try:
        result = env.resolve_constructor(node.name, c, hint, cache.arity,
                                         where)
    except OCamlError as e:
        if not ORACLE:
            raise located_error(e, where) from None
        result = None
    if ORACLE:
        result = check_with_oracle(node.name, where, result)
    cache.entries[hint] = (c, candidates, result)
    return result


def is_static(e, v):
    """Is the expression e, whose value is v, a constant? As ocamlc
    compiles them (Translcore), constructors (but extension constructors),
    tuples, polymorphic variants and immutable records whose arguments are
    constants are constants: the same block each time they are evaluated
    (this matters for Marshal, which shares physically equal values). The
    nodes of such expressions keep their value (`shared`)."""
    t = type(e)
    if t is S.Const:
        return True
    if t is S.Construct or t is S.Variant:
        return (e.arg is None and type(v) is int) or e.shared is v
    if t is S.Tuple or t is S.Record:
        return e.shared is v
    return False


def static_record(e, record, value):
    """Is the record expression e (without base), whose value is `value`,
    of type `record`, a constant (see is_static)?"""
    if e.base is not None or any(record.mutable) or record.unboxed or \
            record.offset:
        return False
    return all(is_static(f, value.fields[record.index(name)])
               for name, f in e.fields)


def construct(c, arg, env, where=None, node=None):
    """The value of the constructor c applied to the expression arg
    (`where`: the location, for errors; `node`: the Construct expression,
    if any, see is_static)."""
    if node is not None:
        shared = node.shared
        if shared:
            return shared
        value = construct_value(c, arg, env, where)
        if shared is None:
            node.shared = value if c.slot is None and not c.unboxed and (
                arg is None or
                (static_record(arg, c.record, value)
                 if c.record is not None else
                 is_static(arg, value.fields[0]) if c.arity == 1 else
                 all(is_static(e, v)
                     for e, v in zip(arg.items, value.fields)))) else False
        return value
    return construct_value(c, arg, env, where)


def construct_value(c, arg, env, where):
    if c.arity == 0:
        return c.tag if c.slot is None else c.slot
    if arg is None:
        raise located_error(OCamlError(
            "constructor %s used without its argument (wrong constructor of "
            "that name?)" % c.name), where)
    if c.unboxed and c.record is None:
        return eval_expr(arg, env)
    if c.record is not None:
        if type(arg) is not S.Record:
            raise OCamlError("constructor %s expects a record" % c.name)
        block = eval_record(arg, env, c.record, c.tag)
        if c.slot is not None:
            block.fields[0] = c.slot
        return block
    if c.arity == 1:
        args = [eval_argument(c, 0, arg, env)]
    elif type(arg) is not S.Tuple or len(arg.items) != c.arity:
        raise OCamlError("constructor %s expects %d arguments"
                         % (c.name, c.arity))
    else:
        args = [None] * c.arity
        for i in range(c.arity - 1, -1, -1):
            args[i] = eval_argument(c, i, arg.items[i], env)
    if c.slot is not None:
        return Block(0, [c.slot] + args)
    return Block(c.tag, args)


def argument_type(c, i):
    """The TypeInfo of the type of the i-th argument of the constructor c,
    if known (else None)."""
    if not c.arg_types or c.arg_types[i] is None or c.env is None:
        return None
    try:
        t = c.env.lookup_in(TYPE, ".".join(c.arg_types[i]))
    except OCamlError:
        return None
    return None if t is None else t.resolve()


def eval_argument(c, i, e, env):
    """The value of the i-th argument of the constructor c. A constructor
    there has the type of the argument (type-directed disambiguation)."""
    if type(e) is S.Construct and e.annot is None:
        t = argument_type(c, i)
        if t is not None:
            c = node_constructor(e, e.arg, t, env, e.where)
            return construct(c, e.arg, env, e.where, e)
    return eval_expr(e, env)


def eval_field(record, name, e, env):
    """The value of the field `name` of a record expression. A constructor
    there has the type of the field (type-directed disambiguation)."""
    if type(e) is S.Construct and e.annot is None:
        t = record.field_type(name)
        if t is not None:
            return construct(node_constructor(e, e.arg, t, env, e.where),
                             e.arg, env, e.where, e)
    return eval_expr(e, env)


def eval_record(record_expr, env, record, tag, base=None):
    """Evaluate `{ f1 = e1; ... }` or `{ base with f1 = e1; ... }` for the
    given RecordType, as a block with the given tag. The value of the base,
    if any, may be given (already evaluated).

    As in ocamlc, the base is evaluated first, then the fields in reverse
    order of the type definition (whatever their order in the source)."""
    if record_expr.base is not None and base is None:
        base = eval_expr(record_expr.base, env)
    if record.unboxed:
        # a single field: the record is its value
        name, e = record_expr.fields[0]
        return eval_field(record, name, e, env)
    if record_expr.base is None:
        if len(record_expr.fields) != len(record.names):
            raise OCamlError("some record fields are undefined")
        fields = [None] * (record.offset + len(record.names))
    else:
        fields = list(base.fields)
    by_index = sorted((record.index(name), name, e)
                      for name, e in record_expr.fields)
    for i, name, e in reversed(by_index):
        fields[i] = eval_field(record, name, e, env)
    if record.float and tag == 0:
        tag = DOUBLE_ARRAY_TAG
    block = Block(tag, fields)
    block.rtype = record
    return block


def eval_right_to_left(exprs, env):
    """Evaluate a list of expressions, last first; return their values."""
    values = [None] * len(exprs)
    for i in range(len(exprs) - 1, -1, -1):
        values[i] = eval_expr(exprs[i], env)
    return values


def is_apply_operator(func, args, env):
    """Is this a full application of %revapply (|>) or %apply (@@)?"""
    if type(func) is not S.Var or len(args) != 2 or \
            func.name not in ("|>", "@@"):
        return False
    f = eval_expr(func, env)
    return (type(f) is Prim and not f.args
            and f.name == ("%revapply" if func.name == "|>" else "%apply"))


LOCATION_VALUES = {}


def location_value(kind, loc):
    """The value of __LOC__ and the like at location `loc` (as computed
    by Translprim.lambda_of_loc): a constant (see is_static), the same
    value each time."""
    key = (kind, loc)
    if key not in LOCATION_VALUES:
        LOCATION_VALUES[key] = compute_location_value(kind, loc)
    return LOCATION_VALUES[key]


def compute_location_value(kind, loc):
    file, line, start, end = loc
    if kind == "FILE":
        return ocaml_string(file)
    if kind == "LINE":
        return line
    if kind == "LOC":
        return ocaml_string('File "%s", line %d, characters %d-%d'
                            % (file, line, start, end))
    if kind == "POS":
        return Block(0, [ocaml_string(file), line, start, end])
    if kind == "MODULE":
        name = os.path.basename(file).split(".")[0]
        return ocaml_string(name[:1].upper() + name[1:])
    raise OCamlError("unsupported primitive %%loc_%s" % kind)


LAZY_OPERATOR_NAMES = {"&&", "||", "&", "or"}
# The names of operators that may need special evaluation in an application
SPECIAL_NAMES = LAZY_OPERATOR_NAMES | {"|>", "@@"}


def lazy_operator(func, args, env):
    """If this is a full application of && or ||, return "%sequand" or
    "%sequor"; otherwise None.

    TODO (step 12): in OCaml, only a direct use of the identifier bound by
    the `external` declaration is lazy; `let ( &&& ) = ( && )` is strict.
    """
    if (type(func) is not S.Var or len(args) != 2
            or func.name not in LAZY_OPERATOR_NAMES):
        return None
    f = eval_expr(func, env)
    if type(f) is Prim and not f.args and f.name in ("%sequand", "%sequor"):
        return f.name
    return None


# -- Function application -----------------------------------------------------
#
# Labelled and optional arguments are matched with parameters at run time,
# following what the type checker does at compile time (collect_apply_args
# in typing/typecore.ml), with the parameters of the closure being applied
# standing for the type of the function:
#
#   - each parameter, in order, takes the first argument with its label
#     (the first unlabelled argument for an unlabelled parameter); `~l:e`
#     given for an optional parameter `?l` is passed as `Some e`;
#   - an optional parameter without an argument is "eliminated" (gets None)
#     if an unlabelled argument remains to be matched at that point;
#   - other parameters without an argument stay missing: the result is a
#     partial application;
#   - arguments not matched by any parameter are for the result of the
#     function;
#   - as an exception, if all arguments are unlabelled and there are at
#     least as many of them as (non-optional) parameters, at least one of
#     which is labelled, labels are ignored: arguments are matched in order,
#     and optional parameters are eliminated.

ELIMINATED = object()       # an optional parameter that gets None

SOME_CONSTANTS = {}         # id of an expression -> (it, Some its value)


def some(e, v):
    """`Some v`, for an argument `~l:e` (of value v) given for an optional
    parameter `?l`: the type checker wraps it in `Some`, which is a
    constant if e is (see is_static), the same value each time."""
    if e is None or not is_static(e, v):
        return Block(0, [v])
    entry = SOME_CONSTANTS.get(id(e))
    if entry is None or entry[0] is not e:
        entry = SOME_CONSTANTS[id(e)] = (e, Block(0, [v]))
    return entry[1]


def label_name(label):
    """"~l" or "?l" -> "l"; "" -> ""."""
    return label[1:]


def assign(params, filled, labels):
    """Match arguments (given by their labels) with the parameters of a
    closure (those still missing, if `filled` is not None). Returns a dict
    mapping parameter indices to argument indices (or ELIMINATED), and the
    list of the indices of the arguments left over, in order."""
    missing = [i for i in range(len(params))
               if filled is None or filled[i] is MISSING]
    remaining = list(range(len(labels)))
    assignment = {}
    ignore_labels = (
        all(label == "" for label in labels)
        and any(params[i].label and not params[i].optional for i in missing)
        and len(labels) >= sum(not params[i].optional for i in missing))
    for i in missing:
        if not remaining:
            break
        p = params[i]
        if ignore_labels:
            if p.optional:
                assignment[i] = ELIMINATED
            else:
                assignment[i] = remaining.pop(0)
            continue
        for j in remaining:
            if label_name(labels[j]) == p.label:
                assignment[i] = j
                remaining.remove(j)
                break
        else:
            if p.optional and any(labels[j] == "" for j in remaining):
                assignment[i] = ELIMINATED
    return assignment, remaining


def eval_labelled_args(func, args, labels, env):
    """Evaluate the function and the arguments of an application with
    labels. Returns the function, the values of the arguments, and their
    assignment to the parameters of the function (if it is a closure), or
    None.

    As in ocamlc, arguments are evaluated right to left in the order of the
    parameters they are matched with (whatever their order in the source),
    after the arguments that are for the result of the function. To know
    that order, the function is evaluated first, if this has no side effect
    (it is a variable); otherwise, the arguments are evaluated right to left
    in the order of the source, then the function."""
    values = [None] * len(args)
    if type(func) is S.Var:
        f = eval_expr(func, env)
        if type(f) is Closure:
            assignment, leftover = assign(f.params, f.filled, labels)
            matched = [assignment[i] for i in sorted(assignment)
                       if assignment[i] is not ELIMINATED]
            order = list(reversed(leftover)) + list(reversed(matched))
            for j in order:
                values[j] = eval_expr(args[j], env)
            return f, values, assignment
        return f, eval_right_to_left(args, env), None
    values = eval_right_to_left(args, env)
    return eval_expr(func, env), values, None


def saturate(f, values, labels, assignment=None, exprs=None):
    """Give arguments to the closure `f`. If all its parameters then have an
    argument, returns the environment and body to evaluate, and the
    arguments left over for the result (values, labels); otherwise returns
    (None, partially applied closure, [], None). `assignment` is the result
    of `assign` for these arguments if already known; `exprs`, the
    expressions of the arguments, if known (see some)."""
    params = f.params
    n = len(params)
    if f.filled is None and labels is None and not f.labelled:
        # Fast path: no labels
        if len(values) < n:
            filled = values + [MISSING] * (n - len(values))
            return None, Closure(params, f.body, f.env, filled), [], None
        return bind_params(f, values[:n]), f.body, values[n:], None
    if labels is None:
        labels = [""] * len(values)
    if assignment is None:
        assignment, leftover = assign(params, f.filled, labels)
    else:
        used = set(assignment.values())
        leftover = [j for j in range(len(values)) if j not in used]
    filled = list(f.filled) if f.filled is not None else [MISSING] * n
    for i, j in assignment.items():
        if j is ELIMINATED:
            filled[i] = 0                               # None
        elif params[i].optional and labels[j].startswith("~"):
            filled[i] = some(exprs and exprs[j], values[j])
        else:
            filled[i] = values[j]
    rest = list(f.pending or []) + [(labels[j], values[j]) for j in leftover]
    if any(v is MISSING for v in filled):
        return None, Closure(params, f.body, f.env, filled, rest), [], None
    rest_labels = [label for label, _ in rest]
    rest_values = [v for _, v in rest]
    if all(label == "" for label in rest_labels):
        rest_labels = None
    return bind_params(f, filled), f.body, rest_values, rest_labels


def apply(f, values, labels=None):
    """Apply the function value `f` to a list of values (with their labels,
    see Apply in syntax.py)."""
    while True:
        if type(f) is Closure:
            if labels is None and f.filled is None and not f.labelled and \
                    len(values) == len(f.params):
                return eval_expr(f.body, bind_params(f, values))
            call_env, body, values, labels = saturate(f, values, labels)
            if call_env is None:
                return body                 # partial application
            result = eval_expr(body, call_env)
        elif type(f) is Prim:
            if labels is not None:
                raise OCamlError("labelled arguments for primitive %s"
                                 % f.name)
            values = list(f.args) + values
            if len(values) < f.arity:
                return Prim(f.name, f.arity, f.fn, tuple(values))
            result = f.fn(*values[:f.arity])
            values = values[f.arity:]
        else:
            raise OCamlError("applying a non-function value %r" % (f,))
        if not values:
            return result
        f = result


def bind_params(closure, values):
    """The environment in which to evaluate the body of `closure`, with its
    parameters bound to `values` (one per parameter). Default values of
    optional parameters are computed here, in order, in the environment of
    the previous parameters."""
    vars = {}
    env = Env(vars, closure.env)
    for p, value in zip(closure.params, values):
        if type(p.pat) is S.PVar and p.default is None:
            vars[p.pat.name] = value
            continue
        if p.default is not None:
            value = (eval_expr(p.default, env) if value == 0
                     else value.fields[0])
        if not match_pattern(p.pat, value, vars, env):
            raise match_failure(p.pat.loc)
    return env


# -- Patterns -----------------------------------------------------------------

def match_pattern(pat, value, vars, env, t=None):
    """Match `value` against `pat`, adding the variables it binds to the dict
    `vars`. Constructors and fields are looked up in `env`. Returns whether
    it matched. `t`: the TypeInfo of the type of the value, if known (from
    the declaration of a constructor argument or record field): for a
    constructor pattern without siblings, the constructors of t are its
    siblings (see Env.constructor)."""
    kind = type(pat)        # (cases by decreasing frequency)
    if kind is S.PVar:
        vars[pat.name] = value
        return True
    elif kind is S.PAny:
        return True
    elif kind is S.PConstruct:
        name, arg = pat.name, pat.arg
        hint = pat.siblings
        if pat.annot is not None:
            hint = annotation_hint(pat.annot, env) or hint
        elif hint is None and t is not None and t.constructors:
            hint = t.constructor_names()
        c = node_constructor(pat, arg, hint, env, pat.where)
        if type(value) is bytearray and c.name == "Format" and \
                c.arity == 2:
            value = string_to_format(value, c)
        if c.unboxed:
            if c.record is not None and type(arg) is S.PRecord:
                return match_record(arg, value, vars, env, c.record)
            return match_pattern(arg, value, vars, env)
        if c.slot is None:
            if c.arity == 0:
                return type(value) is int and value == c.tag
            if type(value) is not Block or value.tag != c.tag:
                return False
            args = value.fields
        else:
            if c.arity == 0:
                return value is c.slot
            if (type(value) is not Block or value.tag != 0
                    or value.fields[0] is not c.slot):
                return False
            args = value.fields[1:]
        if c.record is not None:
            if type(arg) is S.PRecord:
                if record_size(c.record) != len(value.fields):
                    raise located_error(OCamlError(
                        "constructor %s: its inline record has %d "
                        "fields, not %d (wrong constructor?)"
                        % (name, record_size(c.record),
                           len(value.fields))), pat.loc)
                return match_record(arg, value, vars, env, c.record)
            # C r: r is the block itself (or C _)
            return match_pattern(arg, value, vars, env)
        if c.arity == 1:
            return match_pattern(arg, args[0], vars, env,
                                 argument_type(c, 0))
        if type(arg) is S.PAny:         # C _ for any number of args
            return True
        if type(arg) is not S.PTuple or len(arg.items) != c.arity:
            raise OCamlError("constructor %s expects %d arguments"
                             % (name, c.arity))
        return all(match_pattern(p, v, vars, env, argument_type(c, i))
                   for i, (p, v) in enumerate(zip(arg.items, args)))
    elif kind is S.PConst:
        const = pat.value
        return type(value) is type(const) and value == const
    elif kind is S.PTuple:
        return all(match_pattern(p, v, vars, env)
                   for p, v in zip(pat.items, value.fields))
    elif kind is S.PRecord:
        names = [name for name, _ in pat.fields]
        size = len(value.fields) if type(value) is Block else None
        if size is not None and value.rtype is not None and all(
                n.rpartition(".")[2] in value.rtype.names for n in names):
            return match_record(pat, value, vars, env, value.rtype)
        record = env.record_type(names, exact=False, size=size)
        if size is not None and not record.unboxed and \
                record_size(record) != size:
            raise located_error(OCamlError(
                "record pattern {%s}: no record type of size %d"
                % ("; ".join(names), size)), pat.loc)
        return match_record(pat, value, vars, env, record)
    elif kind is S.PAlias:
        if not match_pattern(pat.pat, value, vars, env):
            return False
        vars[pat.name] = value
        return True
    elif kind is S.POr:
        # Both sides bind the same variables, so bindings left over by
        # a failed attempt on the left are overwritten on the right.
        return (match_pattern(pat.left, value, vars, env)
                or match_pattern(pat.right, value, vars, env))
    elif kind is S.PRange:
        return type(value) is int and pat.low <= value <= pat.high
    elif kind is S.PVariant:
        tag, arg = pat.tag, pat.arg
        h = hash_variant(tag)
        if arg is None:
            return type(value) is int and value == h
        return (type(value) is Block and value.fields[0] == h
                and match_pattern(arg, value.fields[1], vars, env))
    elif kind is S.PArray:
        items = pat.items
        return (type(value) is Block
                and value.tag in (0, DOUBLE_ARRAY_TAG)
                and len(value.fields) == len(items)
                and all(match_pattern(p, v, vars, env)
                        for p, v in zip(items, value.fields)))
    elif kind is S.PLazy:
        return match_pattern(pat.pat, prims.lazy_force(value), vars, env)
    elif kind is S.PLocalOpen:
        module = eval_module_expr(pat.mexpr, env, None)
        return match_pattern(pat.pat, value, vars, Env(module.vars, env))
    elif kind is S.PType:
        names = pat.names
        t = env.lookup_in(TYPE, ".".join(names))
        if t is None:
            raise OCamlError("#%s: not a polymorphic variant type"
                             % ".".join(names))
        tag = value if type(value) is int else value.fields[0]
        return tag in t.all_tags()
    elif kind is S.PUnpack:
        if pat.name is not None:
            vars[MODULE + pat.name] = value
        return True
    raise OCamlError("cannot match pattern %r" % (pat,))


# -- Format strings -------------------------------------------------------------
#
# When the expected type of a string literal is a format type, the type
# checker turns it into a format value `Format (fmt, "...")`
# (CamlinternalFormatBasics), where `fmt` is computed by
# CamlinternalFormat.fmt_ebb_of_string. Without types, we do this when a
# string is matched against the constructor Format, which is how the
# functions using formats (Printf.fprintf, (^^), string_of_format...) take
# them apart.

FORMATS = {}        # id of a string -> (the string, its format value)


def string_to_format(s, constructor):
    entry = FORMATS.get(id(s))
    if entry is not None and entry[0] is s:
        return entry[1]
    if prims.fmt_ebb_of_string is None:
        raise OCamlError("format string without CamlinternalFormat")
    # fmt_ebb_of_string ~legacy_behavior:false s (-strict-formats is the
    # default), which returns Fmt_EBB fmt
    ebb = apply(prims.fmt_ebb_of_string, [Block(0, [0]), s],
                ["?legacy_behavior", ""])
    value = Block(constructor.tag, [ebb.fields[0], s])
    FORMATS[id(s)] = (s, value)
    return value


def match_record(pat, value, vars, env, record):
    """Match a record pattern `{ f1 = p1; ... }` against a block."""
    def match_field(name, p, v):
        # a constructor there has the type of the field
        return match_pattern(p, v, vars, env, record.field_type(name))
    if record.unboxed:
        return all(match_field(name, p, value) for name, p in pat.fields)
    return all(match_field(name, p, value.fields[record.index(name)])
               for name, p in pat.fields)


# -- Let ------------------------------------------------------------------

def eval_let(rec, bindings, env, loc=None):
    """Evaluate the bindings of a `let`; return the extended environment.

    If a pattern does not match, Match_failure is raised with the location
    `loc` of the `let ... in` expression if it has a single binding, and the
    location of the pattern otherwise (as ocamlc does)."""
    vars = {}
    new_env = Env(vars, env)
    if rec:
        # The right-hand sides see the new environment. Functions are
        # created directly. For other values (e.g. `let rec l = 1 :: l`),
        # as in OCaml, a dummy block is bound first, then updated in place
        # with the contents of the actual value.
        for b in bindings:
            if type(b.pat) is not S.PVar:
                raise OCamlError("unsupported `let rec` pattern")
            if type(b.expr) is S.Fun:
                vars[b.pat.name] = Closure(b.expr.params, b.expr.body,
                                           new_env)
            else:
                vars[b.pat.name] = Block(0, [])
        for b in bindings:
            if type(b.expr) is not S.Fun:
                dummy = vars[b.pat.name]
                value = eval_expr(b.expr, new_env)
                if type(value) is Block:
                    dummy.tag, dummy.fields = value.tag, list(value.fields)
                else:
                    vars[b.pat.name] = value
        return new_env
    for b in bindings:
        value = eval_expr(b.expr, env)
        if not match_pattern(b.pat, value, vars, env):
            single = loc is not None and len(bindings) == 1
            raise match_failure(loc if single else b.pat.loc)
    return new_env


# -- Structures -------------------------------------------------------------

def eval_structure(items, env, path=None):
    """Evaluate the items of a structure in turn; return the final
    environment. `path` is the path of the structure (e.g. "Foo" for the
    compilation unit foo.ml), used to name exceptions."""
    return eval_items(items, env, path)[0]


def eval_items(items, env, path):
    """Evaluate the items of a structure in turn; return the final
    environment and the components of the structure (a dict, see Module).
    Everything an item defines is a component, except what `open` brings
    into scope."""
    exports = {}
    for item in items:
        exported = True
        match item:
            case S.SLet(rec, bindings):
                env = eval_let(rec, bindings, env)
            case S.SEval(expr):
                eval_expr(expr, env)
                continue
            case S.SType(decls):
                env = declare_types(decls, env, path)
            case S.SException(decl, None):
                env = declare_extension_constructors([decl], env, path)
            case S.SException(decl, alias):
                c = env.constructor(alias)
                env = Env({CONSTRUCTOR + decl.name: c,
                           EXCEPTION + decl.name: c}, env)
            case S.STypeExtension(decls):
                env = declare_extension_constructors(decls, env, path)
            case S.SExternal(name, params, prim):
                env = Env({name: make_external(prim, params)}, env)
            case S.SModule(name, S.MPath(names)):
                env = Env({MODULE + name: ModuleAlias(names, env)}, env)
            case S.SModule(name, mexpr):
                module = eval_module_expr(mexpr, env, subpath(path, name))
                env = Env({MODULE + name: module}, env)
            case S.SModuleType(name, mtype):
                sig = None if mtype is None else eval_module_type(mtype, env)
                env = Env({MODTYPE + name: sig}, env)
            case S.SRecModules(bindings):
                env = eval_rec_modules(bindings, env, path)
            case S.SOpen(mexpr):
                env = Env(eval_module_expr(mexpr, env, None).vars, env)
                exported = False
            case S.SInclude(mexpr):
                env = Env(eval_module_expr(mexpr, env, None).vars, env)
            case _:
                raise OCamlError("cannot evaluate %r" % (item,))
        if exported:
            exports.update(env.vars)
        if env.cache is None and env.parent is not None:
            env.cache = {}
    return env, exports


def make_external(prim, params):
    """The value of `external name : type = "prim"`, where the type has the
    given parameters ((label, optional) pairs)."""
    if not params:
        if prim.startswith("%loc_"):
            return LocPrim(prim[len("%loc_"):])
        # e.g. `external argv : string array = "%sys_argv"`: ocamlc
        # compiles each use as a call with argument (), which here always
        # gives the same value.
        return prims.lookup_primitive(prim, 1).fn(0)
    p = prims.lookup_primitive(prim, len(params))
    if all(label == "" for label, _ in params):
        return p
    # With labels: a closure calling the primitive.
    names = ["x%d" % i for i in range(len(params))]
    fun_params = [S.Param(label, optional, S.PVar(name))
                  for (label, optional), name in zip(params, names)]
    body = S.Apply(S.Const(p), [S.Var(name) for name in names])
    return Closure(fun_params, body, Env({}, None))


def subpath(path, name):
    return None if path is None else path + "." + name


def eval_module_expr(mexpr, env, path):
    """The value (Module or Functor) of a module expression. `path` is the
    path of the module, if it is bound to a name (used to name exceptions,
    as in ocamlc: e.g. "Foo.M", or "Foo.F(X)" in the body of functor F)."""
    match mexpr:
        case S.MStruct(items):
            return Module(eval_items(items, env, path)[1])
        case S.MPath(names):
            return env.module_path(names)
        case S.MFunctor(param, mtype, body):
            param_sig = None if mtype is None else eval_module_type(mtype, env)
            body_path = None
            if path is not None and param is not None:
                body_path = "%s(%s)" % (path, param)
            return Functor(param, param_sig, body, env, body_path)
        case S.MApply(func, arg):
            # the argument is evaluated first, as in ocamlc
            arg = None if arg is None else eval_module_expr(arg, env, None)
            return apply_functor(eval_module_expr(func, env, None), arg)
        case S.MConstraint(m, mtype):
            return coerce(eval_module_expr(m, env, path),
                          eval_module_type(mtype, env))
        case S.MUnpack(e):
            return eval_expr(e, env)
    raise OCamlError("cannot evaluate module %r" % (mexpr,))


def apply_functor(f, arg):
    if type(f) is not Functor:
        raise OCamlError("applying a module that is not a functor")
    env = f.env
    if f.param is not None:
        for sig in f.arg_sigs + (f.param_sig,):
            arg = coerce(arg, sig)
        if f.param != "_":
            env = Env({MODULE + f.param: arg}, env)
    result = eval_module_expr(f.body, env, f.body_path)
    for sig in f.result_sigs:
        result = coerce(result, sig)
    return result


def eval_rec_modules(bindings, env, path):
    """`module rec M1 : S1 = me1 and ...`: each Mi is first bound to an
    empty module, filled in once me_i is evaluated (code that runs later
    finds the components; using them too early is an error, like OCaml's
    Undefined_recursive_module)."""
    placeholders = {MODULE + name: Module({}) for name, _, _ in bindings}
    env = Env(placeholders, env)
    for name, mtype, mexpr in bindings:
        module = coerce(eval_module_expr(mexpr, env, subpath(path, name)),
                        eval_module_type(mtype, env))
        placeholders[MODULE + name].vars.update(module.vars)
    return env


# -- Module types ----------------------------------------------------------------

def eval_module_type(mtype, env):
    """The Signature, FunctorSig or None (no restriction) of a module
    type."""
    match mtype:
        case S.MTSig(items):
            return eval_signature(items, env)
        case S.MTPath(names):
            return env.lookup_in(MODTYPE, ".".join(names))
        case S.MTFunctor(param, param_type, result):
            param_sig = None
            if param_type is not None:
                param_sig = eval_module_type(param_type, env)
            if param not in (None, "_") and type(param_sig) is Signature:
                env = Env({MODULE + param: param_sig}, env)
            return FunctorSig(param_sig, eval_module_type(result, env))
        case S.MTWith(m, modules):
            sig = eval_module_type(m, env)
            for names, destructive in modules:
                sig = constrain_module(sig, names, destructive)
            return sig
        case S.MTTypeOf(S.MPath(names)):
            return signature_of(env.module_path(names))
        case S.MTTypeOf(_):
            # e.g. `module type of struct include F(X) end`: computing it
            # would mean evaluating the module (applying F). We don't
            # restrict instead; in the compiler sources, such a module type
            # is that of a module defined by the same expression.
            return None
        case S.MTAlias(_):
            return None
    raise OCamlError("cannot evaluate module type %r" % (mtype,))


def constrain_module(sig, names, destructive):
    """`sig with module N1.N2 = P` (the submodule is then unrestricted) or
    `sig with module N1.N2 := P` (the submodule is removed)."""
    if type(sig) is not Signature:
        return sig
    vars = dict(sig.vars)
    key = MODULE + names[0]
    if len(names) > 1:
        vars[key] = constrain_module(vars.get(key), names[1:], destructive)
    elif destructive:
        vars.pop(key, None)
    else:
        vars[key] = None
    return Signature(vars)


def signature_of(value):
    """The signature of a module value (`module type of M`)."""
    if type(value) is not Module:
        return None
    return Signature({k: (v if k.startswith(MODTYPE) else None)
                      for k, v in value.vars.items()})


def eval_signature(items, env):
    """The Signature of `sig items end`."""
    vars = {}

    def add_constructors(decls):
        for decl in decls:
            vars[CONSTRUCTOR + decl.name] = None
            for f in decl.record or []:
                vars[FIELD + f.name] = None

    for item in items:
        match item:
            case S.SigValue(name):
                vars[name] = None
            case S.SigType(decls):
                for decl in decls:
                    vars[TYPE + decl.name] = None
                    add_constructors(decl.constructors or [])
                    for f in decl.fields or []:
                        vars[FIELD + f.name] = None
            case S.SigException(decl):
                add_constructors([decl])
                vars[EXCEPTION + decl.name] = None
            case S.SigTypeExtension(decls):
                add_constructors(decls)
                for decl in decls:
                    vars[EXCEPTION + decl.name] = None
            case S.SigModule(name, mtype):
                sig = eval_module_type(mtype, env)
                vars[MODULE + name] = sig
                if type(sig) is Signature:
                    env = Env({MODULE + name: sig}, env)
            case S.SigModuleType(name, mtype):
                sig = None if mtype is None else eval_module_type(mtype, env)
                vars[MODTYPE + name] = sig
                env = Env({MODTYPE + name: sig}, env)
            case S.SigInclude(mtype):
                sig = eval_module_type(mtype, env)
                if type(sig) is not Signature:
                    raise OCamlError("include of a non-signature module type")
                vars.update(sig.vars)
                env = Env(sig.vars, env)
            case S.SigOpen(names):
                env = Env(env.module_path(names).vars, env)
            case _:
                raise OCamlError("cannot evaluate signature item %r"
                                 % (item,))
    return Signature(vars)


def interface_module(items, env):
    """The module of a compilation unit that has an interface (.mli) but
    no implementation, such as Parsetree: it only defines types, whose
    constructors and fields the units using it need (and module types)."""
    vars = {}
    for item in items:
        match item:
            case S.SigType(decls):
                env = declare_types(decls, env)
                vars.update(env.vars)
            case S.SigModule(name, S.MTSig(sub_items)):
                vars[MODULE + name] = interface_module(sub_items, env)
                env = Env({MODULE + name: vars[MODULE + name]}, env)
            case S.SigModuleType(name, mtype):
                sig = None if mtype is None else eval_module_type(mtype, env)
                vars[MODTYPE + name] = sig
                env = Env({MODTYPE + name: sig}, env)
            case S.SigOpen(names):
                env = Env(env.module_path(names).vars, env)
            case S.SigValue(_) | S.SigModule(_, _) | S.SigException(_) \
                    | S.SigTypeExtension(_) | S.SigInclude(_):
                pass            # (only the types are needed)
            case _:
                raise OCamlError("unsupported item in an interface-only "
                                 "unit: %r" % (item,))
    return Module(vars)


def coerce(value, sig):
    """Coerce a module or functor to a module type: keep only the
    components the signature lists (recursively)."""
    if sig is None:
        return value
    if type(sig) is FunctorSig:
        if type(value) is not Functor:
            raise OCamlError("a functor was expected")
        return Functor(value.param, value.param_sig, value.body, value.env,
                       value.body_path, (sig.param,) + value.arg_sigs,
                       value.result_sigs + (sig.result,))
    if type(value) is not Module:
        raise OCamlError("a structure was expected")
    vars = {}
    for key, sub in sig.vars.items():
        if key.startswith(MODTYPE) or key.startswith(TYPE):
            vars[key] = value.vars.get(key, sub)
        elif key not in value.vars:
            raise OCamlError("the module has no component %s" % key)
        elif key.startswith(MODULE):
            component = value.vars[key]
            if sub is not None and type(component) is LazyModule:
                component = component.resolve()
            vars[key] = coerce(component, sub)
        elif key.startswith(CONSTRUCTOR) and \
                EXCEPTION + key[len(CONSTRUCTOR):] in sig.vars and \
                EXCEPTION + key[len(CONSTRUCTOR):] in value.vars:
            # an exception, possibly hidden in the structure by a type
            # declared after it
            vars[key] = value.vars[EXCEPTION + key[len(CONSTRUCTOR):]]
        else:
            vars[key] = value.vars[key]
    return Module(vars)


prims.apply = apply
