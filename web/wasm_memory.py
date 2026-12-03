"""wasm_memory.py <module.wasm>: the module's imported memory limits, in MB ("min max"), as the page
must create it (web/host.ts PROGRAMS memory): at least min, and a maximum no larger than max."""
import sys


def leb(data, i):
    result = shift = 0
    while True:
        b = data[i]
        i += 1
        result |= (b & 0x7F) << shift
        shift += 7
        if b < 0x80:
            return result, i


def name(data, i):
    n, i = leb(data, i)
    return data[i : i + n].decode(), i + n


data = open(sys.argv[1], "rb").read()
i = 8
while i < len(data):
    section, size = data[i], 0
    size, i = leb(data, i + 1)
    end = i + size
    if section == 2:  # imports
        count, i = leb(data, i)
        for _ in range(count):
            _, i = name(data, i)
            field, i = name(data, i)
            kind = data[i]
            i += 1
            if kind == 0:  # function: type index
                _, i = leb(data, i)
            elif kind == 1:  # table: reftype, limits
                flags = data[i + 1]
                i += 2
                _, i = leb(data, i)
                if flags & 1:
                    _, i = leb(data, i)
            elif kind == 2:  # memory: limits
                flags = data[i]
                low, i = leb(data, i + 1)
                high, i = leb(data, i) if flags & 1 else (None, i)
                page = 64 << 10
                print(f"{low * page / 2**20:.2f} {high * page / 2**20 if high is not None else 'none'}")
                sys.exit(0)
            elif kind == 3:  # global: valtype, mutability
                i += 2
            else:
                sys.exit(f"import kind {kind}")
    i = end
sys.exit("no imported memory")
