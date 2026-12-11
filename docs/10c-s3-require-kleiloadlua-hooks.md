# 10c S3：`require` / `kleiloadlua` 文件名重定向钩子（v1：只做 relocation）

- 日期：2026-12-11；分支 `jerry/arch`
- 目标：钩 **C 函数体入口**（S1 的 `require` RVA `0x43a5f0`、`kleiloadlua` RVA `0x1c6150`）；
  不改全局 `require` 表、不建 Lua 闭包、不做 afterload。
- 前置：S1 的三条签名、S2 的 `scripts.zip` 改写均保持不动。

## 1. 配置

`dstjit.json` 新增可选键（默认空，缺省不报错）：

```json
{ "relocations": { "<原文件名>": "<新文件名>" } }
```

- 只接受 `string → string`；类型错误记 ERROR 并忽略该条。
- **一层替换**：`{"a":"b","b":"c"}` 时 `require("a")` 只到 `b`，不会继续到 `c`。
- 生效数量回显在 `config: ... relocations=N`。

## 2. 运行期

在 `inject_once()` 里、VM 模式确定**之后**（`mode=jit` 的 `ReplaceApis` 已装好）调用
`maybe_install_io_hooks()`：

1. `relocations` 为空 → 不装钩；
2. 自检失败 / 无签名路径 / 无 module base / Lua API 符号缺失 → `WARN ... skipped`；
3. 用 `hotfixes` 的 pattern 运行期定位 `lua.require_cfunc` / `lua.kleiloadlua_cfunc`
   （`locate_hotfix_entry`：唯一命中 + FDE 入口）；`kleiloadlua` 定位失败只 WARN；
4. 从签名库解析 `lua_tolstring` / `lua_pushstring` / `lua_replace` 的 `base+rva`
   （jit 模式下这些地址已被 `ReplaceApis` 接到 LuaJIT，game 模式下就是游戏自带 PUC）；
5. `dstjit_hook::install` 在 C 函数体入口写 5 字节跳转，trampoline 保留原函数；
6. 日志：
   - `io: require hooked at 0x… relocations=N`
   - `io: kleiloadlua hooked at 0x…`
   - 失败：`io: require hook failed: …` / `io: kleiloadlua hook failed: …`（WARN，不中止，不并入 ReplaceApis 回滚）。

替换体（两条共用）：

```
lua_tolstring(L, 1) → 命中重定向表?
  是：lua_pushstring(L, 新名) + lua_replace(L, 1)   // 栈净变化为 0，只改第 1 参
经 trampoline 调原生，返回原生返回值
```

因为是**改函数体代码**而不是改闭包/表，Lua 侧看到的 C 闭包 `f` 指针、`what="C"`、
`nups`、`tostring`、键全都保持不变。

## 3. 代码

- `crates/dstjit-compat/src/io_redirect.rs`（新增）
  - `RelocationTable`（一层替换）与 `LuaRedirectApi`；
  - `redirect_first_arg()`：改写第 1 参后经 trampoline 调原生。
- `crates/dstjit-sig/src/io_hijack_sig.rs`
  - 新增 `locate_hotfix_entry()`（运行期按 hotfix pattern 定位函数入口）；S2 的串定位复用它。
- `crates/dstjit-host/src/io_hooks.rs`（新增）
  - `IoHookContext`（API + 重定向表 + 两条 trampoline）；
  - `install()` 两条独立装钩；`require_replacement` / `kleiloadlua_replacement`。
- `crates/dstjit-host/src/config.rs`：`relocations` 解析。
- `crates/dstjit-host/src/inject.rs`：`maybe_install_io_hooks()` + API 解析。
- `crates/dstjit-host/tests/io_hooks_ref_lua.rs`（新增）：用官方 PUC Lua 5.1 参考库做真实 `require` 测试。

## 4. 单元/集成测试

`crates/dstjit-host/tests/io_hooks_ref_lua.rs`（dlopen `artifacts/liblua51ref-gcc9.so`，
用真实 `require` 做靶子）：

| 验收点 | 断言 |
|---|---|
| 身份不变 | 同一 state 下钩前/钩后 `what(require)`、`tostring(require)`、`debug.getupvalue` 数量**逐字符相同**（`what=C`、nups=0） |
| 重定向生效 | `a.lua`→`b.lua` 时 `require("a.lua")` 返回 **2**（未配置时返回 1）；未配置的 `c.lua` 仍返回 3 |
| 不递归 | `{"a":"b","b":"c"}` 时 `require("a")` 返回 **20**（b.lua），不是 30（c.lua） |
| 失败安全 | `{"d":"missing"}` 时 `require("d")` 走原生 “module … not found” 错误，不 panic；随后 `require("c.lua")` 仍正常 |
| kleiloadlua | 注册一个假 C 函数做靶子，钩后 `kleiloadlua("a.lua")` 命中同一重定向（`K:b.lua`），清空表后 `K:a.lua` |
| 装钩失败 | 只读 `MAP_SHARED` 页（`mprotect` 被拒）上装钩返回 `Err`，不 panic；调用方只 WARN |

另：`dstjit-compat` 单测覆盖 `RelocationTable` 的一层替换语义。

## 5. 真机（game + jit，relocations=1）

```text
MODE game world=1 rc=0
verify: build_id=17fdacd3f5f6601f check=ok symbols=101 hotfixes=4 engine_slots=1 fde=101
io: require hooked at 0x642c63c6f5f0 relocations=1
io: kleiloadlua hooked at 0x642c639fb150
vm: mode=game (no api replacement)
[00:00:19]: World generated on build 765779 ...

MODE jit world=1 rc=0
verify: build_id=17fdacd3f5f6601f check=ok symbols=101 hotfixes=4 engine_slots=1 fde=101
io: require hooked at 0x61986be995f0 relocations=1
io: kleiloadlua hooked at 0x61986bc25150
vm: mode=jit lib=.../libluajit-p1a-p4.so symbols=98 ...
[00:00:20]: World generated on build 765779 ...
```

- 两次都到 `World generated`，rc=0；
- 复原后原可执行文件 sha256 仍为
  `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`；
  无残留 lib/config/log/unsafedata/cluster，无残留进程。

## 6. 验收

- 身份不变、重定向、一层替换、失败安全、装钩失败、kleiloadlua 均由测试覆盖；
- 真机 game/jit 均到 `World generated`，日志含两行 hooked；
- `cargo test --workspace` 全绿；改动文件无新增 clippy warning；
- 未实现 afterload；未改 `scripts.zip` 逻辑。
