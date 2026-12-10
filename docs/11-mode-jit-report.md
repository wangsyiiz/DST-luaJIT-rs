# #11 第一次真专服跑 LuaJIT（mode=jit）报告

日期：2026-12-11（Asia/Shanghai）
工作区：`/home/jerry/orca/workspaces/DST-luaJIT-rs/arch`（分支 `jerry/arch`）
目标 exe：`dontstarve_dedicated_server_nullrenderer_x64`
sha256：`17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`

## 0. 结论（先看这里）

`mode=jit` 的**接线已经全部跑通**：

- 冻结签名校验 `check=ok`；
- LuaJIT（P1a 补丁版）成功 dlopen，`symbols=93`，拿到 VM 指纹；
- 92 个游戏 Lua API 入口装上 FastHook（`installed=92 skipped=4`）；
- `CreateStateForCurrentVm` 成功创建 LuaJIT state，并安装 P1b PUC dump 桥；
- 游戏已经越过 `cGame::StartPlaying` / `AppVersion::GetArchitecture()`。

随后在**进入 `LOADING LUA` 之前** SIGSEGV。第一处故障不是 mod 的未定义行为，也不是
我们的签名/桥接逻辑，而是：

> **官方 LuaJIT 2.1 的 `lua_State` 布局与 DST 引擎硬编码的 PUC 5.1 布局不兼容。**
> 引擎侧的 `debug.getsize` 安装器（rva `0x1c8960`）直接读 `[L+0x18]` 当 PUC 的
> `base`；在官方 LuaJIT 上 `+0x18` 是 `gclist`，解引用后崩溃。

我们缺的是 **ABI/布局兼容的 LuaJIT 构建**（上游 `fesily/luajit` 的 `dontstarve`
分支）或等价的引擎侧 layout hook；不是缺 API 钩、也不是签名问题。详见 §5。

## 1. #10b 接线（arch 侧）

### 1.1 `CreateStateForCurrentVm`

JIT 路径成功建 state 后：

```rust
match unsafe { VmHandle::new(api.library(), state) } {
    Ok(vm) => match install_with_vm(&vm) {          // P1b：PUC 5.1 dump 桥
        Ok(()) => { states.insert(state, Some(vm)); return state; }
        Err(e) => { vm.clear_puc_dump(); lua_close(state); fallback_game(e); }
    },
    Err(e) => { lua_close(state); fallback_game(e); }
}
```

- `VmHandle` 由 `JitApi` 持有的**同一个** `libloading::Library` 解析
  `lua_ds_set_puc_dump` / `lua_ds_clear_puc_sources`，不二次 `dlopen`。
- state → `VmHandle` 存进运行时表，活到 state 关闭。
- `lua_close` 被替换为 `CloseStateForCurrentVm`：先 `clear_puc_dump()`
  （释放源码 + 关闭私有 PUC state + 槽换 tombstone），再调真正的
  LuaJIT / 原生 `lua_close`。
- 任何一步失败：ERROR + 关闭已建的 LuaJIT state + 回退 game；**不会半初始化**。
- `DSTJIT_DISABLE_PUC_DUMP=1` 可显式跳过桥安装（用于失败路径 c）。

### 1.2 JIT 接管链（`dstjit-host/src/vm_wire.rs`）

```
/proc/self/maps 找主 exe 基址
  → 用 anchor pattern 在内存里 sanity check
  → SignatureDb::load_frozen（引擎冻结格式）
  → dstjit_vm::init（dlopen LuaJIT，加载 93 个 API 符号）
  → 过滤签名单：只留 anchor + LuaJIT 真有的 API（跳过 4 个内部名）
  → replace_apis_with_table：
       lua_newstate → CreateStateForCurrentVm
       lua_close    → CloseStateForCurrentVm
       其它         → LuaJIT 同名符号
  → 缓存 anchor/lua_close trampoline
```

