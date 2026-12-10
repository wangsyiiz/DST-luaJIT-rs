# #12a 按“逐点替换”修 ABI 崩点：debug.getsize 注册器 + 哨兵

日期：2026-12-11（Asia/Shanghai）
工作区：`/home/jerry/orca/workspaces/DST-luaJIT-rs/arch`（分支 `jerry/arch`）
目标 exe：`dontstarve_dedicated_server_nullrenderer_x64`
sha256：`17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`

## 0. 结论（先看这里）

1. **`mode=jit` 已到 `World generated`**：默认配置（P1b 桥开启）17.06 s，
   哨兵开启 17.84 s，`mode=game` 14.01 s。
2. **哨兵炸点 = 0**：`DSTJIT_ABI_SENTINEL=1` 本轮给 2 个 JIT state 都写了
   `[L+0x18]=0x1`，引擎没有任何代码再按 PUC `base` 解引用；没有 SIGSEGV。
   按派工单判据（<8）应继续走当前“C 侧逐点替换”路线，不改 LuaJIT 结构。
3. 修掉 debug.getsize 之后还暴露了两类**非 ABI** 问题，已在本单一起处理：
   - 签名单漏了 `lua_insert`/`lua_remove` 等 5 个 API，引擎 PUC 代码直接跑在
     LuaJIT state 上；补齐后不再崩。
   - **栈深必须复现原函数**：任务文字写 `lua_settop(L,-2)`，但原函数先
     `lua_createtable` 多推一格，`settop(-2)` 只弹掉那格，最终把 `"debug"`
     留在栈上。按字面 `settop(-2)` 会多弹一格，Lua 初始化随后报
     `attempt to index a string value`。改为 `settop(-1)`（保持原栈深）后
     World generated。
4. 仍剩一个 **LuaJIT 编译器上限**问题，不是 ABI：
   `components/weather.lua` 的 `OnUpdate` 有 >60 upvalues，LuaJIT 拒绝编译，
   导致 2 次 `module 'components/weather' not found`；`mode=game` 是 0 次。
   这需要上游 `fesily/luajit` 的 dontstarve 分支或提高 LuaJIT parser 的
   upvalue 上限，超出 #12a 的 ABI 范围。

## 1. 签名库：新增 hotfixes（与 API symbols 分开）

`artifacts/signatures_server.json` 新增：

```json
"hotfixes": {
  "engine.register_debug_getsize": {
    "rva": "0x1c8960",
    "pattern": "f3 0f 1e fa 55 48 8d 15 ?? ?? ?? ?? ...",
    "pattern_offset": 0,
    "how": "landmark"
  }
}
```

`dstjit-sig::SignatureDb` 增加 `hotfixes: BTreeMap<String, Hotfix>`，
`load_frozen` 解析同一套 pattern/FDE 形状；`validate()` 校验 name/rva/pattern。
`verify_binary()` 也检查 hotfix 的 pattern 唯一性、命中点与 rva 距离、FDE 入口。

识别不写死函数 RVA（`dstjit-sig/src/hotfix.rs`）：

1. 用签名库 pattern 在 `.text` 中找唯一命中；
2. FDE 确认命中点就是函数入口；
3. 用 iced-x86 解码函数体，三条 landmark 同时成立：
   - 引用字符串 `"debug"` 与 `"getsize"`（解析 `lea rip+disp` 后核对目标字节）；
   - 有 `mov esi, -10002`（`LUA_GLOBALSINDEX`），且在同一函数内、
     `lua_getfield` 调用前 32 字节内；
   - 有 `lua_pushcclosure` 调用，随后有 `lua_setfield` 调用。

运行期日志（真机）：

```
hotfix: located name=engine.register_debug_getsize rva=0x1c8960 stored_rva=0x1c8960
  site=0x627ea684e960 debug@0x445cb0 getsize@0x449ca8 globals+0xf
  pushcclosure+0x48 setfield+0x5c
```

`rva` 是从 pattern 命中反推的；`stored_rva` 只做构建期交叉核对。

## 2. 替代实现（不读任何 GC 内部）

`dstjit-vm/src/hotfix.rs`：

```
ds_register_debug_getsize(L):
    lua_getfield(L, LUA_GLOBALSINDEX, "debug")
    if lua_type(L, -1) == LUA_TTABLE:
        lua_pushcclosure(L, ds_debug_getsize, 0)
        lua_setfield(L, -2, "getsize")
    lua_settop(L, -1)          # 复现原函数栈深；见 §3

ds_debug_getsize(L):
    if gettop(L) < 1: return 0
    if type(1) == TABLE: 用 lua_next 遍历计数（上限 100k）
    else:                lua_objlen(L, 1)
    lua_pushinteger(result); return 1
```

