# 10d / P6a：`load(reader)` 首次 EOF 再读一次

状态：完成（VM 行为补齐）。产物 `artifacts/libluajit-p1a-p4-p6a.so`。
补丁 `patches/p6a-load-eof-retry.patch`（sha256
`95be6004ea56a26155bc820b9e6274b7851a50e4aacd43edf0baca07a64ac7ae`）。

## 1. 为什么 PUC 5.1 是两次

PUC 5.1 的 reader 调用点全部经过 `luaZ_fill()`（`vendor/lua-5.1.5/src/lzio.c`）：

```c
int luaZ_fill (ZIO *z) {
  const char *buff = z->reader(L, z->data, &size);
  if (buff == NULL || size == 0) return EOZ;   /* EOF 不写入 z->n/z->p */
  z->n = size - 1; z->p = buff;
  return char2int(*(z->p++));
}
```

关键点是 **EOF 不被记住**：返回 `EOZ` 时 `n`、`p` 不变，下一次
`luaZ_lookahead()` 在 `n == 0` 时还会再调一次 `luaZ_fill()`。

`lua_load()` 的解析路径恰好有两次独立的"首次取字符"：

1. `luaD_protectedparser()` 的 `f_parser()` 先 `luaZ_lookahead(z)` 取一个字节，
   判断是 bytecode（`0x1b`）还是源码。首调 EOF 时这里得到 `EOZ`，走源码分支。
2. 进入 `luaY_parser()` → `luaX_setinput()` → `next()`，词法器要自己的第一个
   字符，于是再次 `luaZ_fill()`。

所以"首调即 EOF"的 reader 在 PUC 5.1 下被调用 **2 次**；如果第 2 次拿到了源码，
源码读完后的正常收尾还会再取一次 EOF，总计 **3 次**（第 1 次签名探测、第 2 次
取到数据、第 3 次数据耗尽后的 EOF）。

LuaJIT 2.1 的 `lj_lex_setup()` 里第一次 `lex_next()` 就把"签名判断"和"词法器
首字符"合并在同一个缓冲字节上，首调 EOF 只调用 reader **1 次**。加密壳把
"reader 会被调两次"当作可观察副作用（第一次返回 nil 触发计时/解密分支，第二次
才给源码），在 LuaJIT 下第一次 nil 之后就没有第二次，`load()` 得到空 chunk。

## 2. 实现（我们自己的补丁）

`patches/p6a-load-eof-retry.patch` 只改 lexer 和 loader 入口：

| 文件 | 改动 |
|---|---|
| `src/lj_lex.h` | `LexState` 增加三个字节：`ds_eof_retry`（本 chunk 来自用户 `lua_Reader`）、`ds_eof_seen`（一次重试已用掉）、`ds_reader_fed`（reader 是否已给过数据） |
| `src/lj_lex.c` | `lex_more()`：reader 返回 NULL/0 且"还没给过任何数据"时，且 `ds_eof_retry` 有效，就**再调一次 reader**；第二次仍是 EOF 则正常返回 `LEX_EOF`。`lj_lex_setup()` 每 chunk 复位 `ds_eof_seen`/`ds_reader_fed` |
| `src/lj_load.c` | 抽出内部 `lj_load_reader(..., eof_retry)`；公开 `lua_load()`/`lua_loadx()` 传 1，`luaL_loadbufferx()`/`luaL_loadfilex()` 传 0 |

约束与取舍：

- **只重试一次**，且只在"reader 从未交付过数据"时重试。正常的一次性源码
  reader 仍然是"数据 + EOF"两次，多段 reader 仍是"n 段数据 + EOF"，
  行为与原生 LuaJIT 完全一致。
- **只对用户 reader 生效**：`luaL_loadbuffer` / `luaL_loadstring` /
  `luaL_loadfile` 走字符串/文件包装，不触发重试；这正是派工单要求的
  "不是字符串/文件直读"。
- Lua 层的 `load(reader)`（`lib_base.c` 的 `luaB_load`）走 `lua_loadx()`，
  因此自动获得该语义；壳拿到的第二次调用与 PUC 一致。
- P1a 的源码 tee 在重试后的数据上正常工作：第一次 NULL 不写入，第二次
  源码照常记录。

## 3. 计数实测（`python3 tools/p6a-test.py`）

同一个 ctypes reader，按调用序号返回列表里的 buffer；`None` 表示返回 NULL。

