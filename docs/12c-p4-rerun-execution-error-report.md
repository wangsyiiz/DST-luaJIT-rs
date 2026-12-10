# #12c P4 复跑 + execution_error 写穿 + 提交报告

日期：2026-12-11（Asia/Shanghai）
工作区：`/home/jerry/orca/workspaces/DST-luaJIT-rs/arch`（分支 `jerry/arch`）
目标 exe：`dontstarve_dedicated_server_nullrenderer_x64`
sha256：`17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`

## 0. 结论

- P4（`LJ_MAX_UPVAL` 60→200）复跑成功：master-only `mode=jit` 到
  `World generated`，**weather 错误 = 0，Lua traceback = 0**。
- `core.vm.execution_error` 签名命中 helper RVA `0x423b30`，解出
  flag RVA `0x5e6ae0`、buffer RVA `0x5e6b00`。
- P5 已给 LuaJIT 导出两个可写空槽；P5 库上 host 成功把它们指向引擎槽。
  但 stock LuaJIT 没有 Klei 的 `lua_setexecutionerror` /
  `getexecutionerror` / `clearexecutionerror`，所以**没有 VM 对象消费这两个槽**，
  写穿语义尚未生效；槽已就位，供将来加 trio。

## 1. A：P4 复跑（master-only）

注入库：`artifacts/libluajit-p1a-p4.so`
sha256：`f62e27a8e65f75ccc36abb58092363ce3fe87cbb1f0411503252cdd4170905c9`

| 用例 | VM | 到 World generated | 退出 | weather 错误 | Lua traceback |
|---|---|---:|---:|---:|---:|
| `jit` | jit（P4） | **18.32 s** | 0 | **0** | **0** |
| `game` | game | **15.01 s** | 0 | 0 | 0 |

关键日志：

```
verify: build_id=17fdacd3f5f6601f check=ok symbols=101 hotfixes=1 engine_slots=1 fde=98
vm: mode=jit lib=/home/jerry/orca/workspaces/DST-luaJIT-rs/arch/artifacts/libluajit-p1a-p4.so symbols=98 fingerprint=0x73e6e44ce3d0
[00:00:18]: World generated on build 765779 with save version: 5.27, using seed: 584788228
```

`mode=game` 对照：

```
vm: mode=game (no api replacement)
[00:00:15]: World generated on build 765779 with save version: 5.27, using seed: 584788228
```

日志中 `weather` 行数为 0，`LUA ERROR stack traceback` 行数为 0。
#12a 记录的两条 `components/weather: >60 upvalues` 错误已被 P4 消除。

## 2. B：execution_error 写穿

### 2.1 签名与解码

签名库新增 `engine_slots.core.vm.execution_error`：

```json
"engine_slots": {
  "core.vm.execution_error": {
    "rva": "0x423b30",
    "pattern": "f3 0f 1e fa 48 83 3d ?? ?? ?? ?? 00 74 02 c3 90 ...",
    "pattern_offset": 0,
    "how": "landmark"
  }
}
```

`dstjit-sig/src/exec_error.rs` 用 iced-x86 按上游契约解码：

- `cmp [rip+flag], 0` → flag；
- `lea reg, [rip+buffer]` + `mov reg, reg` 回溯；
- `mov [rip+flag], reg` → buffer；
- 必须看到 `0x1000` 立即数，且 flag != buffer，否则 fail-closed。

真机结果：

```
execution-error: located helper=0x5b8a02d72b30 flag=0x5b8a02f35ae0 buffer=0x5b8a02f35b00
```

即 helper RVA `0x423b30`、flag RVA `0x5e6ae0`、buffer RVA `0x5e6b00`
（基址 `0x5b8a0287f000`）。

### 2.2 P5 空槽与发布

新增补丁：`tools/p5-extern-execution-error-slots.patch`

```c
LUA_API char *extern_error_message_buffer;
LUA_API const char **extern_had_execution_error;
```

用 `p1a,p4,p5` 构建出 `artifacts/libluajit-p1a-p4-p5.so`
（sha256 `ed3e8e96bbada2c5b93daee7b144e372d19e2c3e94af4e1e2d2779855d8004f0`），
`nm -D` 可见两个数据导出。P5 库真机运行：