只通过 LuaJIT 公开 API 指针调用；全部指针在装钩前用
`prime_hotfix_api()` 预热，任何缺失都 Err ⇒ 回退 game。

## 3. 关键发现：原函数的栈深

原 `engine.register_debug_getsize` 的实际栈效果：

```
lua_getfield("debug")        -> [debug]
lua_createtable(0,0)         -> [debug, table]
... pushlightuserdata/pushcclosure ...
lua_setfield(1, "getsize")   -> [debug, table]
lua_settop(L, -2)            -> [debug]        # 留一格
```

任务文字给的替代体是 `getfield → pushcclosure → setfield → settop(-2)`，
少了原函数的 `lua_createtable`。如果照字面执行：

```
[debug] -> setfield -> [debug] -> settop(-2) -> []
```

就比原函数少留一格。真机表现为紧接着的 Lua 初始化报：

```
LUA: RUN-TIME ERROR attempt to index a string value
```

把它改成 `lua_settop(L, -1)`（保持当前栈深、等价于原函数留 `"debug"`）后，
同一条链路直接越过 Lua 初始化并到达 `World generated`。代码里已写注释说明
这个偏离；这是本单把“逐点替换”跑通的决定性细节。

## 4. 一并补齐的 API 钩子

debug.getsize 修掉后，第一次真机运行在 `rip=0` 处崩：

```
crash signal=11 addr=0x0 rip=0x0
stk[6]  rva=0x1cdc20
stk[11] rva=0x1d1a12   # luaL_register 内 lua_pushcclosure 之后
stk[17] rva=0x19e664   # 调用 luaL_register 的引擎函数
```

定位到引擎 PUC `luaL_register` 调用 `lua_insert`（0x420210）与
`lua_remove`（0x4201c0），而两者不在原 96 条签名库里；PUC 实现直接操作
LuaJIT state，导致后续空函数指针调用。已补入签名库：

| API | RVA |
|---|---:|
| `lua_remove` | `0x4201c0` |
| `lua_insert` | `0x420210` |
| `lua_pushlstring` | `0x4208b0` |
| `lua_pushvfstring` | `0x420970` |
| `lua_error` | `0x4214c0` |

另外修正了一条**误识别**：原 `symbols.luaL_loadstring` 指向 `0x2c4d10`，
实际是 C++ 红黑树函数；真正的 Lua `luaL_loadstring` 在 `0x42f6b0`。
现在签名库 101 条 symbols（96 L1/L2 + 5 L3），`verify: symbols=101 fde=97`。

## 5. 哨兵

`DSTJIT_ABI_SENTINEL=1` 时，每个 **JIT state** 建完后写
`*(usize*)(L+0x18) = 0x1`（LuaJIT `gclist` 位置；PUC 在这里放 `base`）。
只对 JIT state 生效：game state 的 `+0x18` 是真 `base`，写坏会直接毁 PUC。

真机日志：

```
[dstjit] abi-sentinel armed state=0x7faf957d8380 [L+0x18]=0x1
[dstjit] abi-sentinel armed state=0x7faf62f1d380 [L+0x18]=0x1
```

两个 state 都武装后，进程一路到 `World generated`，没有任何
`SIGSEGV`/crash trace。即：

- 本轮炸点数量：**0**
- 函数列表：**空**

结论：`debug.getsize` 是进入 Lua 前唯一按 PUC `base` 取数的引擎函数；
<8 的判据成立，继续走 C 侧逐点替换，不改 LuaJIT `lua_State` 结构。

## 6. 真机 master-only 结果

所有用例都只起 master，cluster 从 `Cluster_DSTJIT10_Base` 只读复制。
日志复制在 `artifacts/dstjit12/`。

| 用例 | VM | 配置 | 到 World generated | 退出 | Lua traceback | 结果 |
|---|---|---|---:|---:|---:|---|
| `jit` | jit | 默认 bridge | **17.06 s** | 0 | 2（weather） | **World generated** |
| `sentinel` | jit | `DSTJIT_ABI_SENTINEL=1` | **17.84 s** | 0 | 2（weather） | **World generated，0 炸点** |
| `game` | game | `disable_jit_when_server=true` | **14.01 s** | 0 | 0 | World generated |
| `failsafe` | game（回退） | 坏 hotfix pattern | **15.04 s** | 0 | 0 | World generated |

