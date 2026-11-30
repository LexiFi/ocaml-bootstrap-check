"""Input/output and system primitives (runtime/io.c, runtime/sys.c).

Channels are buffered like the runtime's: output is written to the file
descriptor when the buffer is full or flushed, input is read by chunks.
"""

import os
import sys
import time

from .prims import primitive
from .values import (Block, Int64, OCamlException, PREDEFINED_SLOTS,
                     make_array, ocaml_string, predefined_exception)

BUFFER_SIZE = 65536         # IO_BUFFER_SIZE of the runtime


def sys_error(message):
    return OCamlException(Block(0, [PREDEFINED_SLOTS["Sys_error"],
                                    ocaml_string(message)]))


def os_error(e, path=None):
    """Sys_error for an OSError, worded as caml_sys_error does."""
    message = os.strerror(e.errno) if e.errno else str(e)
    if path is not None:
        message = "%s: %s" % (bytes(path).decode("latin-1"), message)
    return sys_error(message)


def string(s):
    return bytes(s).decode("latin-1")


class ProgramExit(Exception):
    """Raised by caml_sys_exit: the program terminates with `code`."""

    def __init__(self, code):
        Exception.__init__(self)
        self.code = code


# -- Channels -----------------------------------------------------------------

class Channel:
    __slots__ = ("fd", "buffer", "pos", "offset", "name", "closed")

    def __init__(self, fd):
        self.fd = fd
        self.buffer = bytearray()   # output: pending bytes; input: unread
        self.pos = 0                # input: position of the next byte
        self.offset = 0             # file offset of the start of the buffer
        self.name = None
        self.closed = False


# Opened output channels, most recently opened first (as the runtime's list
# of channels, used by Stdlib.flush_all).
out_channels = []


@primitive("caml_ml_open_descriptor_out")
def open_descriptor_out(fd):
    ch = Channel(fd)
    try:
        ch.offset = os.lseek(fd, 0, os.SEEK_CUR)
    except OSError:
        pass
    out_channels.insert(0, ch)
    return ch


@primitive("caml_ml_open_descriptor_in")
def open_descriptor_in(fd):
    ch = Channel(fd)
    try:
        ch.offset = os.lseek(fd, 0, os.SEEK_CUR)
    except OSError:
        pass
    return ch


@primitive("caml_ml_set_channel_name")
def set_channel_name(ch, name):
    ch.name = name
    return 0


@primitive("caml_ml_out_channels_list")
def out_channels_list(_):
    result = 0
    for ch in reversed(out_channels):
        if not ch.closed:
            result = Block(0, [ch, result])
    return result


def flush_channel(ch):
    while ch.buffer:
        try:
            n = os.write(ch.fd, ch.buffer)
        except OSError as e:
            raise os_error(e)
        ch.offset += n
        del ch.buffer[:n]


@primitive("caml_ml_flush")
def flush(ch):
    if not ch.closed:
        flush_channel(ch)
    return 0


def check_open(ch):
    if ch.closed:
        raise sys_error("Bad file descriptor")


@primitive("caml_ml_output")
def output(ch, s, ofs, length):
    check_open(ch)
    ch.buffer += s[ofs:ofs + length]
    if len(ch.buffer) >= BUFFER_SIZE:
        flush_channel(ch)
    return 0


primitive("caml_ml_output_bytes")(output)


@primitive("caml_ml_output_char")
def output_char(ch, c):
    check_open(ch)
    ch.buffer.append(c & 0xFF)
    if len(ch.buffer) >= BUFFER_SIZE:
        flush_channel(ch)
    return 0


@primitive("caml_ml_output_int")
def output_int(ch, n):
    check_open(ch)
    ch.buffer += (n & 0xFFFFFFFF).to_bytes(4, "big")
    return 0


@primitive("caml_ml_pos_out")
def pos_out(ch):
    return ch.offset + len(ch.buffer)


@primitive("caml_ml_pos_out_64")
def pos_out_64(ch):
    return Int64(pos_out(ch))


@primitive("caml_ml_seek_out")
def seek_out(ch, pos):
    flush_channel(ch)
    try:
        ch.offset = os.lseek(ch.fd, pos, os.SEEK_SET)
    except OSError as e:
        raise os_error(e)
    return 0


@primitive("caml_ml_close_channel")
def close_channel(ch):
    if not ch.closed:
        ch.closed = True
        ch.buffer = bytearray()
        try:
            os.close(ch.fd)
        except OSError as e:
            raise os_error(e)
    return 0


