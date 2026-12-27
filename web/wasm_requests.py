#!/usr/bin/env python3
"""Check that every loop which polls for stop requests goes on polling in the browser.

At a loop head of code translated for parallel guest threads, a thread reads
`tcir_safepoint_requests` (runtime interrupt.rs) and calls the safepoint when it isn't 0. On wasm
that is a plain load (jit llvm.rs shared_load, interrupt.rs polled): Safari compiles an atomic
load as an atomic add. A browser's optimising compiler may move a plain load out of a loop in
which nothing can change memory, and the loop would then never see a request. The call of the
safepoint, in the loop, prevents that; this checks that it is still there in the module that will
run, after wasm-ld, wasm-bindgen and wasm-opt.

An error: a loop that holds a plain load of the word and no store, no atomic operation, no
memory.grow/fill/copy/init and no call. A call of a function that has none of these either doesn't
count, since the browser may inline it.

The word's address is that of the module's exported global tcir_safepoint_requests. Only
functions whose bytes hold that address are read, and of those only the control flow, by a regular
expression that skips everything else (a game's module has 300 MB).

Usage: python3 web/wasm_requests.py <module.wasm>
Prints one line. Exit status 0: no such loop; 1: a finding; 2: not a module it can read.
"""
import re
import sys
from bisect import bisect_left

WORD = b"tcir_safepoint_requests"
LEB = rb"[\x80-\xff]*[\x00-\x7f]"
# Instructions that neither write memory, nor call, nor branch. What comes after 0xfc, 0xfd and
# 0xfe is a LEB of its own; the SIMD ones are v128.load* (0-10, 92, 93), v128.const and
# i8x16.shuffle (12, 13), the lane ones (21-34), v128.load*_lane (84-87) and the rest.
PLAIN = (
    rb"(?:[\x01\x1a\x1b\x45-\xc4\xd1]"
    rb"|[\x20-\x26\x41\x42\xd2]" + LEB +
    rb"|[\x28-\x35]" + LEB + LEB +
    rb"|\x43.{4}|\x44.{8}|[\x3f\xd0]."
    rb"|\x1c\x01."
    rb"|\xfc[\x00-\x07]"
    rb"|\xfd(?:[\x00-\x0a\x5c\x5d]" + LEB + LEB + rb"|[\x0c\x0d].{16}|[\x15-\x22]."
    rb"|[\x54-\x57]" + LEB + LEB + rb"."
    rb"|[\x0e-\x14\x23-\x53\x5e-\x7f]|[\x80-\xff][\x01-\x03]))"
)
RUN = re.compile(PLAIN + rb"*+", re.S)
ONE = re.compile(PLAIN, re.S)


def leb(b, at):
    value = shift = 0
    while True:
        byte = b[at]
        at += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if not byte & 0x80:
            return value, at


def name(b, at):
    n, at = leb(b, at)
    if at + n > len(b):
        raise ValueError("a name runs past the end")
    return b[at:at + n], at + n


def encodings(value):
    """`value` as an unsigned and as a signed (i32.const) LEB, short and padded to five bytes (as
    the linker leaves a relocated one)."""
    out = set()
    signed = value - (1 << 32) if value >> 31 else value
    for v, is_signed in ((value, False), (signed, True)):
        padded = [v >> 7 * k & 0x7F for k in range(5)]
        if not is_signed:
            padded[4] &= 0x0F
        out.add(bytes([x | 0x80 for x in padded[:4]] + [padded[4]]))
        for n in range(1, 5):
            rest = v >> 7 * n
            if (
                rest == 0 and (not is_signed or not padded[n - 1] & 0x40)
                or is_signed and rest == -1 and padded[n - 1] & 0x40
            ):
                out.add(bytes([x | 0x80 for x in padded[:n - 1]] + [padded[n - 1]]))
                break
    return out


