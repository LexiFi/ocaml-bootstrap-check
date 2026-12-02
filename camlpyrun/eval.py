"""The evaluator: environments, constructors and record types
(type-directed disambiguation), modules and signatures. Expressions and
patterns are compiled to Python closures (compiler.py).
"""

import collections
import os

from . import prelude, prims
from . import syntax as S
from .values import (MISSING, PREDEFINED_EXCEPTIONS, PREDEFINED_SLOTS, Block,
                     Functor, FunctorSig, LocPrim, Module, Signature,
                     ocaml_string, OCamlError, exception_slot, hash_variant,
                     location_exception)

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

    def resolve_constructor(self, name, c, hint, arity, where,
                            applied_in=None):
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
            # (`M.f C`: those of the unit M, if the others are ambiguous)
            origin = applied_in and unit_file(applied_in)
            of_unit = [x for x in mentioned if origin and x.origin == origin]
            for group in (same_file, mentioned, of_unit, everywhere):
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
        raise OCamlError("no record type with fields %s%s" % (
            ", ".join(names), "" if size is None else " and %d fields" % size))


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

# For development, to find hints: the same, for all the uses of
# constructors in a program, given by the real type checker (an oracle:
# tools/oracle_constructors.ml, then CAMLPYRUN_ORACLE=FILE, see
# __main__.py); each resolution of a constructor is checked against it,
# and when they differ, the hint that would fix it is written to
# ORACLE_LOG.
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
# evaluated (their function, a Var).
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
                 "type_paths", "env", "positions")

    def __init__(self, field_decls, offset=0, unboxed=False):
        self.type_paths = [f.type_path for f in field_decls]
        self.env = None             # where the field types are looked up
        self.names = [f.name for f in field_decls]
        # name -> index in the block
        self.positions = {f.name: i + offset
                          for i, f in enumerate(field_decls)}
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
        position = self.positions.get(name)
        if position is not None:
            return position
        name = name.rpartition(".")[2]
        try:
            return self.positions[name]
        except KeyError:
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
    __slots__ = ("constructors", "tags", "includes", "env", "names", "name",
                 "record")

    def __init__(self, constructors, tags, includes, env, name=None):
        self.name = name
        self.record = None                  # RecordType, of a record type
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
    global GENERATION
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
                GENERATION += 1
        if decl.fields is not None:
            record = RecordType(decl.fields,
                                unboxed=decl.unboxed and len(decl.fields) == 1)
            record.env = new_env
            info.record = record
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
    for name, value in prelude.prelude().items():
        if name[0].isupper():
            # e.g. "Array.get": component `get` of module Array
            module, name = name.split(".")
            vars.setdefault(MODULE + module, Module({})).vars[name] = value
        else:
            vars[name] = value
    for c in PREDEFINED_CONSTRUCTORS:
        vars[CONSTRUCTOR + c.name] = c
    vars[CONSTRUCTOR + "Exit"] = Constructor("Exit", 0, 0,
                                             slot=prelude.EXIT_SLOT)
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


class ResolvedConstructor:
    """What the constructor of a Construct or PConstruct node was resolved
    to, for each hint (see Env.constructor): it is the same as long as the
    constructor in scope and the candidates (with that name) are. Also, the
    last resolution (`env`, `hint`, `generation`, `result`): it is the same
    in the same environment (environments do not change) as long as no
    variant type was declared since (GENERATION)."""
    __slots__ = ("key", "short", "arity", "entries", "env", "hint",
                 "generation", "result")

    def __init__(self, name, arg):
        self.key = None if "." in name else CONSTRUCTOR + name
        self.short = name.rpartition(".")[2]
        self.arity = written_arity(arg)
        self.entries = {}       # hint -> (in scope, candidates, result)
        self.env = None
        self.hint = self.generation = self.result = None


# Incremented when a constructor is added to ALL_CONSTRUCTORS
GENERATION = 0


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
    elif cache.env is env and cache.hint is hint and \
            cache.generation == GENERATION:
        return cache.result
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
        result = entry[2]
        cache.env, cache.hint, cache.generation, cache.result = (
            env, hint, GENERATION, result)
        return result
    try:
        result = env.resolve_constructor(node.name, c, hint, cache.arity,
                                         where, getattr(node, "applied_in",
                                                        None))
    except OCamlError as e:
        if not ORACLE:
            raise located_error(e, where) from None
        result = None
    if ORACLE:
        result = check_with_oracle(node.name, where, result)
    cache.entries[hint] = (c, candidates, result)
    cache.env, cache.hint, cache.generation, cache.result = (
        env, hint, GENERATION, result)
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
    ebb = C.apply(prims.fmt_ebb_of_string, [Block(0, [0]), s],
                  ["?legacy_behavior", ""])
    value = Block(constructor.tag, [ebb.fields[0], s])
    FORMATS[id(s)] = (s, value)
    return value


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
                env = C.eval_let(rec, bindings, env)
            case S.SEval(expr):
                C.eval_expr(expr, env)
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
    return C.function(fun_params, body, Env({}, None))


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
            return C.eval_expr(e, env)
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
        case S.MTTypeOf(S.MStruct(items)) if items and all(
                type(i) is S.SInclude and type(i.mexpr) is S.MPath
                for i in items):
            # `module type of struct include M end`, e.g. to extend a module
            # of the stdlib (OCaml 5.6): the union of the signatures
            vars = {}
            for i in items:
                sig = signature_of(env.module_path(i.mexpr.names))
                if sig is None:
                    return None
                vars.update(sig.vars)
            return Signature(vars)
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
                    raise OCamlError("include of a non-signature module "
                                     "type: %r" % (mtype,))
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


from . import compiler as C  # noqa: E402  (it uses this module)
