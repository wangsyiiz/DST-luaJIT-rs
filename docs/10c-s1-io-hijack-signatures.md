# 10c S1：io_hijack 三条签名入库（只定位/签名，不实现 hook）

- 日期：2026-12-11；分支 `jerry/arch`
- 目标：`/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64`
  （5,445,856 B；sha256 `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`，md5 `047880ee4a2bb0f2f1231a762d7a0659`）
- 工具：本分支补齐的 `dstjit sign` / `verify` / `check`（landmark 驱动；目标 `rva` 由地标/表反推，不写死）

## 1. 结果总表

| 条目 | 命中地址（RVA） | 依据（landmark / 表） | 置信度 |
|---|---|---|---|
| `injector.scripts_zip` | 挂载函数入口 **0x53f80**（FDE `0x53f80..0x56a59`）；运行期要改写的字符串 VA = **0x43dc87** | `.rodata` 唯一 `"DEV=databundles/scripts.zip\0"`；xref `0x54b2e`；所在函数引用 7 个 `DEV=databundles/*.zip`；调用点第 3 实参=1 | 高 |
| `lua.require_cfunc` | **0x43a5f0**（FDE `0x43a5f0..0x43a87a`） | `luaopen_package`（FDE `0x43b1f0..0x43b3a8`）→ `ll_funcs` 表 `0x51dc20` 的 `require` 项 | 高 |
| `lua.kleiloadlua_cfunc` | **0x1c6150**（FDE `0x1c6150..0x1c62e7`） | **不在任何静态 luaL_Reg 表**；由 `lua_pushcclosure(L,0x1c6150,0)` + `lua_setfield(L,GLOBALSINDEX,"kleiloadlua")` 注册地标解出 | 高（表路径=未找到，见 §2.3） |

三条都写入 `artifacts/signatures_server.json` 的 `hotfixes` 段，`pattern_offset=0`、`how="landmark"`。

## 2. 逐条证据

### 2.1 `injector.scripts_zip`

- **字符串**：`.rodata` 中 `"DEV=databundles/scripts.zip\0"` **有且仅有 1 处**，VA=`0x43dc87`
  （本 build `.rodata` 的 file_off==VA）。`"scripts.zip %s."`@`0x43eba9` 是报错文案，不参与。
  > 说明：分析稿里的 `0x43dc97` 比实测多 `0x10`；以本 build 实测 `0x43dc87` 为准，判据不变。
- **xref**：`0x54b2e: 48 8d 35 52 91 3e 00  lea rsi,[rip+0x3e9152] → 0x43dc87`。
- **调用点第 3 实参=1**：`0x54b29: ba 01 00 00 00  mov edx,1` → `0x54b2e lea rsi,[…]` →
  `0x54b35: e8 16 fc 2c 00  call 0x324750`（FUN_00424750，数据包挂载；rdi=句柄, rsi=文件名, rdx=1）。
- **引用者 FDE**：`0x53f80..0x56a59`（size `0x2ad9`）。同一函数内 7 个 `DEV=databundles/*.zip` LEA：
  `klump@0x43dc1c`、`shaders@0x43dc36`、`fonts@0x43dc52`、`images@0x43dc6c`、`scripts@0x43dc87`、
  `anim_dynamic@0x43ea98`、`bigportraits@0x43eaf8`（≥6，成立）。
- **签名**：`rva=0x53f80`，pattern（22 B）=
  `f3 0f 1e fa 41 57 41 56 41 55 41 54 49 89 fc 48 8d 3d ?? ?? ?? ??`。
- **为什么 rva 是函数入口而不是串地址**：沿用现有 hotfix 语义，`verify` 要求 `how=landmark` 的 `rva`
  是该 FDE 函数入口；schema 没有 `string_va` 字段。运行期改写目标 `0x43dc87` 由地标在函数体内解出
  （在该 FDE 内找唯一 `lea rsi → DEV=databundles/scripts.zip`，并校验前置 `mov edx,1`、后置 `call`），
  与 `engine_slots` 的“函数定位 + 解码数据”同构。`dstjit sign` 的输出会显式打印 `string_va=0x43dc87`。

