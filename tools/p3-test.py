#!/usr/bin/env python3
"""P3 behavior tests: reject precompiled LuaJIT bytecode by default, per-state opt-in."""
import ctypes
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)


def load(path):
    return ctypes.CDLL(path, mode=ctypes.RTLD_LOCAL)


def setup(api):
    api.luaL_newstate.restype = ctypes.c_void_p
    api.luaL_newstate.argtypes = []
    api.luaL_openlibs.argtypes = [ctypes.c_void_p]
    api.luaL_loadstring.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    api.luaL_loadbuffer.argtypes = [
        ctypes.c_void_p,
        ctypes.c_char_p,
        ctypes.c_size_t,
        ctypes.c_char_p,
    ]
    api.luaL_loadfile.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    api.lua_pcall.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
    api.lua_tolstring.argtypes = [
        ctypes.c_void_p,
        ctypes.c_int,
        ctypes.POINTER(ctypes.c_size_t),
    ]
    api.lua_tolstring.restype = ctypes.c_char_p
    api.lua_close.argtypes = [ctypes.c_void_p]


def dump_chunk(path):
    """Use the unpatched LuaJIT/PUC library to produce lua_dump bytes."""
    api = load(path)
    setup(api)
    writer_t = ctypes.CFUNCTYPE(
        ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p,
        ctypes.c_size_t, ctypes.c_void_p,
    )
    buf = bytearray()

    @writer_t
    def writer(_L, p, n, _ud):
        buf.extend(ctypes.string_at(p, n))
        return 0

    api.lua_dump.argtypes = [ctypes.c_void_p, writer_t, ctypes.c_void_p, ctypes.c_int]
    api.lua_dump.restype = ctypes.c_int
    L = api.luaL_newstate()
    if not L:
        raise RuntimeError("luaL_newstate failed for " + path)
    api.luaL_openlibs(L)
    src = b"return 42"
    st = api.luaL_loadbuffer(L, src, len(src), b"@dump")
    if st != 0:
        raise RuntimeError("loadbuffer failed: " + api.lua_tolstring(L, -1))
    st = api.lua_dump(L, writer, None, 0)
    if st != 0:
        raise RuntimeError("lua_dump failed")
    out = bytes(buf)
    api.lua_close(L)
    return out


def load_chunk(api, L, data):
    st = api.luaL_loadbuffer(L, data, len(data), b"@p3test")
    if st == 0:
        return 0, ""
    msg = api.lua_tolstring(L, -1, None) or b""
    return st, msg.decode("utf-8", "replace")