@primitive("caml_ml_channel_size")
def channel_size(ch):
    try:
        return os.fstat(ch.fd).st_size
    except OSError as e:
        raise os_error(e)


@primitive("caml_ml_set_binary_mode")
def set_binary_mode(ch, mode):
    return 0


@primitive("caml_ml_is_binary_mode")
def is_binary_mode(ch):
    return 1


@primitive("caml_ml_set_buffered")
def set_buffered(ch, buffered):
    return 0


@primitive("caml_ml_is_buffered")
def is_buffered(ch):
    return 1


@primitive("caml_channel_descriptor")
def channel_descriptor(ch):
    return ch.fd


def refill(ch):
    """Read more input into the buffer; returns False at end of file."""
    if ch.pos > 0:
        ch.offset += ch.pos
        del ch.buffer[:ch.pos]
        ch.pos = 0
    try:
        data = os.read(ch.fd, BUFFER_SIZE)
    except OSError as e:
        raise os_error(e)
    ch.buffer += data
    return bool(data)


@primitive("caml_ml_input")
def input(ch, buf, ofs, length):
    check_open(ch)
    if ch.pos >= len(ch.buffer) and not refill(ch):
        return 0
    n = min(length, len(ch.buffer) - ch.pos)
    buf[ofs:ofs + n] = ch.buffer[ch.pos:ch.pos + n]
    ch.pos += n
    return n


@primitive("caml_ml_input_char")
def input_char(ch):
    check_open(ch)
    if ch.pos >= len(ch.buffer) and not refill(ch):
        raise predefined_exception("End_of_file")
    c = ch.buffer[ch.pos]
    ch.pos += 1
    return c


@primitive("caml_ml_input_int")
def input_int(ch):
    data = bytes(input_char(ch) for _ in range(4))
    n = int.from_bytes(data, "big")
    return n - (1 << 32) if n >= 1 << 31 else n


@primitive("caml_ml_input_scan_line")
def input_scan_line(ch):
    """The number of characters up to and including the next newline, if
    there is one; otherwise minus the number of characters before the end
    of file (as the runtime)."""
    check_open(ch)
    searched = 0            # number of characters known to be no newline
    while True:
        i = ch.buffer.find(b"\n", ch.pos + searched)
        if i >= 0:
            return i - ch.pos + 1
        searched = len(ch.buffer) - ch.pos
        if not refill(ch):      # (moves the unread input to the start)
            return -searched


@primitive("caml_ml_pos_in")
def pos_in(ch):
    return ch.offset + ch.pos


@primitive("caml_ml_seek_in")
def seek_in(ch, pos):
    try:
        ch.offset = os.lseek(ch.fd, pos, os.SEEK_SET)
    except OSError as e:
        raise os_error(e)
    ch.buffer = bytearray()
    ch.pos = 0
    return 0


# -- Files and the system ---------------------------------------------------

# Constructors of Stdlib.open_flag, in order.
OPEN_FLAGS = [os.O_RDONLY, os.O_WRONLY, os.O_APPEND, os.O_CREAT, os.O_TRUNC,
              os.O_EXCL, 0, 0, os.O_NONBLOCK]


@primitive("caml_sys_open")
def sys_open(path, flags, perm):
    mode = 0
    while flags != 0:
        mode |= OPEN_FLAGS[flags.fields[0]]
        flags = flags.fields[1]
    try:
        return os.open(bytes(path), mode | os.O_CLOEXEC, perm)
    except OSError as e:
        raise os_error(e, path)


@primitive("caml_sys_close")
def sys_close(fd):
    os.close(fd)
    return 0


@primitive("caml_sys_exit")
def sys_exit(code):
    raise ProgramExit(code)


@primitive("caml_sys_file_exists")
def file_exists(path):
    return 1 if os.path.exists(bytes(path)) else 0


@primitive("caml_sys_is_directory")
def is_directory(path):
    import stat
    try:
        return 1 if stat.S_ISDIR(os.stat(bytes(path)).st_mode) else 0
    except OSError as e:
        raise os_error(e, path)


@primitive("caml_sys_is_regular_file")
def is_regular_file(path):
    try:
        import stat
        return 1 if stat.S_ISREG(os.stat(bytes(path)).st_mode) else 0
    except OSError as e:
        raise os_error(e, path)


@primitive("caml_sys_remove")
def remove(path):
    try:
        os.remove(bytes(path))
    except OSError as e:
        raise os_error(e, path)
    return 0


@primitive("caml_sys_rename")
def rename(old, new):
    try:
        os.rename(bytes(old), bytes(new))
    except OSError as e:
        raise os_error(e, old)
    return 0


