#!/usr/bin/env python3
"""P6a acceptance tests: load(reader) retries its first EOF once.

Three shared libraries are driven through the public C API with a counting
lua_Reader:

  * artifacts/libluajit-p1a-p4-p6a.so  our VM (patched)
  * artifacts/libluajit.so             stock LuaJIT v2.1 (control)
  * artifacts/liblua51ref-gcc9.so      PUC Lua 5.1.5 (ground truth)

Cases:
  a  first reader call returns EOF, second returns "return 42"
  b  normal reader: one buffer with the whole source, then EOF
  c  normal reader in two buffers, then EOF

The PUC reference is the behavioural oracle: for a first-call EOF it calls
the reader twice and still compiles the chunk delivered by the second call.
"""
import ctypes
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
ART = os.path.join(ROOT, "artifacts")

PATCHED = os.path.join(ART, "libluajit-p1a-p4-p6a.so")
STOCK = os.path.join(ART, "libluajit.so")
PUC = os.path.join(ART, "liblua51ref-gcc9.so")

READER = ctypes.CFUNCTYPE(
    ctypes.c_char_p, ctypes.c_void_p, ctypes.c_void_p,
    ctypes.POINTER(ctypes.c_size_t),
)


class Lib:
    def __init__(self, path):
        self.path = path
        self.api = ctypes.CDLL(path, mode=ctypes.RTLD_LOCAL)
        a = self.api
        a.luaL_newstate.restype = ctypes.c_void_p
        a.luaL_newstate.argtypes = []
        a.lua_load.restype = ctypes.c_int
        a.lua_load.argtypes = [
            ctypes.c_void_p, READER, ctypes.c_void_p, ctypes.c_char_p]
        a.lua_pcall.restype = ctypes.c_int
        a.lua_pcall.argtypes = [
            ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
        a.lua_type.restype = ctypes.c_int
        a.lua_type.argtypes = [ctypes.c_void_p, ctypes.c_int]
        a.lua_tonumber.restype = ctypes.c_double
        a.lua_tonumber.argtypes = [ctypes.c_void_p, ctypes.c_int]
        a.lua_tolstring.restype = ctypes.c_char_p
        a.lua_tolstring.argtypes = [
            ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_size_t)]
        a.lua_close.restype = None
        a.lua_close.argtypes = [ctypes.c_void_p]

    def load_reader(self, chunks, chunkname=b"=p6a"):
        """Run lua_load + lua_pcall(0,1,0). chunks: bytes or None (EOF)."""
        bufs = [ctypes.create_string_buffer(c) for c in chunks if c is not None]
        sizes = [len(c) for c in chunks if c is not None]
        bufs_by_index = {}
        j = 0
        for i, c in enumerate(chunks):
            if c is not None:
                bufs_by_index[i] = j
                j += 1
        calls = [0]

        def cb(L, ud, szp):
            i = calls[0]
            calls[0] += 1
            if i >= len(chunks) or chunks[i] is None:
                szp[0] = 0
                return None
            k = bufs_by_index[i]
            szp[0] = sizes[k]
            return ctypes.addressof(bufs[k])

        reader = READER(cb)
        L = self.api.luaL_newstate()
        if not L:
            raise RuntimeError("luaL_newstate failed for " + self.path)
        try:
            st = self.api.lua_load(L, reader, None, chunkname)
            err = None
            if st != 0:
                p = self.api.lua_tolstring(L, -1, None)
                err = p.decode("utf-8", "replace") if p else "<no message>"
                return {"status": st, "error": err, "calls": calls[0],
                        "value": None, "ran": False}
            st2 = self.api.lua_pcall(L, 0, 1, 0)
            if st2 != 0:
                p = self.api.lua_tolstring(L, -1, None)
                err = p.decode("utf-8", "replace") if p else "<no message>"
                return {"status": st2, "error": err, "calls": calls[0],
                        "value": None, "ran": False}
            t = self.api.lua_type(L, -1)
            value = None if t == 0 else self.api.lua_tonumber(L, -1)
            return {"status": 0, "error": None, "calls": calls[0],
                    "value": value, "ran": True}
        finally:
            self.api.lua_close(L)


results = []


def check(name, cond, detail):
    results.append((name, bool(cond), detail))
    print(("PASS  " if cond else "FAIL  ") + name + "  " + detail)