冻结签名库原本是引擎格式（`build_id` 字符串、pattern 数组、`how=L1/L2/L3`、
`anchor_distance` 为绝对值），`dstjit-sig` 新增 `SignatureDb::load_frozen`
做无损归一化（`L1/L2/L3 → Pattern`，有符号距离），严格 schema v2 的
`load` 保持不变。

## 2. 真专服 mode=jit 首跑（正常配置）

链路：wrapper + `LD_PRELOAD` → `mode=jit` → 92 钩 → LuaJIT state → 崩溃。

DSTJIT 日志原文：

```
1796925375.965 INFO boot: shim loaded
1796925375.966 INFO config: lua_vm_type=jit disable_jit_when_server=false fail_safe=run_game_and_log_error sentinel_dir=/home/jerry/source/dst-server/bin64/unsafedata log_level=info signatures=/home/jerry/orca/workspaces/DST-luaJIT-rs/arch/artifacts/signatures_server.json
1796925375.969 INFO hook: chdir installed at 0x76e3bbaeb450
1796925375.971 INFO inject: triggered by ../data
1796925376.031 INFO exe: /home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1 sha256=17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67 size=5445856
1796925378.188 INFO verify: build_id=17fdacd3f5f6601f check=ok symbols=96 fde=91
1796925378.219 INFO vm: mode=jit lib=/home/jerry/source/dst-server/bin64/lib64/libluajit-p1a.so symbols=93 fingerprint=0x76e3ba86c2d0
1796925378.219 INFO vm: module_base=0x5857e739b000
1796925378.219 INFO vm: installed=92 skipped=4
1796925378.219 INFO vm: skipped names=luaG_typeerror,luaH_next,lua_newindex,lua_tostring
1796925378.219 INFO sentinel: alive at /home/jerry/source/dst-server/bin64/unsafedata/dstjit.alive
```

游戏侧最后可见输出与崩溃栈：

```
[00:00:05]: cGame::StartPlaying
[dstjit] crash signal=11 rip=0x5857e756398c rsp=0x7fffb497b050 base=0x5857e739b000
/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1(+0x1c898c)
/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1(+0x19df3c)
/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1(+0x1a8973)
/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1(+0x51d7c)
/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1(+0x66655)
/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1(+0x553b2)
/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1(+0x4fd9d)
/lib64/libc.so.6(+0x3681)
/lib64/libc.so.6(__libc_start_main+0x88)
```

`+0x1c898c` 在 `+0x1c8960` 函数内；调用点是 `+0x19df37:
call 0x1c8960`，返回地址 `+0x19df3c`。该函数先
`lua_getfield(L, LUA_GLOBALSINDEX, "debug")`、`lua_createtable`，再
`lua_pushlightuserdata` / `lua_pushcfunction` 把 `debug.getsize` 注册进
`debug` 表——即 Klei 的 `debug.getsize` 安装器。

## 3. 第一处崩溃的精确原因（PUC vs LuaJIT 布局）

崩溃指令序列（`+0x1c8985`）：

```asm
1c8985: 48 8b 45 18      mov 0x18(%rbp),%rax   ; [L+0x18]
1c8989: 48 89 ef         mov %rbp,%rdi
1c898c: 48 8b 40 10      mov 0x10(%rax),%rax   ; deref [rax+0x10] → SIGSEGV
```

两边 `lua_State` 的 DWARF 实测偏移：

| 字段 | PUC 5.1（`liblua51ref-gcc9.so`） | 官方 LuaJIT 2.1（`libluajit-p1a.so`） |
|---|---:|---:|
| `top` | 0x10 | 0x28 |
| `base` | **0x18** | 0x20 |
| `l_G` / `glref` | 0x20 | 0x10 |
| `gclist` | 0x80（无此字段） | **0x18** |
| `ci` | 0x28 | 0x58（`cframe`） |

