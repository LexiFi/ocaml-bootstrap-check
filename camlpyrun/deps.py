"""Dependencies between compilation units.

ocamlc links a unit of a library only if the program uses it. A unit uses
another one when its code refers to one of its components (module aliases,
like `module List = Stdlib__List` in stdlib.ml, don't count). We
approximate this by collecting the module names that appear at the head of
paths in the code: `List.map`, `Foo.C`, `r.M.f`, `open M`, `F(X)`...
(types are dropped by the parser, so type paths don't count, as in OCaml).
Local module names are collected too, which can only add dependencies.

A module alias `module L = List` does not count by itself (as with
-no-alias-deps, which the standard library is compiled with), but uses of
L count as uses of List.
"""

import dataclasses

from . import syntax as S


def free_module_names(node):
    """The set of module names at the head of paths in the AST `node` (a
    node, or a list of nodes)."""
    names = set()
    aliases = {}
    stack = [node]
    while stack:
        n = stack.pop()
        if isinstance(n, (list, tuple)):
            stack.extend(n)
            continue
        if not dataclasses.is_dataclass(n):
            continue
        t = type(n)
        if t is S.SModule and type(n.mexpr) is S.MPath:
            aliases[n.name] = n.mexpr.names[0]
            continue
        if t is S.Var and n.path:
            names.add(n.path[0])
        elif t in (S.Construct, S.PConstruct, S.Field, S.SetField):
            add_dotted(names, n.name)
        elif t in (S.Record, S.PRecord):
            for name, _ in n.fields:
                add_dotted(names, name)
        elif t is S.MPath:
            names.add(n.names[0])
        elif t is S.SException and n.alias is not None:
            add_dotted(names, n.alias)
        for field in dataclasses.fields(n):
            value = getattr(n, field.name)
            if isinstance(value, (list, tuple)) or \
                    dataclasses.is_dataclass(value):
                stack.append(value)
    resolved = set()
    for name in names:
        seen = set()
        while name in aliases and name not in seen:
            seen.add(name)
            name = aliases[name]
        resolved.add(name)
    return resolved


def add_dotted(names, name):
    if "." in name:
        names.add(name.split(".")[0])