关键日志（三组都出现）：

```
[00:00:17]: World generated on build 765779 with save version: 5.27, using seed: 584788228
```

JIT 侧 DSTJIT 日志：

```
verify: build_id=17fdacd3f5f6601f check=ok symbols=101 hotfixes=1 fde=97
hotfix: located ... rva=0x1c8960 ...
vm: mode=jit lib=.../libluajit-p1a.so symbols=98 fingerprint=0x...
vm: installed=97 skipped=4
vm: skipped names=luaG_typeerror,luaH_next,lua_newindex,lua_tostring
hotfix: installed=1 names=engine.register_debug_getsize
```

## 7. 仍存在的 Lua 差异（非 ABI）

`jit`/`sentinel` 各有 2 次同一根因的 Lua error，`game` 为 0：

```
[string "scripts/entityscript.lua"]:54: module 'components/weather' not found:
  no field package.preload['components/weather']
  [string "scripts/components/weather.lua"]:1085:
    function at line 879 has more than 60 upvalues
```

`weather.lua` 的 `self:OnUpdate`（879 行起）是一大闭包，upvalue 数超过
官方 LuaJIT 2.1 的 60 上限；游戏自带 PUC 5.1 的 parser 上限显然更高
（game 模式可正常加载）。这不是 `lua_State` 布局问题，哨兵也没有命中；
要清零这 2 条错误，需要：

1. 换上游 `fesily/luajit` `dontstarve` 分支（其 parser/ABI 面向 DST 脚本），或
2. 给当前 LuaJIT parser 提高 upvalue 上限（改常量/打二进制补丁）。

本单没有改 LuaJIT 二进制，因此把这条如实列为 #12a 的剩余差异。

## 8. fail-safe

用一份把 hotfix pattern 改成 `de ad be ef ...` 的签名库跑 `mode=jit`：

```
ERROR verify: build_id=17fdacd3f5f6601f check=FAILED
  reason=hotfix engine.register_debug_getsize: pattern not found
INFO vm: mode=game (no api replacement)
```

进程仍正常起到 `World generated`（15.04 s）。热修复的识别/安装失败都在
装 API 钩之前或安装失败回滚时被拦截，不会出现“PUC state + LuaJIT API 钩”
的半初始化组合。

## 9. 测试与静态检查

- `cargo test --offline --workspace`：全绿。
  - `dstjit-sig` 22 项（含 hotfix landmark 三条：合成函数体全通过、
    缺 `LUA_GLOBALSINDEX` 被拒、pushcclosure/setfield 顺序错误被拒；
    冻结库 golden verify `symbols=101 fde=97`）。
  - `dstjit-vm` 28 项（含真实 LuaJIT state 上的 `debug.getsize` 注册、
    表遍历计数、Lua 调用返回数字、哨兵写入 `+0x18` 单测）。
  - `dstjit-host` 15 项，shim e2e 5 项。
- `cargo clippy --offline -p dstjit-sig -p dstjit-vm -p dstjit-host --all-targets`：
  改动文件无新增 warning；仅剩既有的 `dstjit-host/src/lib.rs:23`
  `redundant closure` 与 manifest unused 提示。

## 10. 改动文件

- `crates/dstjit-sig/src/{db.rs,hotfix.rs,lib.rs,verify.rs}`
- `crates/dstjit-vm/src/{hotfix.rs,lib.rs,state_create.rs,replace.rs}`
- `crates/dstjit-host/src/{inject.rs,vm_wire.rs}`
- `artifacts/signatures_server.json`
- `tools/run_dstjit12.sh`（真机四用例驱动，跑完自动恢复 exe）
- `docs/12a-hotfix-debug-getsize-report.md`

## 11. 现场还原

- 原 exe 已恢复（wrapper 换回 `_x64_1`），sha256 仍为
  `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`。
- `bin64/lib64/` 下的 shim/host/LuaJIT/PUC 库，以及 `dstjit12-*.json`、
  `DSTJIT_master.log`、`unsafedata/` 已删除。
- `~/.klei/DoNotStarveTogether/Cluster_DSTJIT12_*` 四份 cluster 副本保留
  （从 `Cluster_DSTJIT10_Base` 只读复制）。
- 真机日志证据：`artifacts/dstjit12/{jit,sentinel,game,failsafe}.{dstjit.log,.out,server.log}`。