引擎在 `[L+0x18]` 期待 PUC 的 `base`，官方 LuaJIT 在那里放的是 `gclist`；
`gclist+0x10` 不是可解引用的 `TValue` → SIGSEGV。这是**编译期 ABI 差异**，
不是 Lua 层错误，也不是 mod 触发的未定义行为。

上游 `DontStarveLuaJIT2` 的 LuaJIT 不是官方 2.1：它来自
`https://github.com/fesily/luajit.git` 的 `dontstarve` 分支
（submodule `1b261363...`），带 PUC 布局/ABI 兼容与 `LuaApi`/layout hook。
本单使用的是 `refbuild/artifacts/libluajit-p1a.so`（官方 2.1 + P1a dump 补丁），
所以只能跑到 state 创建，不能进 Lua 代码。

## 4. 失败路径三连（真专服）

cluster 均从 `Cluster_DSTJIT10_Base` **只读复制**：
`Cluster_DSTJIT11_Jit/SigFail/LibFail/SymFail/NoBridge`。

### 4.1 a. 签名 check 失败 ⇒ ERROR + game ⇒ World generated

配置 `signatures` 指向坏 build_id 的库副本：

```
1796925382.961 ERROR verify: build_id=000... check=FAILED reason=build_id mismatch: db=000... exe=17fdacd3f5f6601f
1796925382.961 INFO vm: mode=game (no api replacement)
```

游戏日志：

```
[00:00:04]: LOADING LUA
[00:00:05]: LOADING LUA SUCCESS
[00:00:16]: World generated on build 765779 with save version: 5.27, using seed: 584788228
[00:00:22]: Shutting down
```

### 4.2 b1. `libluajit` 缺失 ⇒ ERROR + game ⇒ World generated

`DSTJIT_LUAJIT_LIB=/nonexistent/libluajit.so`：

```
1796925405.169 INFO verify: build_id=17fdacd3f5f6601f check=ok symbols=96 fde=91
1796925405.175 ERROR vm: jit wire failed: dlopen /nonexistent/libluajit.so: dlopen failed; falling back to game
1796925405.175 INFO vm: mode=game (no api replacement)
```

```
[00:00:03]: LOADING LUA
[00:00:04]: LOADING LUA SUCCESS
[00:00:13]: World generated on build 765779 with save version: 5.27, using seed: 584788228
[00:00:19]: Shutting down
```

### 4.3 b2. LuaJIT 符号缺失 ⇒ ERROR + game ⇒ World generated

把 P1a 库副本里的 `luaL_newstate` dynstr 改名后作为 `DSTJIT_LUAJIT_LIB`：

```
1796925423.657 INFO verify: build_id=17fdacd3f5f6601f check=ok symbols=96 fde=91
1796925423.662 ERROR vm: jit wire failed: missing symbol luaL_newstate; falling back to game
1796925423.662 INFO vm: mode=game (no api replacement)
```

```
[00:00:03]: LOADING LUA
[00:00:04]: LOADING LUA SUCCESS
[00:00:13]: World generated on build 765779 with save version: 5.27, using seed: 584788228
[00:00:19]: Shutting down
```

### 4.4 c. `string.dump` 桥未装

真专服：

```
1796925442.667 INFO vm: puc dump bridge disabled by DSTJIT_DISABLE_PUC_DUMP
1796925442.693 INFO vm: mode=jit lib=... symbols=93 fingerprint=0x7dc99f6ce2d0
1796925442.693 INFO vm: installed=92 skipped=4
```

随后仍在同一个 ABI 布局点（`+0x1c898c`）崩溃，**没有到达任何 Lua 代码**，
所以本轮没有 `string.dump` 调用者（如实记录：**本轮未触发**）。

桥缺失的“报错而非静默”契约由真实的 P1a 库单测证明：

```
test puc_dump::tests::missing_bridge_errors_instead_of_leaking_luajit_bytecode ... ok
```

