"""Type-directed disambiguation, without types.

OCaml's type checker knows the type expected where a constructor or a
record field is used, and may use it to pick a constructor or field that
is not the one in scope (type-directed disambiguation, warning 40: the
compiler's own sources rely on it). The interpreter has no types. It looks
up the name in scope, and when that cannot be right, chooses among all the
constructors or fields declared with that name so far (env.ALL_CONSTRUCTORS,
env.ALL_FIELDS) using what it can see. A wrong choice gives a wrong value:
the bootstrap, which compares the result with OCaml's own, would show it.

Constructors (`constructor`, `resolve_constructor`), in order:

  1. A hint (bootstrap/hints/, see load_hints) for that use, if any: where
     nothing else can tell. It always wins.
  2. The constructor in scope, if it fits: it has arguments or not as
     written (written_arity), and the type expected, if known (`hint`):
       - the other constructors of a `match` or `function` (the parser
         records them: PConstruct.siblings), whose type must have them
         all; or "exception", for exception cases;
       - the type of a constructor argument or record field that it is in
         (argument_type, RecordType.field_type), or of a type annotation
         (annotation_hint, the parser records annotations).
  3. An exception hidden by a type declared after it (EXCEPTION namespace).
  4. Among all the constructors of that name that fit, those whose
     candidates all have the same representation (tag, arity), trying in
     turn: those of the same file as the one in scope; those of the file
     using it and the units it mentions (visible_origins); for `M.f C`,
     those of the unit M (Construct.applied_in, recorded by the parser);
     all. Each group is tried first with the exact number of arguments,
     then allowing a tuple for a constructor with one argument.
  5. The constructor in scope anyway; else, out of scope, the only
     candidate (or all with the same representation).

node_constructor resolves the constructor of a node of the syntax tree,
with two caches (the resolution is the same in the same environment, or
for the same constructor in scope and candidates): this is on the hot
path of the interpreter.

Record fields (`field`, `record_type`): the field in scope if its record
has the size of the block (when known); otherwise the fields of that name
in records of that size. The record type of a record expression or pattern
is that of its first field if all its fields belong to it, otherwise the
most recently declared type that has them all (and the size of the value
matched, for a pattern). compiler.py also uses the record type a block was
built with (Block.rtype), and the type of a parameter `(x : M.t)` for
`x.f`.

For development, the oracle (ORACLE): the real type checker's choices,
to find the hints that are needed (tools/oracle_constructors.ml).
"""

import os

from . import env as E
from . import syntax as S
from .env import (ALL_CONSTRUCTORS, ALL_FIELDS, CONSTRUCTOR, EXCEPTION, FIELD,
                  TYPE, located_error, record_size)
from .values import OCamlError


# -- Constructors ---------------------------------------------------------------


def constructor(env, name, hint=None, arity=None, where=None):
    """The constructor `name` used at `where` (a location), as the type
    checker would pick it (see the docstring of this module). `hint`
    describes the expected type, if known: a frozenset, the names of the
    other constructors of the type (from the other cases of a match); a
    TypeInfo, the type itself (from the declaration of a record field or
    constructor argument, or an annotation); or S.EXCEPTION, for an
    exception case. `arity`: the number of arguments it is written with
    (None if unknown, -1 if some, see written_arity). See also
    node_constructor."""
    try:
        c = env.lookup_in(CONSTRUCTOR, name)
    except OCamlError:
        c = None
    return resolve_constructor(env, name, c, hint, arity, where)