### 2.2 `lua.require_cfunc`

- **先定位 `luaopen_package`**：同时引用 `"package"`/`"loaded"`/`"preload"` 三串的唯一 FDE 是
  `0x43b1f0..0x43b3a8`：
  - `"package"`@`0x472dc5`，xref `0x43b23f`；
  - `"loaded"`@`0x473f1d`，xref `0x43b347`；
  - `"preload"`@`0x473e08`，xref `0x43b35f`（另一处 `0x43ab42` 属别的函数）。
- **读它装载的 `luaL_Reg` 表**（文件内 8 字节指针即 RELATIVE addend）：
  - `pk_funcs` @ `0x51dc60`：`loadlib→0x43b160`、`seeall→0x43ae40`、`{NULL,NULL}`；
  - `ll_funcs` @ `0x51dc20`：`module→0x43a880`、`require→0x43a5f0`、`{NULL,NULL}`。
- **`require` = `0x43a5f0`**，恰为 FDE 入口；反汇编确认就是 `ll_require`：
  `lua_settop(L,1)`（`call 0x420160`）→ `lua_getfield(L, LUA_REGISTRYINDEX, "_LOADED")`
  （`lea rdx,[0x472d4e]`, `mov esi,-10000`）→ `lua_getfield(L,-2,name)` → `lua_toboolean` → 循环 →
  `lua_pushcclosure` 等。
- **签名**：`rva=0x43a5f0`，pattern（24 B）=
  `f3 0f 1e fa 41 55 31 d2 be 01 00 00 00 41 54 55 48 89 fd 53 48 83 ec 08`。

### 2.3 `lua.kleiloadlua_cfunc`

**按任务指定路径（base 库 `luaL_Reg` 表）结果 =【未找到】**。查过的表与原因：

- `luaopen_base`（FDE `0x435a50..0x435bbc`，`"_G"`@`0x473585` xref `0x435a6a`/`0x435a80`）：
  - `base_funcs` @ `0x51d580`：24 项
    `assert, collectgarbage, dofile, error, gcinfo, getfenv, getmetatable, loadfile, load, loadstring,
     next, pcall, print, rawequal, rawget, rawset, select, setfenv, setmetatable, tonumber, tostring,
     type, unpack, xpcall`，以 `{NULL,NULL}` 结尾 —— **无 `kleiloadlua`**；
  - `co_funcs` @ `0x51d4e0`：`create, resume, running, status, wrap, yield` + `{NULL,NULL}` —— 无。
- `luaopen_package` 的两张表：`ll_funcs`@`0x51dc20`（module/require）、`pk_funcs`@`0x51dc60`
  （loadlib/seeall）—— 无。
- **全文件 `R_X86_64_RELATIVE` 重定位中没有任何 addend == `0x4483de`**；即该名字字符串从未被任何
  静态 `{name,func}` 表引用。因此“从 luaL_Reg 表取”这条路径确实不存在。

**但真实注册地标能确定 C 函数（不是猜地址）**：`"kleiloadlua"`@`0x4483de` 的两处 xref
`0x19e250`、`0x1c7d38` 模式完全一致：

```
lea  rsi,[0x1c6150]        ; 函数指针
xor  edx,edx               ; nups=0
call 0x420ab0              ; lua_pushcclosure(L, 0x1c6150, 0)
mov  esi,0xffffd8ee        ; LUA_GLOBALSINDEX = -10002
lea  rdx,[0x4483de]        ; "kleiloadlua"
call 0x420e90              ; lua_setfield(L, GLOBALSINDEX, "kleiloadlua")
```