| 用例 | 原生 LuaJIT 2.1 | **P1a+P4+P6a** | PUC 5.1.5（`liblua51ref`） |
|---|---|---|---|
| a) 首调 EOF，二调 `"return 42"` | 1 次调用，空 chunk | **3 次，编译并执行，结果 42** | 3 次，结果 42 |
| a') 首调 EOF，二调仍 EOF | 1 次，空 chunk | **2 次，空 chunk** | 2 次，空 chunk |
| b) 一次给完整源码 | 2 次，结果 42 | **2 次，结果 42** | 2 次，结果 42 |
| c) 源码分两段给 | 3 次，结果 42 | **3 次，结果 42** | 3 次，结果 42 |

说明：派工单里的"PUC = 2 次"对应上游文档的"首调即 EOF"场景，即用例 a'
（重试仍是 EOF，正好 2 次）。用例 a 中第二次调用成功拿到源码后，PUC 还会为
正常收尾再读一次 EOF，所以 ground truth 是 3 次；我们的实现与 PUC 在
**(status, 返回值, 调用次数)** 上逐项相等，脚本中的 `a4` 断言就是这个等式。
原生 LuaJIT 在 a/a' 都是 1 次；补丁把 a' 从 1 改成 2、把 a 从 1（空 chunk）
改成 3（可执行 42），正常路径 b/c 不变。

`tools/p6a-test.py` 输出：

```
a  first-EOF reader calls: our=3 stock=1 puc=3
a' all-EOF reader calls: our=2 stock=1 puc=2
b  one-buffer reader calls: our=2 stock=2 puc=2
c  two-buffer reader calls: our=3 stock=3 puc=3
SUMMARY passed=9 failed=0
```

## 4. 构建与可复现

```
tools/build-luajit.sh --with-patches p1a,p4,p6a
```

- 产物：`artifacts/libluajit-p1a-p4-p6a.so`，3338592 bytes
- 连续两次干净重编 sha256 相同：
  `8dfb21e17f1204aaed0f1b64d127c56551a66abef6b6a17bb5f6917fa672b42d`
- 编译器 `gcc (GCC) 16.2.1 20261029`，`SOURCE_DATE_EPOCH=0`，
  `CCDEBUG=-g`，`TARGET_STRIP=@:`，保留 `.symtab`/`.debug_info`。
- 既有产物 sha256 未变：`libluajit-p1a-p4.so`
  `f62e27a8…0905c9`，`libluajit.so` `cae12e3e…c05a76`。

叠加顺序 `p3 → p1a → p4 → p6a` 也验证过：P3 与 P1a 都在
`global_State` 结尾追加字段，后应用的补丁上下文会差一行。`build-luajit.sh`
现在会在普通 `git apply` 失败时用 `-C0` 重试并打印提示，同时把
`Skipped patch` 视为硬错误（之前 `git apply` 在仓库子目录里会静默跳过
带 `diff --git` 头的补丁但返回 0，已修）。用该顺序一次性构建出的
`p3,p1a,p4,p6a` 组合也通过了 P1a/P4 测试；交付产物仍按派工单只保留
`p1a,p4,p6a`。

## 5. 回归

- `tools/p1a-test.py`、`tools/p3-test.py`、`tools/p4-test.py`：全绿。
- 其中 P1a/P4 测试额外以 `LUAJIT_TEST_LIB=artifacts/libluajit-p1a-p4-p6a.so`
  重跑：全绿（组合库没有丢既有补丁）。
- `tools/p6a-test.py`：9 PASS。
- `tools/luajit-smoke.py`：OK。
- `cargo test --workspace`：全绿。

## 6. 这对加密壳意味着什么

这类自校验壳的 reader 不是一个"纯数据源"，而是协议状态机：第一次调用返回
nil 并切换内部状态/记录"PUC 探测过"，第二次调用才吐源码或解密后的字节。
PUC 5.1 的 `luaZ_fill` 语义保证了这个顺序；原生 LuaJIT 合并了签名探测与
词法首读，只调一次，壳的第二次分支永远不执行，`load()` 拿到空 chunk，
后续 `assert`/自校验随即失败。P6a 让 LuaJIT 在同样输入下产生同样的
reader 调用次数与返回值，因此 workshop-3014076942（【璇儿】Xuaner 6.2.x）
这种"首调 EOF 的 `load(reader)`"不再在 VM 层被提前判死。它补的是
**可观察的 VM 语义**，不是解密算法，也不是安全绕过：壳自己的解密、校验、
错误处理都照旧运行，我们只是让 reader 的调用序列与 PUC 对齐。

## 7. 边界

- 未改游戏脚本、未改 host/注入层，只改 LuaJIT lexer/loader。
- 未做真机 mod 验证；真机验证某个加密 mod 需要单独的轮次和那份 mod。
