#!/usr/bin/env python3
"""P6b acceptance tests: Lua 5.1 LUA_COMPAT_VARARG implicit 'arg' table.

Three shared libraries are driven through the public C API:

  * artifacts/libluajit-p1a-p4-p6a.so  our VM (patched)
  * artifacts/libluajit.so             stock LuaJIT v2.1 (control)
  * artifacts/liblua51ref-gcc9.so      PUC Lua 5.1.5 (ground truth)

Cases:
  1  vararg function without fixed parameters: arg table, arg.n, arg[i]
  2  zero / many arguments and fresh table per call
  3  fixed parameters are excluded from arg
  4  body uses '...': PUC clears VARARG_NEEDSARG -> arg is nil
  5  '...' only in a nested function does not clear outer arg
  6  named parameter 'arg', local 'arg' shadow, upvalue capture
  7  strict-like _G metatable and DST runmodfn/unpack(arg) forwarding
  8  main chunk keeps the global 'arg', never an implicit local
  9  proto metadata: numparams stays the fixed parameter count (P1a bridge)
 10  JIT: hot vararg calls and loops keep the same results
 11  Lua 5.1 debug surface parity for builtin library functions
     (debug.getinfo/string.dump/tostring/short_src/tailcall/getlocal)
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


class Lib:
    def __init__(self, path):
        self.path = path
        self.api = ctypes.CDLL(path, mode=ctypes.RTLD_LOCAL)
        a = self.api
        a.luaL_newstate.restype = ctypes.c_void_p
        a.luaL_newstate.argtypes = []
        a.luaL_openlibs.argtypes = [ctypes.c_void_p]
        a.luaL_loadbuffer.restype = ctypes.c_int
        a.luaL_loadbuffer.argtypes = [
            ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t,
            ctypes.c_char_p,
        ]
        a.lua_pcall.restype = ctypes.c_int
        a.lua_pcall.argtypes = [
            ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
        a.lua_tolstring.restype = ctypes.c_char_p
        a.lua_tolstring.argtypes = [
            ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_size_t)]
        a.lua_close.restype = None
        a.lua_close.argtypes = [ctypes.c_void_p]

    def eval(self, src):
        buf = src.encode("utf-8")
        L = self.api.luaL_newstate()
        if not L:
            raise RuntimeError("luaL_newstate failed for " + self.path)
        try:
            self.api.luaL_openlibs(L)
            st = self.api.luaL_loadbuffer(L, buf, len(buf), b"@p6b")
            if st != 0:
                p = self.api.lua_tolstring(L, -1, None)
                return {"status": st,
                        "error": p.decode("utf-8", "replace") if p else ""}
            st = self.api.lua_pcall(L, 0, 1, 0)
            if st != 0:
                p = self.api.lua_tolstring(L, -1, None)
                return {"status": st,
                        "error": p.decode("utf-8", "replace") if p else ""}
            n = ctypes.c_size_t()
            p = self.api.lua_tolstring(L, -1, ctypes.byref(n))
            val = ctypes.string_at(p, n.value).decode("utf-8", "replace") \
                if p else None
            return {"status": 0, "value": val}
        finally:
            self.api.lua_close(L)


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

DUMMY = b"\x1bLua-dummy-from-p6b"


def p1a_dump_meta():
    """Verify the P1a bridge still sees numparams = fixed parameters."""
    api = ctypes.CDLL(PATCHED, mode=ctypes.RTLD_LOCAL)
    api.luaL_newstate.restype = ctypes.c_void_p
    api.luaL_newstate.argtypes = []
    api.luaL_openlibs.argtypes = [ctypes.c_void_p]
    api.luaL_loadbuffer.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p,
    ]
    api.lua_pcall.argtypes = [
        ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
    api.lua_tolstring.restype = ctypes.c_char_p
    api.lua_tolstring.argtypes = [
        ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_size_t)]
    api.lua_close.argtypes = [ctypes.c_void_p]
    api.lua_ds_set_puc_dump.argtypes = [ctypes.c_void_p, DUMPFN, ctypes.c_void_p]
    api.lua_ds_set_puc_dump.restype = None

    seen = {}
    buf = ctypes.create_string_buffer(DUMMY)

    def cb(L, reqp, out, out_len, ud):
        r = reqp.contents
        seen["source"] = ctypes.string_at(r.source, r.source_len) \
            if r.source else b""
        seen["numparams"] = r.numparams
        seen["is_vararg"] = r.is_vararg
        out[0] = ctypes.cast(buf, ctypes.c_char_p)
        out_len[0] = len(DUMMY)
        return 0

    fn = DUMPFN(cb)
    L = api.luaL_newstate()
    api.luaL_openlibs(L)
    api.lua_ds_set_puc_dump(L, fn, None)
    src = (b"local function f(a,b,...) return arg end\n"
           b"return string.dump(f)")
    sbuf = ctypes.create_string_buffer(src)
    results = {}
    results["load"] = api.luaL_loadbuffer(L, sbuf, len(src), b"@p6b")
    results["call"] = api.lua_pcall(L, 0, 1, 0)
    n = ctypes.c_size_t()
    p = api.lua_tolstring(L, -1, ctypes.byref(n))
    results["out"] = ctypes.string_at(p, n.value) if p else None
    api.lua_close(L)
    results.update(seen)
    results["source_ok"] = seen.get("source") == src
    return results


results = []


def check(name, cond, detail):
    results.append((name, bool(cond), detail))
    print(("PASS  " if cond else "FAIL  ") + name + "  " + detail)


def cmp_case(our, puc, name, src, expected):
    r_our = our.eval(src)
    r_puc = puc.eval(src)
    ok = (r_our.get("status") == 0 and r_our.get("value") == expected and
          r_puc.get("status") == 0 and r_puc.get("value") == expected)
    check(name, ok, "puc=%r patch=%r want=%r" %
          (r_puc.get("value", r_puc.get("error")),
           r_our.get("value", r_our.get("error")), expected))


def main():
    for p in (PATCHED, STOCK, PUC):
        if not os.path.exists(p):
            print("missing artifact: " + p)
            return 1
    our = Lib(PATCHED)
    stock = Lib(STOCK)
    puc = Lib(PUC)

    # 1) Basic implicit arg table with no fixed parameters.
    cmp_case(our, puc, "1a basic arg table",
             "local function f(...) local a=arg; "
             "return type(a), a.n, tostring(a[1]), tostring(a[2]), "
             "tostring(a[3]) end; "
             "return table.concat({f(10,20)}, ',')",
             "table,2,10,20,nil")
    r_stock = stock.eval(
        "local function f(...) return type(arg) end; return f(10,20)")
    check("1b stock LuaJIT control: arg is global nil",
          r_stock.get("status") == 0 and r_stock.get("value") == "nil",
          "stock type(arg)=%r" % (r_stock.get("value"),))

    # 2) Zero and many arguments, plus a fresh table per call.
    cmp_case(our, puc, "2a zero arguments",
             "local function f(...) local a=arg; "
             "return type(a), a.n, tostring(a[1]) end; "
             "return table.concat({f()}, ',')",
             "table,0,nil")
    cmp_case(our, puc, "2b many arguments",
             "local function f(...) local a=arg; "
             "return a.n, a[1], a[40] end; "
             "local t={} for i=1,40 do t[i]=i end; "
             "return table.concat({f(unpack(t))}, ',')",
             "40,1,40")
    cmp_case(our, puc, "2c fresh table per call",
             "local function f(...) "
             "if arg[1]==nil then arg[1]=1 else arg[1]=arg[1]+1 end; "
             "return arg[1] end; "
             "local a,b,c=f(),f(),f(); "
             "return table.concat({a,b,c}, ',')",
             "1,1,1")

    # 3) Fixed parameters are not part of arg; 'self' is a fixed parameter.
    cmp_case(our, puc, "3a fixed args excluded",
             "local function f(a,b,...) local x=arg; "
             "return a, b, x.n, tostring(x[1]), tostring(x[2]), "
             "tostring(x[3]) end; "
             "return table.concat({f(1,2,3,4)}, ',')",
             "1,2,2,3,4,nil")
    cmp_case(our, puc, "3b missing extra args",
             "local function f(a,b,...) local x=arg; "
             "return a, b, x.n, tostring(x[1]) end; "
             "return table.concat({f(1,2)}, ',')",
             "1,2,0,nil")
    cmp_case(our, puc, "3c method self excluded",
             "local t={k='K'}; function t:m(...) "
             "return self.k, arg.n, arg[1], arg[2] end; "
             "return table.concat({t:m(9,8)}, ',')",
             "K,2,9,8")

    # 4) If the body uses '...', PUC clears VARARG_NEEDSARG: arg is nil.
    cmp_case(our, puc, "4a body uses dots -> arg nil",
             "local function f(...) local a=arg; "
             "return tostring(a), select('#',...), ... end; "
             "return table.concat({f(1,2)}, ',')",
             "nil,2,1,2")
    cmp_case(our, puc, "4b dots after arg read -> arg nil",
             "local function f(...) local a=arg; local b={...}; "
             "return tostring(a), b[1] end; "
             "return table.concat({f(7)}, ',')",
             "nil,7")
    cmp_case(our, puc, "4c nested vararg arg independent",
             "local function f(...) return arg.n, "
             "(function(...) return arg.n, arg[1] end)(9,8) "
             "end; return table.concat({f(1,2)}, ',')",
             "2,2,9")

    # 5) '...' only in a nested function does not clear the outer arg.
    cmp_case(our, puc, "5 nested dots keep outer arg",
             "local function f(...) "
             "local g=function(...) return select('#',...) end; "
             "return type(arg), arg.n, g(9,8,7) end; "
             "return table.concat({f(1,2)}, ',')",
             "table,2,3")

    # 6) Name shadowing / PUC parameter name collision / upvalues.
    cmp_case(our, puc, "6a parameter named arg is shadowed by implicit arg",
             "local function f(arg, ...) "
             "return type(arg), arg.n, arg[1], arg[2] end; "
             "return table.concat({f('P',10,20)}, ',')",
             "table,2,10,20")
    cmp_case(our, puc, "6b local arg shadows implicit arg",
             "local function f(...) local x=arg.n; local arg=5; "
             "return x, arg end; "
             "return table.concat({f(1,2)}, ',')",
             "2,5")
    cmp_case(our, puc, "6c outer local arg is shadowed inside vararg f",
             "local arg='outer'; local function f(...) "
             "return type(arg), arg.n end; "
             "return table.concat({f(1,2)}, ',')",
             "table,2")
    cmp_case(our, puc, "6d closure captures arg as upvalue",
             "local function f(...) "
             "return function() return arg.n, arg[2] end end; "
             "local g=f(8,9); return table.concat({g()}, ',')",
             "2,9")
    cmp_case(our, puc, "6e assignment to arg",
             "local function f(...) arg.n=99; arg[1]='x'; "
             "return arg.n, arg[1] end; "
             "return table.concat({f(1)}, ',')",
             "99,x")

    # 7) strict.lua and DST runmodfn(unpack(arg)) pattern.
    strict_src = (
        "setmetatable(_G,{__index=function(_,k) "
        "error(\"variable '\"..k..\"' is not declared\") end}); "
        "local function f(...) return arg[1], arg.n end; "
        "return table.concat({f(42,43)}, ',')")
    cmp_case(our, puc, "7a strict-like metatable", strict_src, "42,2")
    r_stock = stock.eval(strict_src)
    check("7b stock strict control fails on undeclared arg",
          r_stock.get("status") != 0 and
          "is not declared" in r_stock.get("error", ""),
          "stock=%r" % (r_stock.get("error", r_stock.get("value")),))
    dst_src = (
        "local function runmodfn(fn,modtype) return (function(...) "
        "if fn then local status,r=xpcall(function() "
        "return fn(unpack(arg)) end, debug.traceback); "
        "return status,r end end) end; "
        "local g=runmodfn(function(a,b,c) return a+b+c end,'mod'); "
        "local ok,v=g(1,2,3); "
        "return tostring(ok)..','..tostring(v)")
    cmp_case(our, puc, "7c DST runmodfn unpack(arg)", dst_src, "true,6")
    r_stock = stock.eval(dst_src)
    check("7d stock DST pattern fails as reported",
          r_stock.get("status") == 0 and
          r_stock.get("value", "").startswith("false,"),
          "stock=%r" % (r_stock.get("value"),))

    # 8) Main chunk never gets an implicit arg local.
    cmp_case(our, puc, "8a main chunk uses global arg",
             "arg='GLOBAL'; return arg", "GLOBAL")
    cmp_case(our, puc, "8b main chunk dots without implicit arg",
             "local arg='L'; return tostring(arg)..','..select('#',...)",
             "L,0")
    cmp_case(our, puc, "8c non-vararg function sees global arg",
             "arg='G'; local function g() return arg end; return g()", "G")

    # 9) Proto metadata: numparams excludes the implicit arg slot.
    r_meta = our.eval(
        "local function f(a,b,...) return arg end; "
        "local i=require('jit.util').funcinfo(f); "
        "return tostring(i.params)..','..tostring(i.isvararg)")
    check("9a funcinfo numparams=2 isvararg=true",
          r_meta.get("status") == 0 and r_meta.get("value") == "2,true",
          "patch=%r" % (r_meta.get("value", r_meta.get("error")),))
    r_dump = p1a_dump_meta()
    check("9b P1a dump bridge numparams=2 is_vararg=1 source exact",
          r_dump.get("load") == 0 and r_dump.get("call") == 0 and
          r_dump.get("out") == DUMMY and r_dump.get("numparams") == 2 and
          r_dump.get("is_vararg") == 1 and r_dump.get("source_ok"),
          "numparams=%r is_vararg=%r source_ok=%r" %
          (r_dump.get("numparams"), r_dump.get("is_vararg"),
           r_dump.get("source_ok")))

    # 10) JIT hot vararg calls and a loop inside a vararg function.
    r_jit = our.eval(
        "jit.on(); local function f(...) local a=arg; "
        "return a.n + a[1] end; "
        "local s=0; for i=1,20000 do s=s+f(i,2) end; return tostring(s)")
    check("10a JIT hot vararg calls",
          r_jit.get("status") == 0 and r_jit.get("value") == "200050000",
          "patch=%r" % (r_jit.get("value", r_jit.get("error")),))
    r_jit2 = our.eval(
        "jit.on(); local function f(n,...) local a=arg; "
        "local s=0; for i=1,n do s=s+a[1] end; "
        "return s, a.n end; "
        "local s,n=f(50000,5,6); return tostring(s)..','..tostring(n)")
    check("10b JIT loop inside vararg function",
          r_jit2.get("status") == 0 and r_jit2.get("value") == "250000,2",
          "patch=%r" % (r_jit2.get("value", r_jit2.get("error")),))

    # 11) Lua 5.1 debug-surface parity: LuaJIT implements some library
    # functions (string.len etc.) as Lua protos with firstline == ~0.
    # PUC 5.1 presents them as C functions; DaxSg/Hercules obfuscated mods
    # check this (and string.dump on them) and otherwise take a trap path.
    cmp_case(our, puc, "11a getinfo builtin lib fn looks like C",
             "local i=debug.getinfo(string.len,'S'); "
             "return table.concat({i.what,i.source,i.short_src,"
             "tostring(i.linedefined),tostring(i.lastlinedefined)},',')",
             "C,=[C],[C],-1,-1")
    r_stock = stock.eval("return debug.getinfo(string.len,'S').what")
    check("11b stock LuaJIT control: builtin lib fn is Lua",
          r_stock.get("status") == 0 and r_stock.get("value") != "C",
          "stock what=%r" % (r_stock.get("value"),))
    cmp_case(our, puc, "11c string.dump rejects builtin lib fn",
             "local ok,e=pcall(string.dump,string.len); "
             "return tostring(ok)..','..tostring(e)",
             "false,unable to dump given function")
    r_stock = stock.eval(
        "local ok,e=pcall(string.dump,string.len); "
        "return tostring(ok)..','..type(e)")
    check("11d stock LuaJIT control: string.dump succeeds on builtin",
          r_stock.get("status") == 0 and r_stock.get("value") == "true,string",
          "stock=%r" % (r_stock.get("value"),))
    cmp_case(our, puc, "11e getinfo 'u' has only nups (Lua 5.1)",
             "local i=debug.getinfo(print,'u'); local ks={} "
             "for k in pairs(i) do ks[#ks+1]=k end table.sort(ks) "
             "return table.concat(ks,',')",
             "nups")
    cmp_case(our, puc, "11f tostring(function) uses pointer form",
             "local s=tostring(print); "
             "return (s:match('^function: 0x%x+$') and 'fnptr') or s",
             "fnptr")
    cmp_case(our, puc, "11g short_src PUC truncation",
             "local f=assert(loadstring("
             "'return debug.getinfo(1,\"S\").short_src',"
             "'../mods/workshop-1991746508/modworldgenmain.lua')); "
             "return f()",
             '[string "../mods/workshop-1991746508/modworldgenmain..."]')
    cmp_case(our, puc, "11h main chunk linedefined/lastlinedefined=0",
             "local i=debug.getinfo(1,'S'); "
             "return table.concat({i.what,tostring(i.linedefined),"
             "tostring(i.lastlinedefined)},',')",
             "main,0,0")
    cmp_case(our, puc, "11i tailcall frame has no name",
             "local function J() local i=debug.getinfo(1,'n'); "
             "return tostring(i.name)..','..tostring(i.namewhat) end; "
             "local function caller() return J() end; return caller()",
             "nil,")
    cmp_case(our, puc, "11j getlocal C-frame extra slot in call hook",
             "local seen='none'; local function hook() "
             "local n,v=debug.getlocal(2,2); "
             "if n then seen=tostring(n)..','..type(v) end; "
             "debug.sethook() end; debug.sethook(hook,'c'); "
             "local f=loadstring('return 1'); debug.sethook(); "
             "return tostring(seen)",
             "(*temporary),table")

    failed = [n for n, ok, _ in results if not ok]
    print("SUMMARY passed=%d failed=%d" % (len(results) - len(failed),
                                           len(failed)))
    if failed:
        print("failed: " + ", ".join(failed))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
