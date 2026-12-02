"""runtime/sys.c: files, the environment, the program's arguments, exit.
(This module is camlpyrun.runtime.sys: Python's sys is imported absolute,
as everywhere.)"""

import os
import stat
import time

from ..prims import primitive
from ..values import Block, make_array, ocaml_string, predefined_exception
from .io import BUFFER_SIZE, os_error


class ProgramExit(Exception):
    """Raised by caml_sys_exit: the program terminates with `code`."""

    def __init__(self, code):
        Exception.__init__(self)
        self.code = code


@primitive
def caml_sys_exit(code):
    raise ProgramExit(code)


# -- Files --------------------------------------------------------------------

# Constructors of Stdlib.open_flag, in order.
OPEN_FLAGS = [os.O_RDONLY, os.O_WRONLY, os.O_APPEND, os.O_CREAT, os.O_TRUNC,
              os.O_EXCL, 0, 0, os.O_NONBLOCK]


@primitive
def caml_sys_open(path, flags, perm):
    mode = 0
    while flags != 0:
        mode |= OPEN_FLAGS[flags.fields[0]]
        flags = flags.fields[1]
    try:
        return os.open(bytes(path), mode | os.O_CLOEXEC, perm)
    except OSError as e:
        raise os_error(e, path)


@primitive
def caml_sys_close(fd):
    os.close(fd)
    return 0


@primitive
def caml_sys_file_exists(path):
    return 1 if os.path.exists(bytes(path)) else 0


@primitive
def caml_sys_is_directory(path):
    try:
        return 1 if stat.S_ISDIR(os.stat(bytes(path)).st_mode) else 0
    except OSError as e:
        raise os_error(e, path)


@primitive
def caml_sys_is_regular_file(path):
    try:
        return 1 if stat.S_ISREG(os.stat(bytes(path)).st_mode) else 0
    except OSError as e:
        raise os_error(e, path)


@primitive
def caml_sys_remove(path):
    try:
        os.remove(bytes(path))
    except OSError as e:
        raise os_error(e, path)
    return 0


@primitive
def caml_sys_rename(old, new):
    try:
        os.rename(bytes(old), bytes(new))
    except OSError as e:
        raise os_error(e, old)
    return 0


@primitive
def caml_sys_chdir(path):
    try:
        os.chdir(bytes(path))
    except OSError as e:
        raise os_error(e, path)
    return 0


@primitive
def caml_sys_mkdir(path, perm):
    try:
        os.mkdir(bytes(path), perm)
    except OSError as e:
        raise os_error(e, path)
    return 0


@primitive
def caml_sys_rmdir(path):
    try:
        os.rmdir(bytes(path))
    except OSError as e:
        raise os_error(e, path)
    return 0


@primitive
def caml_sys_getcwd(_):
    return bytearray(os.getcwdb())


@primitive
def caml_sys_read_directory(path):
    try:
        names = os.listdir(bytes(path))
    except OSError as e:
        raise os_error(e, path)
    return make_array([bytearray(n) for n in names])


@primitive
def caml_sys_temp_dir_name(_):
    return ocaml_string("")         # as the runtime, except on Windows


@primitive
def caml_sys_isatty(ch):
    return 1 if os.isatty(ch.fd) else 0


# -- The environment and the system -------------------------------------------

@primitive
def caml_sys_getenv(name):
    value = os.environb.get(bytes(name))
    if value is None:
        raise predefined_exception("Not_found")
    return bytearray(value)


@primitive
def caml_sys_getenv_opt(name):
    value = os.environb.get(bytes(name))
    return 0 if value is None else Block(0, [bytearray(value)])


@primitive
def caml_sys_unsafe_getenv(name):
    return caml_sys_getenv(name)


@primitive
def caml_sys_system_command(command):
    status = os.system(bytes(command))
    return os.waitstatus_to_exitcode(status) if status != -1 else 255


@primitive
def caml_sys_time(_):
    return time.process_time()


@primitive
def caml_sys_time_include_children(include_children):
    t = time.process_time()
    if include_children:
        children = os.times()
        t += children.children_user + children.children_system
    return t


@primitive
def caml_sys_random_seed(_):
    return make_array([int.from_bytes(os.urandom(4), "little")
                       for _ in range(12)])


@primitive
def caml_sys_get_config(_):
    # (os_type, word_size, big_endian)
    return Block(0, [ocaml_string("Unix"), 64, 0])


@primitive
def caml_sys_io_buffer_size(_):
    return BUFFER_SIZE


# -- The program's arguments --------------------------------------------------

# The program's arguments (set by the driver, see set_argv): as in the
# runtime, a single array, which Sys.argv is; and its name.
argv_array = make_array([ocaml_string("camlpyrun")])
executable_name = argv_array.fields[0]


def set_argv(args):
    """Set the program's arguments (args[0] is its name). The array of
    Sys.argv is updated in place, so that this works after the program's
    initialisation (see server.py)."""
    global executable_name
    argv_array.fields[:] = [ocaml_string(a) for a in args]
    executable_name = argv_array.fields[0]


@primitive
def caml_sys_argv(_):
    return argv_array


@primitive
def caml_sys_executable_name(_):
    return executable_name


@primitive
def caml_sys_proc_self_exe(_):
    return 0                                            # None


# -- The standard library -----------------------------------------------------

# The standard library directory that ocamlc defaults to (normally set when
# linking the runtime). We use an absolute path: the stdlib sources, where
# the bootstrap puts the compiled library.
standard_library_default = os.path.join(
    os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(
        __file__)))),
    "ocaml", "stdlib")


@primitive
def caml_sys_const_standard_library_default(_):
    return ocaml_string(standard_library_default)


@primitive
def caml_sys_get_stdlib_dirs(path):
    # an absolute path: (the directory, no relative root)
    return Block(0, [path, 0])