@primitive("caml_sys_chdir")
def chdir(path):
    try:
        os.chdir(bytes(path))
    except OSError as e:
        raise os_error(e, path)
    return 0


@primitive("caml_sys_mkdir")
def mkdir(path, perm):
    try:
        os.mkdir(bytes(path), perm)
    except OSError as e:
        raise os_error(e, path)
    return 0


@primitive("caml_sys_rmdir")
def rmdir(path):
    try:
        os.rmdir(bytes(path))
    except OSError as e:
        raise os_error(e, path)
    return 0


@primitive("caml_sys_getcwd")
def getcwd(_):
    return bytearray(os.getcwdb())


@primitive("caml_sys_read_directory")
def read_directory(path):
    try:
        names = os.listdir(bytes(path))
    except OSError as e:
        raise os_error(e, path)
    return make_array([bytearray(n) for n in names])


@primitive("caml_sys_getenv")
def getenv(name):
    value = os.environb.get(bytes(name))
    if value is None:
        raise predefined_exception("Not_found")
    return bytearray(value)


@primitive("caml_sys_getenv_opt")
def getenv_opt(name):
    value = os.environb.get(bytes(name))
    return 0 if value is None else Block(0, [bytearray(value)])


@primitive("caml_sys_unsafe_getenv")
def unsafe_getenv(name):
    return getenv(name)


@primitive("caml_sys_system_command")
def system_command(command):
    sys.stdout.flush()
    status = os.system(bytes(command))
    return os.waitstatus_to_exitcode(status) if status != -1 else 255


@primitive("caml_sys_time")
def sys_time(_):
    return time.process_time()


@primitive("caml_sys_random_seed")
def random_seed(_):
    return make_array([int.from_bytes(os.urandom(4), "little")
                       for _ in range(12)])


@primitive("caml_sys_get_config")
def get_config(_):
    # (os_type, word_size, big_endian)
    return Block(0, [ocaml_string("Unix"), 64, 0])


@primitive("caml_sys_io_buffer_size")
def io_buffer_size(_):
    return BUFFER_SIZE


@primitive("caml_runtime_variant")
def runtime_variant(_):
    return ocaml_string("")


@primitive("caml_runtime_parameters")
def runtime_parameters(_):
    return ocaml_string("")


@primitive("caml_sys_isatty")
def isatty(ch):
    return 1 if os.isatty(ch.fd) else 0


@primitive("caml_sys_const_naked_pointers_checked")
def naked_pointers_checked(_):
    return 0


# The program's argv (set by the driver, see set_argv): as in the runtime,
# a single array, which Sys.argv is.
argv = [ocaml_string("camlpyrun")]
argv_array = make_array(list(argv))


def set_argv(args):
    """Set the program's arguments (args[0] is its name). The array of
    Sys.argv is updated in place, so that this works after the program's
    initialisation (see server.py)."""
    argv[:] = [ocaml_string(a) for a in args]
    argv_array.fields[:] = argv


@primitive("caml_sys_argv")
def sys_argv(_):
    return argv_array


primitive("%sys_argv", 1)(sys_argv)


@primitive("caml_sys_executable_name")
def executable_name(_):
    return argv[0]


@primitive("caml_sys_proc_self_exe")
def proc_self_exe(_):
    return 0                                            # None


# Constants of the platform: a 64-bit Unix, bytecode.
for _name, _value in [("%word_size", 64), ("%int_size", 63),
                      ("%max_wosize", (1 << 54) - 1), ("%big_endian", 0),
                      ("%ostype_unix", 1), ("%ostype_win32", 0),
                      ("%ostype_cygwin", 0),
                      ("%backend_type", 1)]:          # Bytecode
    primitive(_name, 1)(lambda _, v=_value: v)


@primitive("caml_sys_temp_dir_name")
def temp_dir_name(_):
    return ocaml_string("")         # as the runtime, except on Windows


# The standard library directory that ocamlc defaults to (normally set when
# linking the runtime). We use an absolute path: the stdlib sources, where
# the bootstrap puts the compiled library.
standard_library_default = os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "ocaml", "stdlib")


@primitive("%standard_library_default")
def get_standard_library_default(_):
    return ocaml_string(standard_library_default)


primitive("caml_sys_const_standard_library_default", 1)(
    get_standard_library_default)


@primitive("caml_sys_get_stdlib_dirs")
def get_stdlib_dirs(path):
    # an absolute path: (the directory, no relative root)
    return Block(0, [path, 0])