def main():
    for p in (PATCHED, STOCK, PUC):
        if not os.path.exists(p):
            print("missing artifact: " + p)
            return 1

    our = Lib(PATCHED)
    stock = Lib(STOCK)
    puc = Lib(PUC)

    # (a) first EOF, then source. PUC 5.1 makes three calls here: the
    # signature probe, the fill that delivers the source, and the usual
    # terminal EOF fill. The retry is the second call; matching PUC is what
    # matters, so compare against the measured PUC count.
    chunks = [None, b"return 42"]
    r_our = our.load_reader(chunks)
    r_stock = stock.load_reader(chunks)
    r_puc = puc.load_reader(chunks)
    print("a  first-EOF reader calls: our=%d stock=%d puc=%d"
          % (r_our["calls"], r_stock["calls"], r_puc["calls"]))
    check("a1 our VM retries and runs the second buffer",
          r_our["status"] == 0 and r_our["ran"] and r_our["value"] == 42
          and r_our["calls"] == r_puc["calls"],
          "calls=%d value=%r" % (r_our["calls"], r_our["value"]))
    check("a2 stock LuaJIT keeps one call and yields an empty chunk",
          r_stock["status"] == 0 and r_stock["ran"]
          and r_stock["value"] is None and r_stock["calls"] == 1,
          "calls=%d value=%r" % (r_stock["calls"], r_stock["value"]))
    check("a3 PUC 5.1 ground truth: compiles and runs the second buffer",
          r_puc["status"] == 0 and r_puc["ran"] and r_puc["value"] == 42
          and r_puc["calls"] == 3,
          "calls=%d value=%r" % (r_puc["calls"], r_puc["value"]))
    check("a4 our VM matches PUC on (status, value, calls)",
          (r_our["status"], r_our["value"], r_our["calls"]) ==
          (r_puc["status"], r_puc["value"], r_puc["calls"]),
          "our=(%d,%r,%d) puc=(%d,%r,%d)"
          % (r_our["status"], r_our["value"], r_our["calls"],
             r_puc["status"], r_puc["value"], r_puc["calls"]))

    # (a') first EOF and the retry also sees EOF: exactly two calls, then the
    # empty chunk. This is the "PUC calls the reader twice" shape documented
    # upstream, and the retry must not repeat beyond that.
    dollar = [None]
    e_our = our.load_reader(dollar)
    e_stock = stock.load_reader(dollar)
    e_puc = puc.load_reader(dollar)
    print("a' all-EOF reader calls: our=%d stock=%d puc=%d"
          % (e_our["calls"], e_stock["calls"], e_puc["calls"]))
    check("a5 all-EOF: our VM retries exactly once (2 calls, empty chunk)",
          e_our["status"] == 0 and e_our["ran"] and e_our["value"] is None
          and e_our["calls"] == 2 and e_puc["calls"] == 2,
          "our=%d puc=%d stock=%d"
          % (e_our["calls"], e_puc["calls"], e_stock["calls"]))

    # (b) normal reader: whole source in one buffer.
    one = [b"return 42"]
    n_our = our.load_reader(one)
    n_stock = stock.load_reader(one)
    n_puc = puc.load_reader(one)
    print("b  one-buffer reader calls: our=%d stock=%d puc=%d"
          % (n_our["calls"], n_stock["calls"], n_puc["calls"]))
    check("b1 our VM: one-buffer reader unchanged (value 42, same call count)",
          n_our["value"] == 42 and n_our["calls"] == n_stock["calls"] == 2,
          "our=%d stock=%d" % (n_our["calls"], n_stock["calls"]))
    check("b2 PUC agrees on the one-buffer shape",
          n_puc["value"] == 42 and n_puc["calls"] == n_our["calls"],
          "puc=%d our=%d" % (n_puc["calls"], n_our["calls"]))

    # (c) normal reader split over two buffers then EOF.
    two = [b"return ", b"42"]
    t_our = our.load_reader(two)
    t_stock = stock.load_reader(two)
    t_puc = puc.load_reader(two)
    print("c  two-buffer reader calls: our=%d stock=%d puc=%d"
          % (t_our["calls"], t_stock["calls"], t_puc["calls"]))
    check("c1 our VM: multi-buffer reader unchanged",
          t_our["value"] == 42 and t_our["calls"] == t_stock["calls"],
          "our=%d stock=%d value=%r"
          % (t_our["calls"], t_stock["calls"], t_our["value"]))
    check("c2 PUC still accepts the multi-buffer chunk",
          t_puc["value"] == 42,
          "puc calls=%d value=%r" % (t_puc["calls"], t_puc["value"]))

    failed = [n for n, ok, _ in results if not ok]
    print("SUMMARY passed=%d failed=%d" % (len(results) - len(failed), len(failed)))
    if failed:
        print("failed: " + ", ".join(failed))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
