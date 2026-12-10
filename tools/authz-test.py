#!/usr/bin/env python3
"""Authz/surface acceptance tests for assets/luajit_surface.lua.

Runs one LuaJIT state from artifacts/libluajit-p1a.so and evaluates a table of
positive/negative cases.  Prints PASS/FAIL lines plus a summary.
"""
import ctypes
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
LIB = os.path.join(ROOT, "artifacts", "libluajit-p1a.so")
SURFACE = os.path.join(ROOT, "assets", "luajit_surface.lua")


def main():
    api = ctypes.CDLL(LIB, mode=ctypes.RTLD_LOCAL)
    api.luaL_newstate.restype = ctypes.c_void_p
    api.luaL_newstate.argtypes = []
    api.luaL_openlibs.argtypes = [ctypes.c_void_p]
    api.luaL_loadbuffer.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p
    ]
    api.lua_pcall.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
    api.lua_setfield.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_char_p]
    api.lua_tolstring.argtypes = [
        ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_size_t)
    ]
    api.lua_tolstring.restype = ctypes.c_char_p
    api.lua_close.argtypes = [ctypes.c_void_p]

    L = api.luaL_newstate()
    if not L:
        raise SystemExit("luaL_newstate failed")
    api.luaL_openlibs(L)
    src = open(SURFACE, "rb").read()
    st = api.luaL_loadbuffer(L, src, len(src), b"@assets/luajit_surface.lua")
    if st != 0:
        print("load surface failed:", api.lua_tolstring(L, -1, None))
        return 1
    st = api.lua_pcall(L, 0, 1, 0)
    if st != 0:
        print("run surface failed:", api.lua_tolstring(L, -1, None))
        return 1
    api.lua_setfield(L, -10002, b"surface")

    test = r'''
local surface = surface
local passed, failed = 0, 0
local function check(name, fn)
  local ok, err = pcall(fn)
  if ok then
    passed = passed + 1
    print("PASS  " .. name)
  else
    failed = failed + 1
    print("FAIL  " .. name .. "  (" .. tostring(err) .. ")")
  end
end

local function blocks_require(e, modname)
  local ok, err = pcall(e.require, modname)
  assert(not ok, "require(" .. modname .. ") unexpectedly succeeded")
  local msg = tostring(err)
  assert(msg:find("module '" .. modname .. "' not found", 1, true), msg)
end

local function is_callable(v) return type(v) == "function" end
local function is_buffer(v)
  return type(v) == "table" and is_callable(v.new)
end

-- ---- default (unauthorized) environment ---------------------------------
check("plain: jit hidden", function() assert(surface.make_env({name="plain"}).jit == nil) end)
check("plain: bit hidden", function() assert(surface.make_env({name="plain"}).bit == nil) end)
check("plain: ffi hidden", function() assert(surface.make_env({name="plain"}).ffi == nil) end)
check("plain: loadlib hidden", function() assert(surface.make_env({name="plain"}).loadlib == nil) end)
check("plain: package.loadlib hidden", function()
  assert(surface.make_env({name="plain"}).package.loadlib == nil)
end)
check("plain: table.new hidden", function() assert(surface.make_env({name="plain"}).table.new == nil) end)
check("plain: table.clear hidden", function() assert(surface.make_env({name="plain"}).table.clear == nil) end)
check("plain: string.buffer hidden", function()
  assert(surface.make_env({name="plain"}).string.buffer == nil)
end)
check("plain: debug.upvalueid hidden", function()
  assert(surface.make_env({name="plain"}).debug.upvalueid == nil)
end)
check("plain: debug.upvaluejoin hidden", function()
  assert(surface.make_env({name="plain"}).debug.upvaluejoin == nil)
end)
check("plain: newproxy kept", function() assert(is_callable(surface.make_env({name="plain"}).newproxy)) end)
check("plain: _G points to env", function()
  local e = surface.make_env({name="plain"}); assert(e._G == e)
end)
check("plain: package.preload.ffi removed", function()
  assert(surface.make_env({name="plain"}).package.preload.ffi == nil)
end)
check("plain: package.preload jit/table/string removed", function()
  local p = surface.make_env({name="plain"}).package.preload
  assert(p["jit"] == nil and p["jit.util"] == nil and p["jit.profile"] == nil)
  assert(p["bit"] == nil and p["table.new"] == nil and p["table.clear"] == nil)
  assert(p["string.buffer"] == nil)
end)
check("plain: package.loaded jit/bit/ffi removed", function()
  local l = surface.make_env({name="plain"}).package.loaded
  assert(l["ffi"] == nil and l["bit"] == nil and l["jit"] == nil)
end)
check("plain: require ffi stock error", function()
  blocks_require(surface.make_env({name="plain"}), "ffi")
end)
check("plain: require bit stock error", function()
  blocks_require(surface.make_env({name="plain"}), "bit")
end)
check("plain: require jit stock error", function()
  blocks_require(surface.make_env({name="plain"}), "jit")
end)
check("plain: require jit.util stock error", function()
  blocks_require(surface.make_env({name="plain"}), "jit.util")
end)
check("plain: require table.new stock error", function()
  blocks_require(surface.make_env({name="plain"}), "table.new")
end)
check("plain: require string.buffer stock error", function()
  blocks_require(surface.make_env({name="plain"}), "string.buffer")
end)
check("plain: require other module still works", function()
  local e = surface.make_env({name="plain"})
  assert(type(e.require("string")) == "table")
end)

-- ---- authorization is only declarations_compat ---------------------------
check("false does not authorize", function()
  assert(surface.make_env({luajit_compatible=false}).jit == nil)
end)
check("string 'true' does not authorize", function()
  assert(surface.make_env({luajit_compatible="true"}).jit == nil)
end)
check("empty table grants nothing", function()
  local e = surface.make_env({luajit_compatible={}})
  assert(e.jit == nil and e.bit == nil)
  blocks_require(e, "ffi")
end)
check("name containing luajit does not authorize", function()
  local e = surface.make_env({name="my_luajit_mod"})
  assert(e.jit == nil and e.bit == nil)
end)
check("EnabledJIT/HideGlobalJIT do not authorize", function()
  local e = surface.make_env({name="flags", EnabledJIT=true, HideGlobalJIT=false})
  assert(e.jit == nil and e.bit == nil)
  blocks_require(e, "ffi")
end)
check("call stack does not authorize", function()
  local function mod_entry() return surface.make_env({name="stacked"}) end
  assert(mod_entry().jit == nil)
end)

-- ---- full authorization --------------------------------------------------
check("true: jit visible", function()
  assert(type(surface.make_env({luajit_compatible=true}).jit) == "table")
end)
check("true: bit visible", function()
  assert(type(surface.make_env({luajit_compatible=true}).bit) == "table")
end)
check("true: debug extensions visible", function()
  local d = surface.make_env({luajit_compatible=true}).debug
  assert(is_callable(d.upvalueid) and is_callable(d.upvaluejoin))
end)
check("true: table extensions visible", function()
  local e = surface.make_env({luajit_compatible=true})
  assert(is_callable(e.table.new) and is_callable(e.table.clear))
  assert(is_buffer(e.string.buffer))
end)
check("true: require ffi works", function()
  local e = surface.make_env({luajit_compatible=true})
  local ok, ffi = pcall(e.require, "ffi")
  assert(ok and type(ffi) == "table")
end)
check("true: require bit/jit/jit.util/table.new/string.buffer works", function()
  local e = surface.make_env({luajit_compatible=true})
  assert(type(e.require("bit")) == "table")
  assert(type(e.require("jit")) == "table")
  assert(type(e.require("jit.util")) == "table")
  assert(is_callable(e.require("table.new")))
  assert(is_buffer(e.require("string.buffer")))
end)

-- ---- per-field table grants ---------------------------------------------
check("table {ffi=true}: only ffi", function()
  local e = surface.make_env({luajit_compatible={ffi=true}})
  assert(e.jit == nil and e.bit == nil)
  assert(e.table.new == nil and e.string.buffer == nil)
  local ok, ffi = pcall(e.require, "ffi")
  assert(ok and type(ffi) == "table")
  blocks_require(e, "jit")
  blocks_require(e, "table.new")
end)
check("table {jit=true}: only jit", function()
  local e = surface.make_env({luajit_compatible={jit=true}})
  assert(type(e.jit) == "table")
  assert(e.bit == nil and e.table.new == nil)
  assert(type(e.require("jit.util")) == "table")
  blocks_require(e, "ffi")
  blocks_require(e, "bit")
end)
check("table {table=true}: only table extensions", function()
  local e = surface.make_env({luajit_compatible={table=true}})
  assert(is_callable(e.table.new) and is_callable(e.table.clear))
  assert(is_callable(e.require("table.new")))
  assert(e.jit == nil and e.string.buffer == nil)
  blocks_require(e, "ffi")
  blocks_require(e, "string.buffer")
end)
check("table {string=true}: only string.buffer", function()
  local e = surface.make_env({luajit_compatible={string=true}})
  assert(is_buffer(e.string.buffer))
  assert(is_buffer(e.require("string.buffer")))
  assert(e.table.new == nil)
  blocks_require(e, "table.new")
end)
check("table {debug=true}: only debug extensions", function()
  local e = surface.make_env({luajit_compatible={debug=true}})
  assert(is_callable(e.debug.upvalueid))
  assert(e.jit == nil and e.table.new == nil)
end)
check("table {loadlib=true}: only loadlib", function()
  local e = surface.make_env({luajit_compatible={loadlib=true}})
  assert(is_callable(e.package.loadlib))
  assert(is_callable(e.loadlib))
  assert(e.jit == nil)
  blocks_require(e, "ffi")
end)
check("table {extensions=true}: table/string/debug only", function()
  local e = surface.make_env({luajit_compatible={extensions=true}})
  assert(is_callable(e.table.new) and is_buffer(e.string.buffer))
  assert(is_callable(e.debug.upvalueid))
  assert(e.jit == nil and e.bit == nil)
  blocks_require(e, "ffi")
end)
check("table {ffi=true,jit=true}: both", function()
  local e = surface.make_env({luajit_compatible={ffi=true, jit=true}})
  assert(type(e.jit) == "table")
  assert(type(e.require("ffi")) == "table")
end)

check("plain: package.loaders cannot bypass", function()
  local e = surface.make_env({name="loader_gate"})
  for i = 1, #e.package.loaders do
    local ok, res = pcall(e.package.loaders[i], "ffi")
    assert(not ok or type(res) ~= "function",
      "loader " .. i .. " returned an ffi loader")
  end
  assert(type(require("ffi")) == "table")  -- global loader still intact
end)
check("plain after grants: still hidden", function()
  local e = surface.make_env({name="late_plain"})
  assert(e.jit == nil and e.bit == nil)
  assert(e.table.new == nil and e.string.buffer == nil)
  blocks_require(e, "ffi")
end)
check("plain env does not mutate global package", function()
  local e = surface.make_env({name="isolated"})
  blocks_require(e, "ffi")
  assert(type(require) == "function")
  local ffi = require("ffi")
  assert(type(ffi) == "table")
  assert(type(jit) == "table" and type(bit) == "table")
end)

check("plain: global loaded cache cannot bypass", function()
  assert(type(require("ffi")) == "table")
  local e = surface.make_env({name="after_cache"})
  assert(e.package.loaded.ffi == nil)
  blocks_require(e, "ffi")
  blocks_require(e, "table.new")
end)

print(string.format("SUMMARY passed=%d failed=%d", passed, failed))
if failed ~= 0 then error("authz tests failed") end
'''.encode()
    st = api.luaL_loadbuffer(L, test, len(test), b"@authz_test")
    if st != 0:
        print("load test failed:", api.lua_tolstring(L, -1, None))
        return 1
    st = api.lua_pcall(L, 0, 0, 0)
    if st != 0:
        print("test failed:", api.lua_tolstring(L, -1, None))
        return 1
    api.lua_close(L)
    return 0


if __name__ == "__main__":
    sys.exit(main())
