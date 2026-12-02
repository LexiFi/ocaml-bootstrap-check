"""runtime/io.c: channels.

Channels are buffered like the runtime's: output is written to the file
descriptor when the buffer is full or flushed, input is read by chunks.
"""

import os

from ..prims import alias, primitive
from ..values import Block, Int64, ocaml_string, predefined_exception

BUFFER_SIZE = 65536         # IO_BUFFER_SIZE of the runtime


def sys_error(message):
    """The exception Sys_error message (to raise)."""
    return predefined_exception("Sys_error", ocaml_string(message))


def os_error(e, path=None):
    """Sys_error for an OSError, worded as caml_sys_error does."""
    message = os.strerror(e.errno) if e.errno else str(e)
    if path is not None:
        message = "%s: %s" % (bytes(path).decode("latin-1"), message)
    return sys_error(message)


class Channel:
    """An in_channel or out_channel (a custom block in OCaml): a file
    descriptor and a buffer, as in runtime/io.c."""
    __slots__ = ("fd", "buffer", "pos", "offset", "closed")

    def __init__(self, fd):
        self.fd = fd
        self.buffer = bytearray()   # output: pending bytes; input: unread
        self.pos = 0                # input: position of the next byte
        self.offset = 0             # file offset of the start of the buffer
        self.closed = False


# Opened output channels, most recently opened first (as the runtime's list
# of channels, used by Stdlib.flush_all).
out_channels = []


@primitive
def caml_ml_open_descriptor_out(fd):
    ch = Channel(fd)
    try:
        ch.offset = os.lseek(fd, 0, os.SEEK_CUR)
    except OSError:
        pass
    out_channels.insert(0, ch)
    return ch


@primitive
def caml_ml_open_descriptor_in(fd):
    ch = Channel(fd)
    try:
        ch.offset = os.lseek(fd, 0, os.SEEK_CUR)
    except OSError:
        pass
    return ch


@primitive
def caml_ml_set_channel_name(ch, name):
    return 0            # (the runtime only uses it in some error messages)


@primitive
def caml_ml_out_channels_list(_):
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


@primitive
def caml_ml_flush(ch):
    if not ch.closed:
        flush_channel(ch)
    return 0


def check_open(ch):
    if ch.closed:
        raise sys_error("Bad file descriptor")


# -- Output -------------------------------------------------------------------

@primitive
def caml_ml_output(ch, s, ofs, length):
    check_open(ch)
    ch.buffer += s[ofs:ofs + length]
    if len(ch.buffer) >= BUFFER_SIZE:
        flush_channel(ch)
    return 0


alias("caml_ml_output_bytes", caml_ml_output)


@primitive
def caml_ml_output_bigarray(ch, ba, ofs, length):
    data = bytearray(ba.data[ba.start + ofs:ba.start + ofs + length])
    return caml_ml_output(ch, data, 0, length)


@primitive
def caml_ml_output_char(ch, c):
    check_open(ch)
    ch.buffer.append(c & 0xFF)
    if len(ch.buffer) >= BUFFER_SIZE:
        flush_channel(ch)
    return 0


@primitive
def caml_ml_output_int(ch, n):
    check_open(ch)
    ch.buffer += (n & 0xFFFFFFFF).to_bytes(4, "big")
    if len(ch.buffer) >= BUFFER_SIZE:
        flush_channel(ch)
    return 0


@primitive
def caml_ml_pos_out(ch):
    return ch.offset + len(ch.buffer)


@primitive
def caml_ml_pos_out_64(ch):
    return Int64(caml_ml_pos_out(ch))


@primitive
def caml_ml_seek_out(ch, pos):
    flush_channel(ch)
    try:
        ch.offset = os.lseek(ch.fd, pos, os.SEEK_SET)
    except OSError as e:
        raise os_error(e)
    return 0


@primitive
def caml_ml_close_channel(ch):
    if not ch.closed:
        ch.closed = True
        ch.buffer = bytearray()
        try:
            os.close(ch.fd)
        except OSError as e:
            raise os_error(e)
    return 0


@primitive
def caml_ml_channel_size(ch):
    try:
        return os.fstat(ch.fd).st_size
    except OSError as e:
        raise os_error(e)


@primitive
def caml_ml_set_binary_mode(ch, mode):
    return 0


@primitive
def caml_ml_is_binary_mode(ch):
    return 1


@primitive
def caml_ml_set_buffered(ch, buffered):
    return 0


@primitive
def caml_ml_is_buffered(ch):
    return 1


@primitive
def caml_channel_descriptor(ch):
    return ch.fd


# -- Input --------------------------------------------------------------------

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


@primitive
def caml_ml_input(ch, buf, ofs, length):
    check_open(ch)
    if ch.pos >= len(ch.buffer) and not refill(ch):
        return 0
    n = min(length, len(ch.buffer) - ch.pos)
    buf[ofs:ofs + n] = ch.buffer[ch.pos:ch.pos + n]
    ch.pos += n
    return n


@primitive
def caml_ml_input_bigarray(ch, ba, ofs, length):
    buf = bytearray(length)
    n = caml_ml_input(ch, buf, 0, length)
    ba.data[ba.start + ofs:ba.start + ofs + n] = buf[:n]
    return n


@primitive
def caml_ml_input_char(ch):
    check_open(ch)
    if ch.pos >= len(ch.buffer) and not refill(ch):
        raise predefined_exception("End_of_file")
    c = ch.buffer[ch.pos]
    ch.pos += 1
    return c


@primitive
def caml_ml_input_int(ch):
    data = bytes(caml_ml_input_char(ch) for _ in range(4))
    n = int.from_bytes(data, "big")
    return n - (1 << 32) if n >= 1 << 31 else n


@primitive
def caml_ml_input_scan_line(ch):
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


@primitive
def caml_ml_pos_in(ch):
    return ch.offset + ch.pos


@primitive
def caml_ml_seek_in(ch, pos):
    try:
        ch.offset = os.lseek(ch.fd, pos, os.SEEK_SET)
    except OSError as e:
        raise os_error(e)
    ch.buffer = bytearray()
    ch.pos = 0
    return 0