def main():
    unp = os.path.join(ROOT, "artifacts", "libluajit.so")
    p3 = os.path.join(ROOT, "artifacts", "libluajit-p3.so")
    puc = os.path.join(ROOT, "artifacts", "liblua51ref-gcc9.so")
    lj_chunk = dump_chunk(unp)
    puc_chunk = dump_chunk(puc)
    print("LJ chunk header:", lj_chunk[:4])
    print("PUC chunk header:", puc_chunk[:4])

    api = load(p3)
    setup(api)
    api.lua_ds_allow_lj_bytecode.argtypes = [ctypes.c_void_p, ctypes.c_int]
    api.lua_ds_allow_lj_bytecode.restype = None
    api.lua_tointeger.argtypes = [ctypes.c_void_p, ctypes.c_int]
    api.lua_tointeger.restype = ctypes.c_long

    # a) default state rejects LJ bytecode with the P3 message.
    L = api.luaL_newstate()
    api.luaL_openlibs(L)
    st, msg = load_chunk(api, L, lj_chunk)
    assert st != 0 and "binary chunk rejected" in msg, (st, msg)
    print("a) default LJ chunk: rejected;", msg.splitlines()[-1][:100])
    api.lua_close(L)

    # b) opt-in restores the original loader.
    L = api.luaL_newstate()
    api.luaL_openlibs(L)
    api.lua_ds_allow_lj_bytecode(L, 1)
    st, msg = load_chunk(api, L, lj_chunk)
    assert st == 0, (st, msg)
    st = api.lua_pcall(L, 0, 1, 0)
    assert st == 0, "allowed chunk failed to run"
    assert api.lua_tointeger(L, -1) == 42
    print("b) allow=1 LJ chunk: loaded and returned 42")
    api.lua_close(L)

    # c) source code is unaffected.
    L = api.luaL_newstate()
    api.luaL_openlibs(L)
    st = api.luaL_loadstring(L, b"return 1")
    assert st == 0
    st = api.lua_pcall(L, 0, 1, 0)
    assert st == 0 and api.lua_tointeger(L, -1) == 1
    print("c) source load('return 1') ok")
    api.lua_close(L)

    # d) PUC 5.1 bytecode fails through the original path, without the P3 message.
    L = api.luaL_newstate()
    api.luaL_openlibs(L)
    st, msg = load_chunk(api, L, puc_chunk)
    assert st != 0, (st, msg)
    assert "binary chunk rejected" not in msg, msg
    print("d) PUC chunk: rejected as bad binary;", msg.splitlines()[-1][:100])
    api.lua_close(L)

    # e) allow bit is per VM state.
    a = api.luaL_newstate()
    b = api.luaL_newstate()
    api.luaL_openlibs(a)
    api.luaL_openlibs(b)
    api.lua_ds_allow_lj_bytecode(a, 1)
    sta, msga = load_chunk(api, a, lj_chunk)
    stb, msgb = load_chunk(api, b, lj_chunk)
    assert sta == 0, (sta, msga)
    assert stb != 0 and "binary chunk rejected" in msgb, (stb, msgb)
    # Toggle b on: b now loads; a is still allowed.
    api.lua_ds_allow_lj_bytecode(b, 1)
    stb2, msgb2 = load_chunk(api, b, lj_chunk)
    assert stb2 == 0, (stb2, msgb2)
    print("e) per-state: A allowed, B default rejected, B opt-in accepted")
    api.lua_close(a)
    api.lua_close(b)

    # f) Lua-level load() also rejects; g) file loader (require's backend) too.
    esc = "".join("\\%03d" % b for b in lj_chunk)
    src = ('local d="%s"; local f,e=load(d); if f then return "LOADED" '
           'else return e end' % esc).encode()
    L = api.luaL_newstate()
    api.luaL_openlibs(L)
    assert api.luaL_loadstring(L, src) == 0
    assert api.lua_pcall(L, 0, 1, 0) == 0
    msg = api.lua_tolstring(L, -1, None).decode("utf-8", "replace")
    assert "binary chunk rejected" in msg, msg
    print("f) Lua load() default: rejected;", msg.splitlines()[-1][:100])
    src2 = ('local d="%s"; local f,e=loadstring(d); if f then return "LOADED" '
            'else return e end' % esc).encode()
    assert api.luaL_loadstring(L, src2) == 0
    assert api.lua_pcall(L, 0, 1, 0) == 0
    msg2 = api.lua_tolstring(L, -1, None).decode("utf-8", "replace")
    assert "binary chunk rejected" in msg2, msg2
    print("f2) Lua loadstring() default: rejected")
    api.lua_close(L)

    import tempfile
    with tempfile.NamedTemporaryFile(suffix=".ljbc", delete=False) as f:
        f.write(lj_chunk)
        path = f.name
    try:
        L = api.luaL_newstate()
        api.luaL_openlibs(L)
        st = api.luaL_loadfile(L, path.encode())
        msg = api.lua_tolstring(L, -1, None).decode("utf-8", "replace") if st else ""
        assert st != 0 and "binary chunk rejected" in msg, (st, msg)
        print("g) loadfile()/require backend default: rejected;", msg.splitlines()[-1][:100])
        api.lua_close(L)
    finally:
        os.unlink(path)

    # h) require uses the same file loader and message.
    import tempfile
    d = tempfile.mkdtemp(prefix="p3mod-")
    mod = os.path.join(d, "p3mod.lua")
    with open(mod, "wb") as f:
        f.write(lj_chunk)
    lua_src = (
        'package.path = "%s/?.lua;" .. package.path; '
        'local ok, res = pcall(require, "p3mod"); '
        'return tostring(ok) .. "|" .. tostring(res)' % d
    ).encode()
    try:
        L = api.luaL_newstate()
        api.luaL_openlibs(L)
        assert api.luaL_loadstring(L, lua_src) == 0
        assert api.lua_pcall(L, 0, 1, 0) == 0
        r = api.lua_tolstring(L, -1, None).decode("utf-8", "replace")
        assert r.startswith("false|") and "binary chunk rejected" in r, r
        api.lua_close(L)

        L = api.luaL_newstate()
        api.luaL_openlibs(L)
        api.lua_ds_allow_lj_bytecode(L, 1)
        assert api.luaL_loadstring(L, lua_src) == 0
        assert api.lua_pcall(L, 0, 1, 0) == 0
        r = api.lua_tolstring(L, -1, None).decode("utf-8", "replace")
        assert r == "true|42", r
        api.lua_close(L)
        print("h) require: default rejected, allow=1 loads module value 42")
    finally:
        os.unlink(mod)
        os.rmdir(d)
    print("P3 tests PASS")


if __name__ == "__main__":
    main()
