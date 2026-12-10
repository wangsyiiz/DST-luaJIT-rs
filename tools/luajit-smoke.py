#!/usr/bin/env python3
"""Minimal dlopen/symbol smoke test for artifacts/libluajit.so."""
import ctypes
import os
import sys

path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
    "artifacts",
    "libluajit.so",
)
lib = ctypes.CDLL(path)
lib.luaL_newstate.restype = ctypes.c_void_p
lib.luaL_newstate.argtypes = []
lib.luaL_openlibs.argtypes = [ctypes.c_void_p]
lib.lua_pcall.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int]
lib.lua_close.argtypes = [ctypes.c_void_p]

L = lib.luaL_newstate()
if not L:
    raise SystemExit("luaL_newstate returned NULL")
lib.luaL_openlibs(L)
lib.lua_close(L)
print("OK: dlopen + luaL_newstate/luaL_openlibs/lua_pcall/lua_close")
