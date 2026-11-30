"""Loading compilation units.

A program is a list of .ml files, given in link order (each file may only
refer to the files before it). Each file foo.ml is a compilation unit, the
module Foo; if a file foo.mli exists next to it, it is the interface of the
unit, which then only exports what the interface lists. As in OCaml, the
code of the units runs in order, and units are looked up after all other
names (local definitions and the initial environment).
"""

import os

from .eval import (MODULE, coerce, eval_items, eval_signature, initial_env)
from .parser import parse_implementation, parse_interface
from .values import Module


def read_source(path):
    with open(path, "rb") as f:
        return f.read().decode("latin-1")


def unit_name(path):
    """The name of the compilation unit of a source file: foo/bar.ml is
    Bar."""
    name = os.path.basename(path)
    if "." in name:
        name = name[:name.index(".")]
    return name[:1].upper() + name[1:]


class Program:
    """The compilation units loaded so far."""

    def __init__(self):
        self.units = {}         # MODULE + name -> Module

    def load(self, path):
        """Run the compilation unit of the .ml file `path`; return its
        module."""
        name = unit_name(path)
        env = initial_env(self.units)
        items = parse_implementation(read_source(path), path)
        module = Module(eval_items(items, env, name)[1])
        interface = os.path.splitext(path)[0] + ".mli"
        if os.path.exists(interface):
            items = parse_interface(read_source(interface), interface)
            module = coerce(module, eval_signature(items, env))
        self.units[MODULE + name] = module
        return module


def run_files(paths):
    """Run the program made of the given .ml files, in that order."""
    program = Program()
    for path in paths:
        program.load(path)
    return program