class Module:
    def __init__(self, b):
        self.b = b
        self.imports = 0
        self.bodies = []
        self.address = None
        self.names = None
        self.pure = {}
        if b[:8] != b"\0asm\1\0\0\0":
            raise ValueError("not a wasm module")
        at, constants, word = 8, [], None
        while at < len(b):
            section = b[at]
            size, at = leb(b, at + 1)
            end = at + size
            if end > len(b):
                raise ValueError("a section runs past the end")
            if section == 2:
                imported, constants = self.read_imports(at)
                self.imports = imported
            elif section == 6:
                constants += self.read_globals(at)
            elif section == 7:
                count, p = leb(b, at)
                for _ in range(count):
                    exported, p = name(b, p)
                    kind = b[p]
                    index, p = leb(b, p + 1)
                    if kind == 3 and exported == WORD:
                        word = index
            elif section == 10:
                count, p = leb(b, at)
                for _ in range(count):
                    n, p = leb(b, p)
                    self.bodies.append((p, p + n))
                    p += n
            elif section == 0 and name(b, at)[0] == b"name":
                self.names = (name(b, at)[1], end)
            at = end
        if word is not None:
            self.address = constants[word]
            if self.address is None:
                raise ValueError(f"{WORD.decode()} isn't at a constant address")

    def read_imports(self, at):
        """(how many functions are imported, a None for each imported global)."""
        b, functions, constants = self.b, 0, []
        count, at = leb(b, at)
        for _ in range(count):
            _, at = name(b, at)
            _, at = name(b, at)
            kind, at = b[at], at + 1
            if kind == 0:
                functions += 1
                _, at = leb(b, at)
            elif kind in (1, 2):
                at += kind == 1
                flags, at = leb(b, at)
                for _ in range(1 + (flags & 1)):
                    _, at = leb(b, at)
            elif kind == 3:
                constants.append(None)
                at += 2
            else:
                raise ValueError(f"an import of kind {kind}")
        return functions, constants

    def read_globals(self, at):
        """Each global's value, None if it isn't an i32 constant."""
        b, out = self.b, []
        count, at = leb(b, at)
        for _ in range(count):
            at += 2
            m = ONE.match(b, at)
            if not m or b[m.end()] != 0x0B:
                raise ValueError("a global with an initial value this can't read")
            value = None
            if b[at] == 0x41:
                value, p = leb(b, at + 1)
                bits = 7 * (p - at - 1)
                value = (value - (1 << bits) if value >> (bits - 1) else value) & 0xFFFFFFFF
            out.append(value)
            at = m.end() + 1
        return out

    def function(self, index):
        """The function's name, for the message."""
        if self.names:
            b, (at, end) = self.b, self.names
            while at < end:
                sub = b[at]
                n, at = leb(b, at + 1)
                if sub == 1:
                    count, p = leb(b, at)
                    for _ in range(count):
                        i, p = leb(b, p)
                        text, p = name(b, p)
                        if i == index:
                            return text.decode("utf-8", "replace")
                at += n
        return f"function {index}"

    def code(self, body):
        """Where the instructions start."""
        at, end = body
        groups, at = leb(self.b, at)
        for _ in range(groups):
            _, at = leb(self.b, at)
            at += 1
        return at, end

    def is_pure(self, index):
        """Whether calling the function can't change memory, however it is inlined."""
        if index not in self.pure:
            self.pure[index] = index >= self.imports and not any(
                kind in ("busy", "call", "tail_call")
                for kind, *_ in self.events(self.bodies[index - self.imports])
            )
        return self.pure[index]

    def events(self, body):
        """The instructions that matter, in order: (kind, operand, where the plain run before it
        starts, where it starts)."""
        b = self.b
        at, end = self.code(body)
        while at < end:
            start = at
            at = RUN.match(b, at, end).end()
            if at >= end:
                raise ValueError("a function without an end")
            op, here = b[at], at
            at += 1
            kind = operand = None
            if op in (0x02, 0x03, 0x04):
                kind = {2: "block", 3: "loop", 4: "if"}[op]
                _, at = leb(b, at)
            elif op == 0x05:
                kind = "else"
            elif op == 0x0B:
                kind = "end"
            elif op in (0x0C, 0x0D):
                kind = "br" if op == 0x0C else "br_if"
                operand, at = leb(b, at)
            elif op == 0x0E:
                kind, operand = "br_table", []
                count, at = leb(b, at)
                for _ in range(count + 1):
                    to, at = leb(b, at)
                    operand.append(to)
            elif op in (0x00, 0x0F):
                kind = "leave"
            elif op == 0x10:
                kind = "call"
                operand, at = leb(b, at)
            elif op == 0x11:
                kind = "busy"
                _, at = leb(b, at)
                _, at = leb(b, at)
            elif op == 0x12:
                kind = "tail_call"
                _, at = leb(b, at)
            elif op == 0x13:
                kind = "tail_call"
                _, at = leb(b, at)
                _, at = leb(b, at)
            elif 0x36 <= op <= 0x3E:
                kind = "busy"
                align, at = leb(b, at)
                _, at = leb(b, at)
                if align >= 0x40:
                    raise ValueError("a second memory")
            elif op == 0x40:
                kind = "busy"
                at += 1
            elif op == 0xFC:
                kind = "busy"
                sub, at = leb(b, at)
                for _ in range({8: 2, 9: 1, 10: 2, 11: 1, 12: 2, 13: 1, 14: 2, 15: 1, 16: 1, 17: 1}[sub]):
                    _, at = leb(b, at)
            elif op == 0xFD:
                kind = "busy"
                sub, at = leb(b, at)
                if sub != 11 and sub not in range(88, 92):
                    raise ValueError(f"SIMD instruction {sub}")
                _, at = leb(b, at)
                _, at = leb(b, at)
                at += sub != 11
            elif op == 0xFE:
                kind = "busy"
                sub, at = leb(b, at)
                _, at = leb(b, at)
                if sub != 3:
                    _, at = leb(b, at)
            else:
                raise ValueError(f"instruction {op:#x} at {here:#x}")
            yield kind, operand, start, here

    def loads(self, start, end, held):
        """How many plain loads of the word are among the instructions from start to end. `held`:
        the locals given its address, added to here."""
        b, count, before, local = self.b, 0, False, None
        at = start
        while at < end:
            op, stop = b[at], ONE.match(b, at, end).end()
            if op == 0x01:  # nop
                at = stop
                continue
            address = False
            if op == 0x28:
                offset = leb(b, leb(b, at + 1)[1])[0]
                count += offset == self.address or offset == 0 and (before or local in held)
            elif op == 0x41:
                value, p = leb(b, at + 1)
                bits = 7 * (p - at - 1)
                value -= (value >> (bits - 1)) << bits
                address = value & 0xFFFFFFFF == self.address
            elif op in (0x21, 0x22) and before:
                held.add(leb(b, at + 1)[0])
                address = op == 0x22
            local = leb(b, at + 1)[0] if op == 0x20 else None
            before = address
            at = stop
        return count