```
execution-error: located helper=0x5b21cd963b30 flag=0x5b21cdb26ae0 buffer=0x5b21cdb26b00
execution-error: published to VM slots flag=0x5b21cdb26ae0 buffer=0x5b21cdb26b00
vm: mode=jit lib=.../libluajit-p1a-p4-p5.so symbols=98
[00:00:17]: World generated on build 765779 with save version: 5.27, using seed: 584788228
```

`dstjit-vm/src/state_create.rs` 的单测
`p5_execution_error_slots_are_published` 也验证了槽值确实被写成
`flag=0x1111` / `buffer=0x2222`。

### 2.3 写穿是否生效

**未生效**，原因是 **无对象可写穿**：

- stock LuaJIT 没有 `lua_setexecutionerror` / `lua_getexecutionerror` /
  `lua_clearexecutionerror`（这是 Klei 扩展）；
- 因此两个空槽虽然已被 host 指向引擎 flag/buffer，但 VM 内没有函数会读写它们；
- 当前状态是“槽已就位、写穿关闭”，与上游 fail-safe 语义一致。

如果 P4 库（无 P5）运行，host 会打：

```
WARN execution-error: VM has no extern_error_message_buffer / extern_had_execution_error exports (stock LuaJIT); write-through disabled
```

P5 库运行则打 INFO `published to VM slots`，但写穿语义仍需后续把 Klei trio
移植到 LuaJIT 后才能生效。

## 3. 代码改动

### 3.1 sig

- `SignatureDb` 新增 `hotfixes` / `engine_slots`；frozen 格式支持
  `hotfixes` 与 `engine_slots` 两段。
- `hotfix.rs`：debug.getsize 三条 landmark 识别。
- `exec_error.rs`：`core.vm.execution_error` pattern/FDE 定位 + 槽解码。
- `verify.rs`：自检同时校验 hotfix 与 engine slot 的 pattern 唯一性/FDE 入口。
- `artifacts/signatures_server.json`：101 symbols、1 hotfix、1 engine slot。

### 3.2 vm

- `hotfix.rs`：debug.getsize 替代体 + `ds_debug_getsize`；栈深按原函数保留一格。
- `state_create.rs`：`DSTJIT_ABI_SENTINEL`；`publish_execution_error_storage`
  把引擎 flag/buffer 写入 LuaJIT 的两个导出槽。

### 3.3 host

- `vm_wire.rs`：ReplaceApis 前定位 hotfix；ReplaceApis 后装 hotfix；
  `core.vm.execution_error` 解析/发布；失败只 warn 并保持写穿关闭。
- `inject.rs`：崩溃日志增加寄存器/FDE 函数入口；缓存 FDE 表。

## 4. 测试与 clippy

- `cargo test --offline --workspace`：全绿
  （sig 24、vm 29、host 15、shim e2e 5）。
- `cargo clippy --offline -p dstjit-sig -p dstjit-vm -p dstjit-host --all-targets`：
  改动文件无新增 warning；仅剩既有的 `dstjit-host/src/lib.rs:23`
  `redundant closure` 与 manifest unused 提示。

## 5. 提交与现场

按模块提交（本报告写完即提交 docs）：

1. `6fa44a0 feat(sig): add engine hotfix/engine-slot signatures and locators`
2. `8fb0ff8 feat(vm): add debug.getsize hotfix, ABI sentinel and execution-error slot publish`
3. `3bf5b0a feat(host): wire hotfix and execution-error resolution into mode=jit`
4. `b0dba0b feat(tools): add real-server driver and P5 execution-error slot patch`
5. `docs: add 12a/12c reports`（本条即当前 HEAD；amend 后 hash 会更新）

提交后 `git status --short` 应为空（真机日志 `artifacts/dstjit12/` 是证据，
不进入提交；已在报告里保留关键原文）。

现场还原：

- 原 exe 已恢复，sha256 不变。
- 部署的 shim/host/LuaJIT/PUC 库、`dstjit12-*.json`、`DSTJIT_master.log`、
  `unsafedata/` 已删除。
- 真机日志证据保留在 `artifacts/dstjit12/`（P4 的 `jit/game` 与 P5 的
  `p5/jit-p5.*`），不提交。