→ C 函数 = **`0x1c6150`**（FDE `0x1c6150..0x1c62e7`，size `0x197`）；反汇编为典型 `lua_CFunction`
（`endbr64`、6 个 callee-saved 寄存器、栈金丝雀、连续两次 `luaL_optstring` 风格调用）。
- **签名**：`rva=0x1c6150`，pattern（24 B）=
  `f3 0f 1e fa 41 57 31 d2 be 01 00 00 00 41 56 41 55 41 54 55 48 89 fd 53`。
- 结论：**表路径=【未找到】；注册地标路径=高置信 `0x1c6150`**。二者都写清，未猜地址。

## 3. 工具与验收

```text
$ dstjit sign --bin <exe> -o artifacts/signatures_server.json
injector.scripts_zip: rva=0x53f80 pattern_offset=0 how=landmark string_va=0x43dc87
lua.require_cfunc:    rva=0x43a5f0 pattern_offset=0 how=landmark
lua.kleiloadlua_cfunc:rva=0x1c6150 pattern_offset=0 how=landmark

$ dstjit verify --db artifacts/signatures_server.json --bin <exe>
verify: build_id=17fdacd3f5f6601f check=ok symbols=101 hotfixes=4 engine_slots=1 fde=101   (exit 0)
$ dstjit check --db artifacts/signatures_server.json --bin <exe>
verify: build_id=17fdacd3f5f6601f check=ok symbols=101 hotfixes=4 engine_slots=1 fde=101   (exit 0)
```

- **唯一命中**：`verify_binary` 对每条 pattern 做全文件扫描并拒绝 `0` 或多命中；新增三条通过。
  独立 Python 复核：三条 pattern 均 **恰好 1 处**命中且 `hit == rva`。
- **幂等**：连续两次 `dstjit sign` 后 `artifacts/signatures_server.json` sha256 均为
  `5372181e3d308819cfad70f79ecb98d079df6b80d9333a620a6ed0b4cc0e79e0`，stdout 相同。
- **测试**：`cargo test --workspace` 全绿（`dstjit-sig` 26 个单测，新增 2 个）。

## 4. 改动范围（未改 hook/VM）

- 新增 `crates/dstjit-sig/src/io_hijack_sig.rs`：三条 landmark 定位 + 唯一 pattern 生成 + 最小化合并 hotfixes。
- `crates/dstjit-sig/src/lib.rs`：导出上述 API。
- `crates/dstjit-cli/src/main.rs`：`Sign` 真正签名并合并；`Verify`/新增 `Check` 走 `verify_binary`；
  `Plan` 改用 `load_frozen`。
- `crates/dstjit-sig/src/hotfix.rs`：运行期 `locate_hotfixes` 跳过本阶段尚未实现识别器的 hotfix，
  避免 S1 新增数据让 `mode=jit` 启动失败；已实现的 `engine.register_debug_getsize` 仍 fail-closed。
- `artifacts/signatures_server.json`：`hotfixes` 由 1 条变 4 条；`symbols`/`engine_slots`/锚点等不变。
- **未改** `dstjit-hook` / `dstjit-vm` / `dstjit-host` 的任何代码；未实现任何 hook。

## 5. 三行结论

1. 三条已入库：`injector.scripts_zip` 指向挂载函数 `0x53f80`（运行期串 VA=`0x43dc87`）、`lua.require_cfunc=0x43a5f0`、`lua.kleiloadlua_cfunc=0x1c6150`，均 `how=landmark`、pattern 全文件唯一。
2. `dstjit sign`/`verify`/`check` 均 exit 0（`hotfixes=4`，`fde=101`），两次 sign 逐字节相同；`cargo test --workspace` 全绿；未改 hook/VM。
3. `kleiloadlua` 不在任何静态 luaL_Reg 表（已列 `base_funcs/co_funcs/ll_funcs/pk_funcs` 与重定位证据），但由 `pushcclosure+setfield` 注册地标确定为 `0x1c6150`。
