# 18 一条命令跑完全部自动门禁：`tools/test-all.sh`

`tools/test-all.sh` 把之前分散的手工步骤收敛成一条命令：按固定 sha256 取上游
源码，构建 PUC Lua 参考库和四个 LuaJIT 变体，然后依次跑 `cargo build`、
`cargo test --workspace` 和 5 个 Python 验收脚本。任一步失败立即停止，打印
失败步骤，最后输出「步骤 / 结果 / 耗时」汇总表；只有全部通过才 `exit 0`。

## 用法

```sh
# 首次或干净环境：取源码、构建全部产物、跑全部门禁
tools/test-all.sh

# 复用已有 vendor/ 与 artifacts/，只跑 cargo + Python 门禁（快速回归）
tools/test-all.sh --skip-build

# 控制并行度（cargo 与 LuaJIT make）
tools/test-all.sh --jobs 8

# 离线：配合下面两个环境变量
DSTJIT_LUA_TARBALL=/path/to/lua-5.1.5.tar.gz \
DSTJIT_LUAJIT_TARBALL=/path/to/luajit-b82d612.tar.gz \
tools/test-all.sh --offline
```

也可以单独使用各步骤脚本：

```sh
tools/fetch-vendor.sh [--offline]
tools/build-ref.sh
tools/build-luajit.sh                         # artifacts/libluajit.so
tools/build-luajit.sh --with-patches p1a      # artifacts/libluajit-p1a.so
tools/build-luajit.sh --with-patches p3       # artifacts/libluajit-p3.so
tools/build-luajit.sh --with-patches p1a,p4   # artifacts/libluajit-p1a-p4.so
```

## 固定的上游版本

`tools/fetch-vendor.sh` 维护两个 pin。任何 sha256 不匹配都会在第一步失败，
并打印「校验失败 / 期望 sha256 / 实际 sha256」：

| 源码 | 来源 | pin |
|---|---|---|
| PUC Lua 5.1.5 | `https://www.lua.org/ftp/lua-5.1.5.tar.gz` | sha256 `2640fc56a795f29d28ef15e13c34a47e223960b0240e8cb0a82d9b0738695333` |
| LuaJIT v2.1 | `https://github.com/LuaJIT/LuaJIT/archive/b82d612fe6d4d9901e63cb9fb9d7ddd201b03180.tar.gz` | 固定 commit `b82d612fe6d4d9901e63cb9fb9d7ddd201b03180`，sha256 `f3d3ac2702e8fac5e7db30d8ac8092e5180113f769d6f5ae0ac88d1f79c2ae9e` |

LuaJIT 使用固定 commit 的 GitHub archive，而不是会移动的 `refs/heads/v2.1`
分支快照，因此 tarball 字节可复现；脚本另外校验解压后的
`src/luajit_rolling.h` 版本串包含 `LuaJIT 2.1`、`.relver` 为数字（当前为
`1795877850`，即 `LuaJIT 2.1.1795877850`）。

下载结果缓存在 `vendor/downloads/`；解压目录 `vendor/lua-5.1.5/`、
`vendor/luajit-2.1/` 与校验标记都在 gitignore 的 `vendor/` 下。目录已存在且
标记里的 sha256 匹配时会跳过下载与解压。

### 离线方式

```sh
DSTJIT_LUA_TARBALL=/abs/path/lua-5.1.5.tar.gz \
DSTJIT_LUAJIT_TARBALL=/abs/path/luajit-b82d612fe6d4d9901e63cb9fb9d7ddd201b03180.tar.gz \
tools/test-all.sh --offline
```

离线模式不做任何网络请求；本地包同样按上表 sha256 校验，校验失败同样在第一步
退出。若没有设置环境变量，则使用 `vendor/downloads/` 中已通过校验的缓存。

## 各步骤覆盖什么

| 步骤 | 命令 | 覆盖内容 |
|---:|---|---|
| 1 | `tools/fetch-vendor.sh` | 按 sha256 取 PUC Lua 5.1.5 与固定 commit 的 LuaJIT v2.1 源码 |
| 2 | `tools/build-ref.sh` | 用官方 5.1.5 源码构建 `artifacts/liblua51ref-gcc9.so` 并导出 `ref-functions-gcc9.json`；优先使用 gcc-9（`GCC9=` 或 PATH 中的 `gcc-9`，也会识别仓库内 `toolchain/gcc9`、本机 `/tmp/gcc9root` 的本地工具链），缺失时回退到宿主 C 编译器 |
| 3 | `tools/build-luajit.sh`（4 次） | 构建 `libluajit.so`、`libluajit-p1a.so`、`libluajit-p3.so`、`libluajit-p1a-p4.so`；保留 `.symtab`，不打 strip |
| 4 | `cargo build --workspace` | 全部 Rust crate 可编译 |
| 5 | `cargo test --workspace` | Rust 单元/集成测试（含加载 `artifacts/liblua51ref-gcc9.so` 的 PUC dump 路径） |
| 6 | `python3 tools/authz-test.py` | `assets/luajit_surface.lua` 的 authz/沙箱表面 46 项正反用例，加载 `libluajit-p1a.so` |
| 7 | `python3 tools/p1a-test.py`、`p3-test.py`、`p4-test.py` | P1a source 记录 + `string.dump` 桥；P3 默认拒绝预编译 LuaJIT 字节码并按 state 选择加入；P4 upvalue 上限 200 |
| 8 | `python3 tools/luajit-smoke.py` | `dlopen` + `luaL_newstate/luaL_openlibs/lua_pcall/lua_close` 冒烟 |

`--skip-build` 只跳过步骤 1–3，要求上表产物已存在；步骤 4–8 仍然完整执行，
适合改 Rust 或 Python 代码后的快速回归。

## 边界：不在本门禁内的真机项

`tools/test-all.sh` 是**宿主机上的自动门禁**，只证明源码可复现、Rust 测试与
Python 验收全绿，不等价于真机验证。以下内容明确不在此门禁内，也不应由它
触发：

- `tools/run_dstjit12.sh`：需要真实 DST 安装目录/二进制与运行时环境；
- `tools/run_perf_ab.sh`：需要真机 perf A/B 环境与性能基线；
- `tools/shortbody/` 的短函数匹配、`engine-*` 报告等离线分析；
- Docker/Steam/安装类命令的真实外部系统交互。

这些真机或性能项仍需按各自文档单独执行，不应把 `test-all.sh` 全绿当作真机
兼容性结论。
