"""Environments, and the declarations of types they hold.

An environment (Env) maps names to what they denote, in several
namespaces: values (closures, ints, blocks... see values.py), and,
distinguished by a prefix of the key, constructors, record fields, types,
modules and module types. It is a chain of frames, one per item of a
structure (or `let open`, `let module`...), looked up innermost first, the
compilation units last (see driver.py).

What a type declaration brings into scope is described here: its
constructors (Constructor: tag, arity, inline record...), its fields
(Field, of a RecordType) and the type itself (TypeInfo). All of them are
also recorded in registries (ALL_CONSTRUCTORS, ALL_FIELDS), by name: the
interpreter has no type checker, and when the name in scope is not the
right one, disambiguate.py looks for the right one there.

How a structure is evaluated into an environment, and what modules and
signatures are: modules.py.
"""

import os

from .values import (PREDEFINED_EXCEPTIONS, PREDEFINED_SLOTS, OCamlError,
                     exception_slot, hash_variant)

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
# interfaces (see modules.coerce)
EXCEPTION = "exception "


class Env:
    """An environment: a chain of frames, each mapping names to values (or
    to descriptions of constructors and fields).

    Each item of a structure adds frames, so the chain can be long (the
    compiler's units have hundreds of items). The frame of an item, once
    evaluated, has a `cache` of what is found beyond it (see
    modules.eval_items):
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


def module_alias(names, env):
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


# -- Declarations: types, constructors, records -------------------------------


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
        self.env = None             # where arg_types are looked up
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
    __slots__ = ("constructors", "tags", "includes", "env", "name_set",
                 "name", "record")

    def __init__(self, constructors, tags, includes, env, name=None):
        self.name = name
        self.record = None                  # RecordType, of a record type
        self.constructors = constructors    # name -> Constructor
        self.tags = tags
        self.includes = includes
        self.env = env
        self.name_set = None

    def constructor_names(self):
        """The names of its constructors (a frozenset; once declared)."""
        if self.name_set is None:
            self.name_set = frozenset(self.constructors)
        return self.name_set

    def resolve(self):
        """The type itself, or the one it abbreviates."""
        t, seen = self, set()
        while not t.constructors and len(t.includes) == 1 and not t.tags \
                and t not in seen:
            seen.add(t)
            try:
                u = t.env.lookup_in(TYPE, ".".join(t.includes[0]))
            except OCamlError:
                return t
            if u is None:
                return t
            t = u
        return t

    def all_tags(self, seen=frozenset()):
        """The hashes of all the tags of the type (`seen`: the types
        being looked at, which include it)."""
        result = {hash_variant(tag) for tag in self.tags}
        for names in self.includes:
            t = self.env.lookup_in(TYPE, ".".join(names))
            if t is not None and t not in seen:
                result |= t.all_tags(seen | {self})
        return result


# All the constructors and fields declared so far, by name (see
# disambiguate.py)
ALL_CONSTRUCTORS = {}       # name -> list of Constructor
ALL_FIELDS = {}             # name -> list of Field

# Incremented when a constructor is added to ALL_CONSTRUCTORS (see
# disambiguate.node_constructor)
GENERATION = 0


def record_size(record):
    """The number of fields of the blocks of a record type."""
    return record.offset + len(record.names)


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


def located_error(e, loc):
    """The error e, with the location loc (file, line, column) added."""
    if loc is None:
        return e
    return OCamlError("%s:%d:%d: %s" % (loc[0], loc[1], loc[2], e))
