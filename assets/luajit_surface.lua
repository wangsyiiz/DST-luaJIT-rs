-- dstjit LuaJIT surface scrub, version 2
-- Written for DST-luaJIT-rs. This is an original policy implementation, not
-- a copy of any upstream Lua file.
--
-- Public API:
--   surface.declares_compat(modinfo) -> boolean|table|nil
--   surface.make_env(modinfo)        -> sandboxed environment
--
-- Authorization comes only from modinfo.luajit_compatible:
--   true  -> full LuaJIT surface (jit, bit, ffi, extensions, loadlib)
--   table -> per-field grants: {ffi=true}, {jit=true}, {bit=true},
--            {table=true}, {string=true}, {debug=true}, {loadlib=true},
--            or {extensions=true} for the table/string/debug set
--   other -> no LuaJIT surface
--
-- Nothing here inspects mod names, call stacks, or JIT enable/global flags.

local surface = { _VERSION = "dstjit-luajit-surface-2" }

local base_G = _G
local base_require = require
local base_package = package

-- LuaJIT ships these as built-in or preloaded modules.  A sandboxed require
-- gates them by name; it never consults the caller's stack or module name.
local LJ_MODULES = {
  ["ffi"] = "ffi",
  ["bit"] = "bit",
  ["jit"] = "jit",
  ["jit.opt"] = "jit",
  ["jit.util"] = "jit",
  ["jit.profile"] = "jit",
  ["table.new"] = "table",
  ["table.clear"] = "table",
  ["table.clone"] = "table",
  ["string.buffer"] = "string",
}

local function copy_table(t)
  local c = {}
  if type(t) == "table" then
    for k, v in pairs(t) do c[k] = v end
  end
  return c
end

function surface.declares_compat(modinfo)
  if type(modinfo) ~= "table" then return nil end
  local v = modinfo.luajit_compatible
  if v == true or type(v) == "table" then return v end
  return nil
end

local function allowed(grants, all, feature)
  if all then return true end
  if type(grants) ~= "table" then return false end
  if grants[feature] == true then return true end
  -- `extensions = true` is shorthand for the table/string/debug set.
  if grants.extensions == true
    and (feature == "table" or feature == "string" or feature == "debug") then
    return true
  end
  return false
end

local function make_require(grants, all, env_pkg)
  return function(name)
    local need = LJ_MODULES[name]
    if need and not allowed(grants, all, need) then
      error("module '" .. tostring(name) .. "' not found", 2)
    end
    local v = base_require(name)
    if env_pkg ~= nil and env_pkg.loaded ~= nil and name ~= nil then
      env_pkg.loaded[name] = v
    end
    return v
  end
end

-- Copy a package map and drop every LuaJIT module the grants do not cover.
local function scrub_modules(map, grants, all)
  local c = copy_table(map)
  for name, need in pairs(LJ_MODULES) do
    if not allowed(grants, all, need) then c[name] = nil end
  end
  return c
end

-- Gate package.loaders as well: loader[1] reads the global preload table via
-- its C environment, so a raw loader call must not be able to skip `require`.
local function gate_loaders(loaders, grants, all)
  local out = {}
  if type(loaders) ~= "table" then return out end
  for i = 1, #loaders do
    local loader = loaders[i]
    if type(loader) == "function" then
      out[i] = function(name, ...)
        local need = LJ_MODULES[name]
        if need and not allowed(grants, all, need) then
          return "\n\tno field package.preload['" .. tostring(name) .. "']"
        end
        return loader(name, ...)
      end
    else
      out[i] = loader
    end
  end
  return out
end

-- LuaJIT installs some extensions lazily through package.preload.  When a
-- grant covers one, make it visible in the env's copy of the library.
local function take_ext(current, modname)
  if current ~= nil then return current end
  local ok, fn = pcall(base_require, modname)
  if ok then return fn end
  return nil
end

function surface.make_env(modinfo)
  local grants = surface.declares_compat(modinfo)
  local all = grants == true
  local function allow(feature)
    return allowed(grants, all, feature)
  end

  local env = {}
  for k, v in pairs(base_G) do
    if k ~= "jit" and k ~= "ffi" and k ~= "bit" and k ~= "loadlib"
      and k ~= "upvalueid" and k ~= "upvaluejoin" then
      env[k] = v
    end
  end
  env._G = env

  -- PUC 5.1 newproxy stays; LuaJIT's jit/bit/ffi extensions do not.
  env.newproxy = base_G.newproxy

  local tbl = copy_table(base_G.table)
  if not allow("table") then
    tbl.new = nil
    tbl.clear = nil
    tbl.clone = nil
  else
    tbl.new = take_ext(tbl.new, "table.new")
    tbl.clear = take_ext(tbl.clear, "table.clear")
    if base_package.preload["table.clone"] ~= nil then
      tbl.clone = take_ext(tbl.clone, "table.clone")
    end
  end
  env.table = tbl

  local str = copy_table(base_G.string)
  if not allow("string") then
    str.buffer = nil
  else
    str.buffer = take_ext(str.buffer, "string.buffer")
  end
  env.string = str

  local dbg = copy_table(base_G.debug)
  if not allow("debug") then
    dbg.upvalueid = nil
    dbg.upvaluejoin = nil
  end
  env.debug = dbg

  local pkg = copy_table(base_package)
  pkg.loaded = scrub_modules(base_package.loaded, grants, all)
  pkg.preload = scrub_modules(base_package.preload, grants, all)
  pkg.loaders = gate_loaders(base_package.loaders, grants, all)
  if base_package.searchers ~= nil then
    pkg.searchers = gate_loaders(base_package.searchers, grants, all)
  end
  pkg.loadlib = allow("loadlib") and base_package.loadlib or nil
  env.package = pkg
  env.require = make_require(grants, all, pkg)

  if allow("jit") then env.jit = base_G.jit end
  if allow("bit") then env.bit = base_G.bit end
  if allow("loadlib") then
    env.loadlib = base_G.loadlib or base_package.loadlib
  end
  if allow("debug") then
    env.upvalueid = base_G.upvalueid or env.debug.upvalueid
    env.upvaluejoin = base_G.upvaluejoin or env.debug.upvaluejoin
  end

  return env
end

return surface