该用例不调用 `install_with_vm`，对编译出的函数执行 `string.dump`，
断言错误包含 `bridge unavailable` 且错误文本里**没有** `\x1b` 字节
（即绝不静默返回 LuaJIT 字节码）。

## 5. 与 #10 `mode=game` 的对照

| 运行 | VM | 到 World generated | 关键日志行 | Lua 错误数 | 结果 |
|---|---|---:|---|---:|---|
| #10 baseline | game（无注入） | 12.29 s | 基准 | 0 | 成功 |
| #10 injected | game + shim/host | 13.47 s | 与基准归一化 diff 为空 | 0 | 成功 |
| #11 jit | jit（P1a 官方 LuaJIT） | —（4.80 s 崩溃） | 未到 `LOADING LUA` | 0（未进 Lua） | **失败：ABI 布局** |
| #11 sigfail | 回退 game | 15.94 s | 与 #10 baseline 归一化 diff 为空 | 0 | 成功 |
| #11 libfail | 回退 game | 13.06 s | 与 #10 baseline 归一化 diff 为空 | 0 | 成功 |
| #11 symfail | 回退 game | 13.15 s | 与 #10 baseline 归一化 diff 为空 | 0 | 成功 |
| #11 nobridge | jit，桥关闭 | —（3.42 s 崩溃） | 未到 `LOADING LUA` | 0（未进 Lua） | 同 ABI 故障 |

三条回退路径的 `World generated on build 765779 ... seed 584788228` 与
#10 baseline 完全一致；`sigfail` 的 15.94 s 是单次冷启动抖动（该次
`LOADING LUA` 在 `[00:00:04]`，World generated 在 `[00:00:16]`），
其余两条为 13.06/13.15 s。

## 6. 测试与静态检查

- `cargo test --offline`：全绿（18 个 `test result: ok` 组；vm 23 项含
  P1b 桥的字节级 PUC dump/clear/缺桥报错；host 15 项；shim e2e 5 项；
  sig golden verify 等）。
- `cargo clippy --offline -p dstjit-sig -p dstjit-vm -p dstjit-host --all-targets`：
  改动文件无 warning；仅剩既有 `lib.rs` 的 redundant closure 与 manifest
  unused 提示。
- `rustfmt --check` 通过。

## 7. 还原

- 原 exe 已恢复：`_x64_1` → `dontstarve_dedicated_server_nullrenderer_x64`，
  sha256 仍为 `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`。
- 部署的 `libdstjit_shim.so` / `libdstjit_host.so` / `libluajit-p1a.so` /
  `liblua51ref-gcc9.so` / 各 `dstjit*.json` / `DSTJIT_master.log` /
  `unsafedata/` 已全部清走。
- 原 cluster 未被写入：只从 `Cluster_DSTJIT10_Base` 复制出
  `Cluster_DSTJIT11_*` 五份副本。
- 本单改动已提交；提交后 `git status --short` 为空。

## 8. 下一步缺什么（按优先级）

1. **ABI/布局兼容的 LuaJIT**：初始化 `fesily/luajit` `dontstarve` 分支
   （submodule `1b261363...`），把 P1a 的 source-record + PUC dump 桥移植到该
   fork；这能一次性消除 `lua_State`/`global_State` 前缀差异，让
   `debug.getsize`、`lua_setchunkname`、`luaGetFuncChunkName` 等
   引擎直接调用的 layout helper 正常工作。
2. 若暂不换 VM：按上游 `luajit-injector-unhooked-layout-audit` 的做法，对
   引擎侧 layout 依赖函数做签名定位 + no-op/等价 hook（本单已定位第一处
   `0x1c8960 debug.getsize`）；但 `lua_State` 本体仍被引擎直接读写，
   只 hook 个别函数很可能继续在别处崩，收益低于方案 1。
3. 在方案 1 落地前，生产默认保持 `disable_jit_when_server=true`；
   `mode=jit` 只在显式配置下尝试，失败自动回 game（本单已验证 a/b 两条回退）。
