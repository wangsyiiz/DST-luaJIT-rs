#!/usr/bin/env python3
"""P4 acceptance tests for artifacts/libluajit-p1a-p4.so.

Runs one LuaJIT state from the combined P1a+P4 shared library and checks:
  * a 200-upvalue function loads and executes (JIT falls back to interpreter),
  * a 60-upvalue function keeps its old behaviour,
  * a 201-upvalue function is rejected with the new limit message,
  * the JIT still works for the real weather.lua maximum (73 upvalues).
"""
import ctypes
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
LIB = os.environ.get("LUAJIT_TEST_LIB") or os.path.join(
    ROOT, "artifacts", "libluajit-p1a-p4.so")


def main():
    api = ctypes.CDLL(LIB, mode=ctypes.RTLD_LOCAL)
    api.luaL_newstate.restype = ctypes.c_void_p
    api.luaL_newstate.argtypes = []
    api.luaL_openlibs.argtypes = [ctypes.c_void_p]
    api.luaL_loadbuffer.argtypes = [
        ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_char_p
    ]
    api.lua_pcall.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
    api.lua_tolstring.argtypes = [
        ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_size_t)
    ]
    api.lua_tolstring.restype = ctypes.c_char_p
    api.lua_close.argtypes = [ctypes.c_void_p]

    L = api.luaL_newstate()
    if not L:
        raise SystemExit("luaL_newstate failed")
    api.luaL_openlibs(L)

    test = r'''
local ju = require("jit.util")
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

local function build(nx, ny, hot)
  local src = {}
  local function names(p, n) local t = {} for i = 1, n do t[i] = p .. i end return t end
  local function nums(n) local t = {} for i = 1, n do t[i] = tostring(i) end return t end
  local xs, ys = names("x", nx), names("y", ny)
  src[#src+1] = "local " .. table.concat(xs, ",") .. " = " .. table.concat(nums(nx), ",")
  src[#src+1] = "return function()"
  if ny > 0 then
    src[#src+1] = "  local " .. table.concat(ys, ",") .. " = " .. table.concat(nums(ny), ",")
  end
  src[#src+1] = "  return function()"
  local sum = {}
  for _, v in ipairs(xs) do sum[#sum+1] = v end
  for _, v in ipairs(ys) do sum[#sum+1] = v end
  local expr = table.concat(sum, "+")
  if hot then
    src[#src+1] = "    local s = 0"
    src[#src+1] = "    for i = 1, 5000 do s = s + " .. expr .. " end"
    src[#src+1] = "    return s"
  else
    src[#src+1] = "    return " .. expr
  end
  src[#src+1] = "  end"
  src[#src+1] = "end"
  return table.concat(src, "\n")
end

local function compile(srctext)
  local f, err = loadstring(srctext, "@upval")
  if not f then return nil, err end
  return f()
end

local function trace_count()
  local n = 0
  for i = 1, 2000 do if ju.traceinfo(i) then n = n + 1 end end
  return n
end

-- Keep trace bookkeeping out of the measurement loop.
jit.off()
local mid200, err200 = compile(build(100, 100, true))
assert(mid200, err200)
local g200 = mid200()
local before200 = trace_count()
jit.on()
local r200 = g200()
jit.off()
local after200 = trace_count()

local mid73 = compile(build(73, 0, true))
local g73 = mid73()
local before73 = trace_count()
jit.on()
local r73 = g73()
jit.off()
local after73 = trace_count()
jit.on()

local mid60 = compile(build(30, 30, false))
local g60 = mid60()

check("200 upvalues: loads, executes, reports nups=200", function()
  assert(ju.funcinfo(g200).upvalues == 200, ju.funcinfo(g200).upvalues)
  assert(r200 == 5000 * 10100, r200)
end)
check("200 upvalues: JIT falls back (no new traces)", function()
  assert(after200 - before200 == 0, after200 - before200)
end)
check("73 upvalues: still JIT-compiled (new traces > 0)", function()
  assert(ju.funcinfo(g73).upvalues == 73)
  assert(r73 == 5000 * 2701, r73)
  assert(after73 - before73 > 0, after73 - before73)
end)
check("60 upvalues: old behaviour unchanged", function()
  assert(ju.funcinfo(g60).upvalues == 60)
  assert(g60() == 930, g60())
end)
check("201 upvalues: rejected with new limit", function()
  local f, err = loadstring(build(100, 101, false), "@over")
  assert(not f, "201-upvalue chunk unexpectedly loaded")
  assert(tostring(err):find("more than 200 upvalues", 1, true), tostring(err))
end)
check("JIT mode is on by default", function()
  assert(jit.status(), jit.status())
end)

print(string.format("SUMMARY passed=%d failed=%d", passed, failed))
if failed ~= 0 then error("P4 tests failed") end
'''.encode()
    st = api.luaL_loadbuffer(L, test, len(test), b"@p4_test")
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
