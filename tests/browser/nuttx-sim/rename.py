from pathlib import Path
import sys

# wasm object linking section: retain symbol indices, only change names.
def uleb(n):
    out = bytearray()
    while n >= 128:
        out.append((n & 127) | 128)
        n >>= 7
    out.append(n)
    return bytes(out)

class Reader:
    def __init__(self, data):
        self.data = data
        self.pos = 0
    def take(self, count):
        value = self.data[self.pos:self.pos+count]
        if len(value) != count:
            raise ValueError('truncated object')
        self.pos += count
        return value
    def integer(self):
        n = shift = 0
        while True:
            b = self.take(1)[0]
            n |= (b & 127) << shift
            if not b & 128:
                return n
            shift += 7
    def string(self):
        return self.take(self.integer())
    def done(self):
        return self.pos == len(self.data)

def field(data):
    return uleb(len(data)) + data

def kernel_name(name, flags, names):
    if flags & 0x10 or flags & 0x2 or name in (b'main', b'__main_argc_argv', b'__original_main', b'__wasm_call_ctors'):
        return name
    return names.get(name, b'NX' + name)

def rename_symbols(data, names):
    r = Reader(data)
    count = r.integer()
    out = bytearray(uleb(count))
    for _ in range(count):
        kind = r.take(1)[0]
        flags = r.integer()
        out += bytes([kind]) + uleb(flags)
        undefined = bool(flags & 0x10)
        if kind in (0, 2, 4, 5):
            out += uleb(r.integer())
            if not undefined or flags & 0x40:
                name = r.string()
                out += field(kernel_name(name, flags, names))
        elif kind == 1:
            name = r.string()
            out += field(kernel_name(name, flags, names))
            if not undefined:
                for _ in range(3):
                    out += uleb(r.integer())
        elif kind == 3:
            out += uleb(r.integer())
        else:
            raise ValueError(f'unknown symbol kind {kind}')
    assert r.done()
    return bytes(out)

def rename_linking(data, names):
    r = Reader(data)
    version = r.integer()
    assert version == 2
    out = bytearray(uleb(version))
    while not r.done():
        kind = r.take(1)[0]
        content = r.take(r.integer())
        if kind == 8:
            content = rename_symbols(content, names)
        out += bytes([kind]) + field(content)
    return bytes(out)

def rename(data, names):
    r = Reader(data)
    magic = r.take(8)
    assert magic == b'\x00asm\x01\x00\x00\x00'
    out = bytearray(magic)
    found = False
    while not r.done():
        kind = r.take(1)[0]
        content = r.take(r.integer())
        if kind == 0:
            section = Reader(content)
            name = section.string()
            if name == b'linking':
                content = field(name) + rename_linking(content[section.pos:], names)
                found = True
        out += bytes([kind]) + field(content)
    assert found
    return bytes(out)

if __name__ == '__main__':
    source, mapping = map(Path, sys.argv[1:])
    names = dict(line.split() for line in mapping.read_bytes().splitlines() if line.strip())
    source.write_bytes(rename(source.read_bytes(), names))
