# 10c S2：`scripts.zip` 同长度原地改写（可关、失败只告警）

- 日期：2026-12-11；分支 `jerry/arch`
- 范围：只改这一处常量；不实现 `require`/`kleiloadlua` 钩子（S3）。

## 1. 配置

`dstjit.json` 新增可选键 `disable_game_scripts_zip`，默认 `false`：

```json
{ "disable_game_scripts_zip": true }
```

- 缺省不报错（兼容旧配置）；类型错误记 ERROR 并回退 `false`。
- 生效值回显在 `config: ... disable_game_scripts_zip=...` 日志行。

## 2. 运行期流程

`inject_once()` 在签名自检（`verify_binary`）之后、VM 模式选择之前调用
`maybe_redirect_scripts_zip()`：

1. `disable_game_scripts_zip=false` → 什么都不做；
2. 自检失败 → `WARN io: scripts.zip rewrite skipped: signature self-check failed`；
3. 用签名库 `injector.scripts_zip` 的 hotfix pattern 定位挂载函数，再只解码该函数体，
   解出 `"DEV=databundles/scripts.zip\0"` 的字符串 RVA，`base + rva` 得运行期 VA；
4. 读当前 28 字节：前 27 字节必须逐字节等于 `DEV=databundles/scripts.zip`，第 28 字节为 0，
   否则 `Skipped(内容不符)`（**不修改页面**）；
5. `mprotect` 所在页为 RW（从 `/proc/self/maps` 记录原权限），原地写 27 字节
   `DEV=databundles/script1.zip`（结尾 NUL 不写），回读校验后恢复原权限；
6. 成功：
   `INFO io: scripts.zip redirected at 0x… (DEV=databundles/script1.zip)`；
   任一步失败（mprotect/写/回读）→ `WARN io: scripts.zip rewrite failed: …`。

所有失败路径都只 WARN，**绝不阻止启动**；改的是进程内存，磁盘文件不动。

## 3. 代码

- `crates/dstjit-compat/src/io_hijack.rs`
  - `redirect_scripts_zip(addr) -> Result<RedirectOutcome, String>`（`Redirected | Skipped(reason)`）；
  - 页面权限记录/恢复、同长度写入、回读校验；
  - 三个单测（见下）。
- `crates/dstjit-sig/src/io_hijack_sig.rs`
  - `locate_scripts_zip_string(exe, db) -> Result<u64, Error>`：hotfix pattern → 函数 → 串 RVA；
  - golden 测试校验该 RVA 指向原常量。
- `crates/dstjit-host/src/inject.rs`
  - `maybe_redirect_scripts_zip()` + 纯分类 `redirect_log_line()`（Err/Skipped 一律 WARN）；
  - 在 `self_check` 之后调用。
- `crates/dstjit-host/src/config.rs`：新增配置键。
- `crates/dstjit-host/Cargo.toml`：依赖 `dstjit-compat`。
- `crates/dstjit-host/src/vm_wire.rs`：`module_base` 提升为 `pub(crate)` 供复用。

## 4. 单元测试

| 用例 | 断言 |
|---|---|
| `redirects_in_place_and_restores_read_only_prot` | anon 页先降为 `PROT_READ`，改写后内容=`script1.zip` 版、NUL 不变、权限恢复为 `PROT_READ` |
| `mismatched_content_is_skipped_and_untouched` | 内容不符 → `Skipped`，页面逐字节不变 |
| `mprotect_denied_returns_err_without_panic_or_write` | `O_RDONLY + MAP_SHARED` 让 `mprotect(RW)` 返回 EACCES → `Err`，不 panic、不写入 |
| `redirect_log_line_never_aborts_on_failure` | `Err`/`Skipped` → `WARN`；成功行格式精确匹配 |
| `golden_scripts_zip_string_points_at_the_constant` | 运行期定位的 RVA 指向 `DEV=databundles/scripts.zip\0` |

## 5. 真机验证（flag=true）

部署 shim/host 后，game 与 jit 各起一次 master（为满足“散脚本”前提，测试时把同 build 的
`data/databundles/scripts.zip` 解压到 `data/scripts`，测试后删除）：

```text
# game
verify: build_id=17fdacd3f5f6601f check=ok symbols=101 hotfixes=4 engine_slots=1 fde=101
io: scripts.zip redirected at 0x5c3a63289c87 (DEV=databundles/script1.zip)
vm: mode=game (no api replacement)
[00:00:03]: Mounting file system databundles/scripts.zip skipped.
[00:00:17]: World generated on build 765779 ...
MODE game world=1 rc=0

# jit
verify: build_id=17fdacd3f5f6601f check=ok symbols=101 hotfixes=4 engine_slots=1 fde=101
io: scripts.zip redirected at 0x58a5b103dc87 (DEV=databundles/script1.zip)
vm: mode=jit lib=.../libluajit-p1a-p4.so symbols=98 ...
[00:00:03]: Mounting file system databundles/scripts.zip skipped.
[00:00:19]: World generated on build 765779 ...
MODE jit world=1 rc=0
```

- 两次都到 `World generated`，rc=0；
- `scripts.zip skipped` 说明常量已被改成不存在的 `script1.zip`，引擎转而使用 `data/scripts` 散文件；
- 复原后原可执行文件 sha256 仍为
  `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`（文件从未被修改）；
  无残留 lib/config/log/unsafedata/cluster，`data/scripts` 已删除。

> 注意：本 build 的 `data/scripts` 默认不解压，只有 `scripts.zip`；所以 flag=true 必须配合散脚本
> （或后续 S3 的文件路由）才能启动。这是上游 `DisableScriptZip` 的既定前提，不是本改写的缺陷。

## 6. 验收

- `cargo test --workspace` 全绿；
- 改动文件无新增 clippy warning（剩余 `dstjit-host/src/lib.rs:23` 与 unused-deps 为既有）；
- 已提交到 `jerry/arch`。