class Block:
    __slots__ = ("next", "busy", "calls", "loads")

    def __init__(self):
        self.next, self.busy, self.calls, self.loads = [], False, [], 0


def silent_loops(module, body, word):
    """(plain loads of the word, those in a loop, those in a loop nothing in which can change
    memory) of one function. `word`: the encodings of its address, as an expression."""
    events = list(module.events(body))
    held = set()
    if not any([module.loads(s, e, held) for s, e in holding(module.b, events, body, word)]) and not held:
        return 0, 0, 0
    if held:
        word = either({word.pattern} | {re.escape(b"\x20" + uleb(x)) for x in held})
    counts = {e: module.loads(s, e, held) for s, e in holding(module.b, events, body, word)}
    blocks = [Block()]
    now = 0

    def block():
        blocks.append(Block())
        return len(blocks) - 1

    # Open constructs: [kind, the loop's or the if's block, the blocks that jump to its end].
    stack = [["function", 0, []]]
    loops = []  # (header, the blocks before it in the text)

    def jump(depth):
        kind, head, exits = stack[-1 - depth]
        if kind == "loop":
            blocks[now].next.append(head)
        else:
            exits.append(now)

    for kind, operand, _, here in events:
        blocks[now].loads += counts.get(here, 0)
        if kind == "busy":
            blocks[now].busy = True
        elif kind == "call":
            blocks[now].calls.append(operand)
        elif kind == "block":
            stack.append(["block", now, []])
        elif kind == "loop":
            head = block()
            blocks[now].next.append(head)
            now = head
            stack.append(["loop", head, []])
            loops.append(head)
        elif kind == "if":
            stack.append(["if", now, []])
            then = block()
            blocks[now].next.append(then)
            now = then
        elif kind == "else":
            top = stack[-1]
            top[2].append(now)
            now = block()
            blocks[top[1]].next.append(now)
            top[0] = "else"
        elif kind == "end":
            opened, head, exits = stack.pop()
            if not stack:
                break
            if opened != "loop":
                after = block()
                for e in exits + [now] + ([head] if opened == "if" else []):
                    blocks[e].next.append(after)
                now = after
        else:
            for depth in (
                operand
                if kind == "br_table"
                else [operand]
                if kind not in ("leave", "tail_call")
                else []
            ):
                jump(depth)
            after = block()
            if kind == "br_if":
                blocks[now].next.append(after)
            now = after
    # Only what the entry reaches (the text after a br or return is dead).
    before = [[] for _ in blocks]
    seen, todo = {0}, [0]
    while todo:
        x = todo.pop()
        for to in blocks[x].next:
            before[to].append(x)
            if to not in seen:
                seen.add(to)
                todo.append(to)
    looped, silent = set(), set()
    for head in loops:
        # The loop: what reaches a jump back to the head without going through it.
        back = [x for x in before[head] if x >= head]
        if not back:
            continue
        inside, todo = {head}, back
        while todo:
            x = todo.pop()
            if x not in inside:
                inside.add(x)
                todo += before[x]
        read = {x for x in inside if blocks[x].loads}
        if not read:
            continue
        looped |= read
        if not any(blocks[x].busy for x in inside) and all(
            module.is_pure(f) for x in inside for f in blocks[x].calls
        ):
            silent |= read
    total = lambda group: sum(blocks[x].loads for x in group)
    return total(range(len(blocks))), total(looped), total(silent)


