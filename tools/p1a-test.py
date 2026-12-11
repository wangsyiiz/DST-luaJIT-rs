#!/usr/bin/env python3
"""P1a tests: source recording + host-backed string.dump bridge."""
import ctypes
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
LIB = os.environ.get("LUAJIT_TEST_LIB") or os.path.join(
    ROOT, "artifacts", "libluajit-p1a.so")


class Req(ctypes.Structure):
    _fields_ = [
        ("source", ctypes.c_void_p),
        ("source_len", ctypes.c_size_t),
        ("chunkname", ctypes.c_void_p),
        ("chunkname_len", ctypes.c_size_t),
        ("firstline", ctypes.c_int),
        ("numparams", ctypes.c_int),
        ("is_vararg", ctypes.c_int),
        ("nups", ctypes.c_int),
    ]


DUMPFN = ctypes.CFUNCTYPE(
    ctypes.c_int, ctypes.c_void_p, ctypes.POINTER(Req),
    ctypes.POINTER(ctypes.c_char_p), ctypes.POINTER(ctypes.c_size_t),
    ctypes.c_void_p,
)

DUMMY = b"\x1bLua-dummy-from-host-P1a"


def setup(api):
    api.luaL_newstate.restype = ctypes.c_void_p
    api.luaL_newstate.argtypes = []
    api.luaL_openlibs.argtypes = [ctypes.c_void_p]
    api.luaL_loadbuffer.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p,
    ]
    api.lua_pcall.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
    api.lua_tolstring.argtypes = [
        ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_size_t),
    ]
    api.lua_tolstring.restype = ctypes.c_char_p
    api.lua_close.argtypes = [ctypes.c_void_p]
    api.lua_ds_set_puc_dump.argtypes = [ctypes.c_void_p, DUMPFN, ctypes.c_void_p]
    api.lua_ds_set_puc_dump.restype = None
    api.lua_ds_clear_puc_sources.argtypes = [ctypes.c_void_p]
    api.lua_ds_clear_puc_sources.restype = None


def run(api, L, src, name=b"@p1a"):
    st = api.luaL_loadbuffer(L, src, len(src), name)
    if st != 0:
        return st, api.lua_tolstring(L, -1, None) or b""
    st = api.lua_pcall(L, 0, 1, 0)
    if st != 0:
        return st, api.lua_tolstring(L, -1, None) or b""
    n = ctypes.c_size_t()
    p = api.lua_tolstring(L, -1, ctypes.byref(n))
    return 0, ctypes.string_at(p, n.value) if p else b""


class Slot:
    def __init__(self, ret=0):
        self.ret = ret
        self.calls = 0
        self.source = None
        self.chunkname = None
        self.req = None
        self.buf = ctypes.create_string_buffer(DUMMY)
        self.fn = DUMPFN(self.cb)

    def cb(self, L, reqp, out, out_len, ud):
        self.calls += 1
        req = reqp.contents
        # `req` points at the C callback's stack frame; snapshot it before
        # returning or later field reads are stale (layout/argv dependent).
        self.req = Req.from_buffer_copy(reqp.contents)
        self.source = ctypes.string_at(req.source, req.source_len) if req.source else b""
        self.chunkname = ctypes.string_at(req.chunkname, req.chunkname_len) if req.chunkname else b""
        if self.ret == 0:
            out[0] = ctypes.cast(self.buf, ctypes.c_char_p)
            out_len[0] = len(DUMMY)
        return self.ret


def main():
    api = ctypes.CDLL(LIB, mode=ctypes.RTLD_LOCAL)
    setup(api)

    src = b"local x=1\nfunction f(a,b) return a+b+x end\nreturn f\n"
    dump_call = b"return string.dump(f)"

    # 1) No slot: bridge unavailable, no LuaJIT bytes returned.
    L = api.luaL_newstate()
    api.luaL_openlibs(L)
    st, msg = run(api, L, src)
    assert st == 0, msg
    st, msg = run(api, L, dump_call)
    assert st != 0 and b"bridge unavailable" in msg, (st, msg)
    print("1) unregistered: rejected:", msg.decode("utf-8", "replace").splitlines()[-1][:100])
    api.lua_close(L)

    # 2) Fake slot: one call, exact source/metadata, exact returned bytes.
    slot = Slot()
    L = api.luaL_newstate()
    api.luaL_openlibs(L)
    api.lua_ds_set_puc_dump(L, slot.fn, None)
    assert run(api, L, src)[0] == 0
    st, out = run(api, L, dump_call)
    assert st == 0 and out == DUMMY, (st, out)
    assert slot.calls == 1, slot.calls
    assert slot.source == src, (slot.source, src)
    r = slot.req
    assert b"p1a" in slot.chunkname, slot.chunkname
    assert r.firstline == 2, r.firstline
    assert r.numparams == 2 and r.is_vararg == 0 and r.nups == 1, (
        r.numparams, r.is_vararg, r.nups)
    print("2) slot called once; source exact; metadata =",
          (r.firstline, r.numparams, r.is_vararg, r.nups), "; output exact")

    # 3) Non-zero slot result is a distinguishable error.
    bad = Slot(ret=7)
    L2 = api.luaL_newstate()
    api.luaL_openlibs(L2)
    api.lua_ds_set_puc_dump(L2, bad.fn, None)
    assert run(api, L2, src)[0] == 0
    st, msg = run(api, L2, dump_call)
    assert st != 0 and b"host callback error" in msg, (st, msg)
    assert b"bridge unavailable" not in msg
    print("3) host failure:", msg.decode("utf-8", "replace").splitlines()[-1][:100])
    api.lua_close(L2)

    # 4) clear sources: dump of an already-compiled function fails.
    api.lua_ds_clear_puc_sources(L)
    st, msg = run(api, L, dump_call)
    assert st != 0 and b"source unavailable" in msg, (st, msg)
    print("4a) C clear: source unavailable:", msg.decode("utf-8", "replace").splitlines()[-1][:100])
    # Recompile, then exercise jit.puc_dump_clear().
    assert run(api, L, src)[0] == 0
    st, out = run(api, L, dump_call)
    assert st == 0 and out == DUMMY, (st, out)
    st, msg = run(api, L, b"return jit.puc_dump_clear()")
    assert st == 0, msg
    st, msg = run(api, L, dump_call)
    assert st != 0 and b"source unavailable" in msg, (st, msg)
    print("4b) jit.puc_dump_clear: source unavailable")
    api.lua_close(L)

    # 5) Per-state slots.
    a = api.luaL_newstate()
    b = api.luaL_newstate()
    api.luaL_openlibs(a)
    api.luaL_openlibs(b)
    api.lua_ds_set_puc_dump(a, slot.fn, None)
    assert run(api, a, src)[0] == 0
    assert run(api, b, src)[0] == 0
    sa, oa = run(api, a, dump_call)
    sb, mb = run(api, b, dump_call)
    assert sa == 0 and oa == DUMMY, (sa, oa)
    assert sb != 0 and b"bridge unavailable" in mb, (sb, mb)
    api.lua_ds_set_puc_dump(b, slot.fn, None)
    sb, ob = run(api, b, dump_call)
    assert sb == 0 and ob == DUMMY, (sb, ob)
    print("5) per-state: A registered, B default unavailable, B registration isolated")
    api.lua_close(a)
    api.lua_close(b)
    print("P1a tests PASS")


if __name__ == "__main__":
    main()