def resolve_constructor(env, name, c, hint, arity, where,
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
            e = env.lookup_in(EXCEPTION, name)
        except OCamlError:
            e = None
        if e is not None and e is not c and fits(e, True):
            return e
        # The groups of candidates, in order (see the docstring of this
        # module); of_unit is part of mentioned, used if it is ambiguous
        everywhere = ALL_CONSTRUCTORS.get(short, [])
        same_file = [] if c is None or c.origin is None else \
            [x for x in everywhere if x.origin == c.origin]
        visible = visible_origins(where)
        mentioned = [x for x in everywhere if x.origin in visible]
        origin = applied_in and unit_file(applied_in)   # `M.f C`: M's file
        of_unit = [x for x in mentioned if origin and x.origin == origin]
        for group in (same_file, mentioned, of_unit, everywhere):
            for exact in (True, False):
                candidates = [x for x in group if fits(x, exact)]
                if len({(x.tag, x.arity) for x in candidates}) == 1:
                    return candidates[-1]
    if c is not None:
        return c
    return out_of_scope(ALL_CONSTRUCTORS, name, "constructor",
                        lambda x: (x.tag, x.arity))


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


def has_type(c, hint):
    """Does the constructor c have the type described by hint (see
    constructor; not S.EXCEPTION)?"""
    t = c.type_info
    if t is None:
        return False
    if type(hint) is frozenset:
        return hint <= t.constructors.keys()
    return t is hint


def out_of_scope(registry, name, kind, key):
    """A constructor or field `name` not in scope: the last one declared,
    if all those of that name in `registry` are the same, as far as the
    representation of values goes (`key` of each)."""
    candidates = registry.get(name.rpartition(".")[2], [])
    if not candidates:
        raise OCamlError("Unbound %s %s" % (kind, name))
    if len({key(c) for c in candidates}) > 1:
        raise OCamlError("ambiguous %s %s (out of scope, %d candidates)"
                         % (kind, name, len(candidates)))
    return candidates[-1]


# Set by the driver: for each source file, the names of the units it
# mentions; for each unit, its source file (without extension).
FILE_UNITS = {}
UNIT_FILES = {}


def unit_file(unit):
    """The source file (without extension) of a compilation unit."""
    if unit in UNIT_FILES:
        return UNIT_FILES[unit]
    if unit.startswith("Stdlib__"):
        return UNIT_FILES.get(unit[len("Stdlib__"):].capitalize())
    return None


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



# -- Constructors of the nodes of the syntax tree (cached) -----------------------


class ResolvedConstructor:
    """What the constructor of a Construct or PConstruct node was resolved
    to, for each hint (see disambiguate.py): it is the same as long as the
    constructor in scope and the candidates (with that name) are. Also, the
    last resolution (`env`, `hint`, `generation`, `result`): it is the same
    in the same environment (environments do not change) as long as no
    variant type was declared since (env.GENERATION)."""
    __slots__ = ("key", "short", "arity", "entries", "env", "hint",
                 "generation", "result")

    def __init__(self, name, arg):
        self.key = None if "." in name else CONSTRUCTOR + name
        self.short = name.rpartition(".")[2]
        self.arity = written_arity(arg)
        self.entries = {}       # hint -> (in scope, candidates, result)
        self.env = None
        self.hint = self.generation = self.result = None


def node_constructor(node, arg, hint, env, where):
    """The constructor of the Construct or PConstruct `node` (with the
    argument `arg`), as `constructor`."""
    cache = node.cache
    if cache is None:
        cache = node.cache = ResolvedConstructor(node.name, arg)
    elif cache.env is env and cache.hint is hint and \
            cache.generation == E.GENERATION:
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
            env, hint, E.GENERATION, result)
        return result
    try:
        # (applied_in: Construct only, see syntax.py)
        result = resolve_constructor(env, node.name, c, hint,
                                     cache.arity, where,
                                     getattr(node, "applied_in", None))
    except OCamlError as e:
        if not ORACLE:
            raise located_error(e, where) from None
        result = None
    if ORACLE:
        result = check_with_oracle(node.name, where, result)
    cache.entries[hint] = (c, candidates, result)
    cache.env, cache.hint, cache.generation, cache.result = (
        env, hint, E.GENERATION, result)
    return result


def annotation_hint(path, env):
    """The hint (see disambiguate.py) given by a type annotation: the names
    of the constructors of the type `path`, if it is a variant type."""
    try:
        t = env.lookup_in(TYPE, ".".join(path))
    except OCamlError:
        return None
    if t is None:
        return None
    t = t.resolve()
    return t.constructor_names() if t.constructors else None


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



# -- Record fields ---------------------------------------------------------------


def field(env, name, size=None):
    """The field `name`. If the record it is accessed in is known
    (`size`: its number of fields), and the field in scope belongs to a
    record type of another size, a field of that name in a record type
    of that size (type-directed disambiguation)."""
    try:
        f = env.lookup_in(FIELD, name)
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


def record_type(env, names, exact, size=None):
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
        record = field(env, names[0]).record
    except OCamlError:
        record = None
    if record is not None and fits(record):
        return record
    for f in reversed(ALL_FIELDS.get(names[0].rpartition(".")[2], [])):
        if fits(f.record):
            return f.record
    raise OCamlError("no record type with fields %s%s" % (
        ", ".join(names), "" if size is None else " and %d fields" % size))


# -- Hints and the oracle ------------------------------------------------------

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