def uleb(value):
    out = bytearray()
    while True:
        value, low = value >> 7, value & 0x7F
        out.append(low | (0x80 if value else 0))
        if not value:
            return bytes(out)


def either(patterns):
    return re.compile(b"|".join(sorted(patterns)), re.S)


def holding(b, events, body, word):
    """The plain runs of a function (start, end) that `word` matches in."""
    ends = [here for *_, here in events]
    runs = sorted({bisect_left(ends, m.end()) for m in word.finditer(b, *body)})
    return [events[k][2:] for k in runs if k < len(events)]


def check(path):
    with open(path, "rb") as f:
        module = Module(f.read())
    if module.address is None:
        raise ValueError(f"no exported global {WORD.decode()}: its loads can't be found")
    word = either(re.escape(e) for e in encodings(module.address))
    total = [0, 0, 0]
    bad = []
    for k, body in enumerate(module.bodies):
        if not word.search(module.b, *body):
            continue
        found = silent_loops(module, body, word)
        total = [x + y for x, y in zip(total, found)]
        if found[2]:
            bad.append(module.imports + k)
    return module, total, bad


def main(args):
    if len(args) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    try:
        module, (loads, looped, silent), bad = check(args[0])
    except (OSError, ValueError, IndexError, KeyError, AttributeError) as e:
        print(f"wasm_requests: {args[0]}: {e!r}", file=sys.stderr)
        return 2
    line = f"wasm_requests: {args[0]}: {loads} plain loads of the stop requests, {looped} in loops: "
    if bad:
        shown = ", ".join(module.function(i) for i in bad[:8])
        print(f"{line}FAILED: {silent} in {len(bad)} functions are in a loop that neither stores nor calls, "
              f"where a browser reads the word once: {shown}{', ...' if len(bad) > 8 else ''}")
        return 1
    print(line + "ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
