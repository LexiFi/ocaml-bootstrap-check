"""The automata of generated lexers and parsers: caml_lex_engine and
caml_new_lex_engine (runtime/lexing.c), used by ocamllex-generated lexers,
and caml_parse_engine (runtime/parsing.c), used by ocamlyacc-generated
parsers. Direct ports; the tables are strings of 16-bit little-endian
integers, decoded once."""

import struct

from .prims import primitive
from .prim_format import failure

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


primitive("caml_lex_engine", 3)(
    lambda tbl, state, lexbuf: lex_engine(tbl, state, lexbuf, False))
primitive("caml_new_lex_engine", 3)(
    lambda tbl, state, lexbuf: lex_engine(tbl, state, lexbuf, True))


# -- Parsers --------------------------------------------------------------------

# Fields of Parsing.parse_tables
(ACTIONS, TRANSL_CONST, TRANSL_BLOCK, LHS, LEN, DEFRED, DGOTO, SINDEX, RINDEX,
 GINDEX, TABLESIZE, TABLE, CHECK, ERROR_FUNCTION, NAMES_CONST,
 NAMES_BLOCK) = range(16)
# Fields of Parsing.parser_env
(S_STACK, V_STACK, SYMB_START_STACK, SYMB_END_STACK, STACKSIZE, STACKBASE,
 CURR_CHAR, LVAL, SYMB_START, SYMB_END, ASP, RULE_LEN, RULE_NUMBER, SP,
 STATE, ERRFLAG) = range(16)
# Parsing.parser_input
(START, TOKEN_READ, STACKS_GROWN_1, STACKS_GROWN_2, SEMANTIC_ACTION_COMPUTED,
 ERROR_DETECTED) = range(6)
# Parsing.parser_output
(READ_TOKEN, RAISE_PARSE_ERROR, GROW_STACKS_1, GROW_STACKS_2,
 COMPUTE_SEMANTIC_ACTION, CALL_ERROR_FUNCTION) = range(6)
ERRCODE = 256


@primitive("caml_parse_engine")
def parse_engine(tables, env, cmd, arg):
    """The pushdown automaton. The C code is a state machine using gotos;
    here `label` says where to continue."""
    t = tables.fields
    e = env.fields
    defred, sindex, rindex, gindex = (shorts(t[DEFRED]), shorts(t[SINDEX]),
                                      shorts(t[RINDEX]), shorts(t[GINDEX]))
    check, table, lens, lhs = (shorts(t[CHECK]), shorts(t[TABLE]),
                               shorts(t[LEN]), shorts(t[LHS]))
    dgoto = shorts(t[DGOTO])
    tablesize = t[TABLESIZE]

    def save():
        e[SP], e[STATE], e[ERRFLAG] = sp, state, errflag

    if cmd == START:
        state, sp, errflag = 0, e[SP], 0
        label = "loop"
    else:
        sp, state, errflag = e[SP], e[STATE], e[ERRFLAG]
        label = {TOKEN_READ: "token_read", ERROR_DETECTED: "recover",
                 STACKS_GROWN_1: "push", STACKS_GROWN_2: "semantic_action",
                 SEMANTIC_ACTION_COMPUTED: "action_computed"}[cmd]
    while True:
        if label == "loop":
            n = defred[state]
            if n != 0:
                label = "reduce"
                continue
            if e[CURR_CHAR] >= 0:
                label = "testshift"
                continue
            save()
            return READ_TOKEN
        if label == "token_read":
            if type(arg) is int:
                e[CURR_CHAR] = t[TRANSL_CONST].fields[arg]
                e[LVAL] = 0
            else:
                e[CURR_CHAR] = t[TRANSL_BLOCK].fields[arg.tag]
                e[LVAL] = arg.fields[0]
            label = "testshift"
        elif label == "testshift":
            cc = e[CURR_CHAR]
            n1 = sindex[state]
            n2 = n1 + cc
            if n1 != 0 and 0 <= n2 <= tablesize and check[n2] == cc:
                label = "shift"
                continue
            n1 = rindex[state]
            n2 = n1 + cc
            if n1 != 0 and 0 <= n2 <= tablesize and check[n2] == cc:
                n = table[n2]
                label = "reduce"
                continue
            if errflag > 0:
                label = "recover"
                continue
            save()
            return CALL_ERROR_FUNCTION
        elif label == "recover":
            if errflag < 3:
                errflag = 3
                while True:
                    state1 = e[S_STACK].fields[sp]
                    n1 = sindex[state1]
                    n2 = n1 + ERRCODE
                    if n1 != 0 and 0 <= n2 <= tablesize and \
                            check[n2] == ERRCODE:
                        label = "shift_recover"
                        break
                    if sp <= e[STACKBASE]:
                        return RAISE_PARSE_ERROR
                    sp -= 1
            else:
                if e[CURR_CHAR] == 0:
                    return RAISE_PARSE_ERROR
                e[CURR_CHAR] = -1
                label = "loop"
        elif label == "shift":
            e[CURR_CHAR] = -1
            if errflag > 0:
                errflag -= 1
            label = "shift_recover"
        elif label == "shift_recover":
            state = table[n2]
            sp += 1
            if sp < e[STACKSIZE]:
                label = "push"
                continue
            save()
            return GROW_STACKS_1
        elif label == "push":
            e[S_STACK].fields[sp] = state
            e[V_STACK].fields[sp] = e[LVAL]
            e[SYMB_START_STACK].fields[sp] = e[SYMB_START]
            e[SYMB_END_STACK].fields[sp] = e[SYMB_END]
            label = "loop"
        elif label == "reduce":
            m = lens[n]
            e[ASP] = sp
            e[RULE_NUMBER] = n
            e[RULE_LEN] = m
            sp = sp - m + 1
            m = lhs[n]
            state1 = e[S_STACK].fields[sp - 1]
            n1 = gindex[m]
            n2 = n1 + state1
            if n1 != 0 and 0 <= n2 <= tablesize and check[n2] == state1:
                state = table[n2]
            else:
                state = dgoto[m]
            if sp < e[STACKSIZE]:
                label = "semantic_action"
                continue
            save()
            return GROW_STACKS_2
        elif label == "semantic_action":
            save()
            return COMPUTE_SEMANTIC_ACTION
        elif label == "action_computed":
            e[S_STACK].fields[sp] = state
            e[V_STACK].fields[sp] = arg
            asp = e[ASP]
            e[SYMB_END_STACK].fields[sp] = e[SYMB_END_STACK].fields[asp]
            if sp > asp:
                # an epsilon production: symb_start is symb_end
                e[SYMB_START_STACK].fields[sp] = \
                    e[SYMB_END_STACK].fields[asp]
            label = "loop"


primitive("caml_set_parser_trace", 1)(lambda flag: 0)
