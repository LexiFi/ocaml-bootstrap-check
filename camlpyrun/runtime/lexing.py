"""runtime/lexing.c: the automaton of ocamllex-generated lexers
(caml_lex_engine, caml_new_lex_engine). A direct port; the tables are
strings of 16-bit little-endian integers, decoded once (also for
parsing.py)."""

import struct

from ..prims import failure, primitive

_shorts = {}


def shorts(table, signed=True):
    """The 16-bit integers of a table (a constant string), cached."""
    key = (id(table), signed)
    entry = _shorts.get(key)
    if entry is None or entry[0] is not table:
        values = struct.unpack("<%d%s" % (len(table) // 2,
                                          "h" if signed else "H"),
                               bytes(table))
        entry = _shorts[key] = (table, values)
    return entry[1]


# -- Lexers ---------------------------------------------------------------------

# Fields of Lexing.lexbuf
(REFILL_BUFF, LEX_BUFFER, LEX_BUFFER_LEN, LEX_ABS_POS, LEX_START_POS,
 LEX_CURR_POS, LEX_LAST_POS, LEX_LAST_ACTION, LEX_EOF_REACHED, LEX_MEM,
 LEX_START_P, LEX_CURR_P) = range(12)
# Fields of Lexing.lex_tables
(LEX_BASE, LEX_BACKTRK, LEX_DEFAULT, LEX_TRANS, LEX_CHECK, LEX_BASE_CODE,
 LEX_BACKTRK_CODE, LEX_DEFAULT_CODE, LEX_TRANS_CODE, LEX_CHECK_CODE,
 LEX_CODE) = range(11)


def run_mem(code, pc, mem, curr_pos):
    while True:
        dst = code[pc]
        if dst == 0xFF:
            return
        src = code[pc + 1]
        pc += 2
        mem.fields[dst] = curr_pos if src == 0xFF else mem.fields[src]


def run_tag(code, pc, mem):
    while True:
        dst = code[pc]
        if dst == 0xFF:
            return
        src = code[pc + 1]
        pc += 2
        mem.fields[dst] = -1 if src == 0xFF else mem.fields[src]


def lex_engine(tbl, start_state, lexbuf, new):
    t = tbl.fields
    b = lexbuf.fields
    base_t, backtrk_t, default_t = (shorts(t[LEX_BASE]),
                                    shorts(t[LEX_BACKTRK]),
                                    shorts(t[LEX_DEFAULT]))
    trans_t, check_t = shorts(t[LEX_TRANS]), shorts(t[LEX_CHECK])
    if new:
        base_code = shorts(t[LEX_BASE_CODE], False)
        backtrk_code = shorts(t[LEX_BACKTRK_CODE], False)
        default_code = shorts(t[LEX_DEFAULT_CODE], False)
        trans_code = shorts(t[LEX_TRANS_CODE], False)
        check_code = shorts(t[LEX_CHECK_CODE])
        code = t[LEX_CODE]
    state = start_state
    if state >= 0:
        b[LEX_LAST_POS] = b[LEX_START_POS] = b[LEX_CURR_POS]
        b[LEX_LAST_ACTION] = -1
    else:
        state = -state - 1
    buffer = b[LEX_BUFFER]
    while True:
        base = base_t[state]
        if base < 0:
            if new:
                run_tag(code, base_code[state], b[LEX_MEM])
            return -base - 1
        backtrk = backtrk_t[state]
        if backtrk >= 0:
            if new:
                run_tag(code, backtrk_code[state], b[LEX_MEM])
            b[LEX_LAST_POS] = b[LEX_CURR_POS]
            b[LEX_LAST_ACTION] = backtrk
        if b[LEX_CURR_POS] >= b[LEX_BUFFER_LEN]:
            if not b[LEX_EOF_REACHED]:
                return -state - 1
            c = 256
        else:
            c = buffer[b[LEX_CURR_POS]]
            b[LEX_CURR_POS] += 1
        pstate = state
        if check_t[base + c] == state:
            state = trans_t[base + c]
        else:
            state = default_t[state]
        if state < 0:
            b[LEX_CURR_POS] = b[LEX_LAST_POS]
            if b[LEX_LAST_ACTION] == -1:
                raise failure("lexing: empty token")
            return b[LEX_LAST_ACTION]
        if new:
            bc = base_code[pstate]
            if check_code[bc + c] == pstate:
                pc = trans_code[bc + c]
            else:
                pc = default_code[pstate]
            if pc > 0:
                run_mem(code, pc, b[LEX_MEM], b[LEX_CURR_POS])
        if c == 256:
            b[LEX_EOF_REACHED] = 0


@primitive
def caml_lex_engine(tbl, state, lexbuf):
    return lex_engine(tbl, state, lexbuf, False)


@primitive
def caml_new_lex_engine(tbl, state, lexbuf):
    return lex_engine(tbl, state, lexbuf, True)
