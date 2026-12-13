# 15a · CLI 第一段：steam / install / uninstall / status / doctor

本单只实现 `docs/12-cli-and-image.md` 中**不依赖多 shard、不依赖运行中控制台**的部分。
所有命令无交互、可在 CI 直接跑；`--dir` 一律取绝对路径（相对路径按当前目录补全）。

## 1. 用法样例

### 1.1 `dstjit steam install|update`

```sh
# 首次安装（匿名登录）
dstjit steam install --dir /srv/dst

# 指定 app / 分支 / 文件校验 / steamcmd 路径
dstjit steam install --dir /srv/dst --app 343050 --branch public --validate \
  --steamcmd /opt/steamcmd/steamcmd.sh

# 更新已有安装（steam 分支）
dstjit steam update --dir /srv/dst --branch public --validate
```

调用形态固定：

```text
steamcmd +force_install_dir <dir> +login anonymous +app_update <app>
         [-beta <branch>] [validate] +quit
```

- `--branch public`（默认）不追加 `-beta`；其他值转成 `-beta <branch>`。
- `--user` 只接受 `anonymous`，其他值退出 2。
- 成功判据：`steamcmd` 退出码 0，且输出含 `Success! App '<app>' fully installed`
  或 `Success! App '<app>' already up to date`。
- stdout 打印 `app=` / `branch=` / `dir=`、`step=steam` 阶段行与 `build_id`（从
  `steamapps/appmanifest_<app>.acf` 读取，读不到写 `n/a`）。
- 日志：`<dir>/bin64/lib64/dstjit/dstjit-cli.log`；steamcmd 原始输出全文另存
  `<dir>/bin64/lib64/dstjit/steamcmd-<UTC>.log`（日志里同时以 `steamcmd:` 前缀保留）。
- `--yes` 为无交互一致性保留；本命令不会读 stdin。
- 目录不可创建/不可写 → 5；steamcmd 缺失、非 0 或没有成功行 → 3。

### 1.2 `dstjit install`

```sh
dstjit install --dir /srv/dst
dstjit install --dir /srv/dst --from /usr/local/lib/dstjit/release
dstjit install --dir /srv/dst --vm puc
```

发布目录查找顺序：`--from` → `$DSTJIT_RELEASE_DIR` → `/usr/local/lib/dstjit/release`
→ `dstjit` 同级的 `release/` → 当前目录。目录必须含 shim、host、libluajit；
`signatures_server.json` 缺失或无法解析按 4 退出。`dstjit.json` 缺失时取
`/config/dstjit.json`，再缺失才写内置默认值。

落位结果：

```text
<dir>/bin64/lib64/dstjit/
  libInjector.so            # shim
  libdstjit_host.so         # host
  libluajit-*.so*           # 保持发布物文件名
  signatures_server.json
  dstjit.json
  install.json              # marker，最后写
  dstjit-cli.log
```

wrapper 内容（`<dir>/bin64/dontstarve_dedicated_server_nullrenderer_x64`）：

```sh
#!/bin/sh
# dstjit-wrapper v1
if [ ! -e '<dir>/bin64/dontstarve_dedicated_server_nullrenderer_x64_1' ]; then
  echo "dstjit: real server binary missing: ..." >&2
  exit 5
fi
export LD_PRELOAD='<dir>/bin64/lib64/dstjit/libInjector.so'
export LD_LIBRARY_PATH='<dir>/bin64/lib64/dstjit':'<dir>/bin64/lib64'
exec '<dir>/bin64/dontstarve_dedicated_server_nullrenderer_x64_1' "$@"
```

幂等规则：

- 产物按内容哈希比对，相同不重写；
- 入口已是 `# dstjit-wrapper v1` 时不再备份，`*_1` 一旦存在永不覆盖；
- 入口不是我们的 wrapper 且 `*_1` 已存在时，缺 `--yes` 退出 2，加 `--yes` 只覆盖入口、
  不动 `*_1`；
- 入口是 wrapper 但 `*_1` 缺失 → 5（不猜测真身）；
- wrapper 是最后一步切换；切换前失败原可执行文件不动，切换失败会回滚。

`install.json` 记录 `install_id`、`dstjit_version`、产物 sha256、真身 build_id、
签名 build_id 与 VM。签名 build_id 与真身不一致只打印 WARN，不阻止安装。

`--vm jit|puc` 写入 `dstjit.json` 的 `LuaVmType`；目标已有配置时只更新 VM 两个键，
其余键保持不动。内置配置同时写 CLI 的 PascalCase 键与 host 读取的 snake_case 键。

### 1.3 `dstjit uninstall`

```sh
dstjit uninstall --dir /srv/dst
```

- 入口是我们的 wrapper 时：删除 wrapper，把 `*_1` 改回原名，再删除
  `<dir>/bin64/lib64/dstjit/`。
- 已经是干净状态（入口非 wrapper 且无 `*_1`）再跑一次返回 0。
- 入口非 wrapper 但存在 `*_1`，或 wrapper 但 `*_1` 缺失 → 5，且不删除任何东西。

### 1.4 `dstjit status`

```sh
dstjit status --dir /srv/dst
dstjit status --dir /srv/dst --json
```

只读，不修改文件。日志优先读 `<dir>/bin64/lib64/dstjit/DSTJIT_*.log`，再读
`dstjit-host.log`；配置读 `dstjit.json`；签名读 `signatures_server.json`；哨兵检查
`dstjit.running` / `dstjit.alive` 及配置里的 `sentinel_dir`。

固定六行（`vm/world` 合并为第 6 行），缺证据写 `UNKNOWN` 并在 `evidence` 里写 `n/a`：

```text
boot     OK  evidence=1796925377.100 INFO boot: shim loaded
hook     OK  evidence=1796925377.110 INFO hook: chdir installed at 0x...
inject   OK  evidence=1796925377.120 INFO inject: triggered by ../data
config   OK  evidence=1796925377.121 INFO config: lua_vm_type=jit ... source=/srv/dst/bin64/lib64/dstjit/dstjit.json
verify   OK  evidence=build_id=17fdacd3f5f6601f want=17fdacd3f5f6601f db=.../signatures_server.json
vm/world OK  VM=jit world=generated sentinel=clear result=接入成功 first=n/a
status: OK
```

判定规则（写死，便于 CI grep）：

- 六行中任一行 `FAIL` → `status: FAILED`。
- 无 `FAIL`，但存在 `UNKNOWN`/`STALE`、`VM=game`、`world!=generated` 或哨兵存在
  → `status: DEGRADED`。
- 六行全 `OK`、`VM=jit`、`world=generated` 且哨兵不存在 → `status: OK`。
- `world=generated` 证据来自日志 `World generated`；哨兵存在且尚未到 worldgen 时记
  `world=pending`，该行仍可 `OK`（表示服正在跑），总判定为 `DEGRADED` 的“运行中”。
- `install.json` 的 `real_build_id` 与当前真身不一致 → `world=stale`、该行 `STALE`，
  提示重启后重新验证。

各行的判定关键字：

| 行 | OK 证据 | FAIL 证据 |
|---|---|---|
| boot | `boot: shim loaded`（或任意 `boot:` 非失败行） | `boot: failed` / `dlerror` |
| hook | `hook: chdir installed` / `installed injector startup hook` | `hook: chdir install failed` / `hook: chdir not found` |
| inject | `inject: triggered by ../data` / `Inject start` | `Inject failed` / `inject: failed` / 上次未正常退出的 crash 行 |
| config | `dstjit.json` 可解析，或日志有 `config:` 生效行 | `ERROR config:` 或 JSON 非法 |
| verify | 签名 build_id 等于真身 sha256 前 16 位，或日志 `check=ok` | build_id 不匹配或日志 `check=FAILED` |
| vm/world | `VM=jit` 且 `world=generated`（运行中允许 pending） | `VM=n/a` 或 world 既非 generated 也非运行中 pending |

`--json` 在原有诊断字段（`boot/hook/inject/config_level/verify/vm/world/sentinel/result/status/first/evidence`）
之外输出安装态：`dir/installed/wrapper/real_elf/libs{injector,host,luajit}/signatures/config/binary_sha256/build_id`。
`installed` = 入口是 dstjit wrapper 且三个 `.so`（injector、host、libluajit）都在
`<dir>/bin64/lib64/dstjit/`；wrapper / 签名判定沿用 `status` 既有逻辑。

### 1.5 `dstjit doctor`

```sh
dstjit doctor --dir /srv/dst
dstjit doctor --dir /srv/dst --steamcmd /opt/steamcmd/steamcmd.sh
```

只读，逐项输出 `PASS` / `WARN` / `FAIL`：

- `steamcmd`：可执行文件是否存在；缺失 → `FAIL`。
- `platform`：x86_64 + glibc；非 x86_64 → `FAIL`，识别不到 glibc → `WARN`。
- `ports`：从 `<dir>/DoNotStarveTogether/**/cluster.ini` 的 `[NETWORK] server_port`
  读取（缺省 10999）；端口被占用只 `WARN`（可能正是运行中的服务器）。
- `writable`：服务器根与 dstjit 目录是否可写；不可写 → `FAIL`。
- `signature`：签名库 build_id 与当前真身 sha256 前 16 位比较；不匹配 → `FAIL`，
  并打印 `db=` 与 `bin=` 两个值；未安装/无签名库 → `WARN`。
- `wrapper`：入口是 wrapper 且 `*_1` 存在 → `PASS`；wrapper 但缺备份 → `FAIL`；
  尚未安装 → `WARN`。
- `disk`：`df -P` 可用空间；低于 2 GiB → `WARN`。

**任一 `FAIL` ⇒ 退出码 5**（本单按派工单统一为 5；`docs/12` 中 3/4/5 分级取码留待后续命令统一）。
`WARN` 不改变退出码。

## 2. 退出码

| 码 | 含义 | 典型场景 |
|---|---|---|
| 0 | 成功 | `status` 表示“报告已生成”，健康与否看六行 |
| 2 | 参数/用法错 | 缺 `--dir`、`--user` 非 anonymous、install 冲突缺 `--yes` |
| 3 | steam 失败 | steamcmd 缺失、非 0、无 Success 行 |
| 4 | 签名失败 | 签名文件缺失/无法解析 |
| 5 | 安装/权限/环境失败 | 目录不可写、缺 shim/host/libluajit、`*_1` 冲突、doctor 任一 FAIL |

参数错误优先；运行期多项失败按 `5 > 4 > 3` 取码（本单涉及的命令）。

## 3. 本单未做

- `run` / `cmd` / `mod` / Docker（15b/15c）。
- 不改 hook/vm/host 的行为逻辑；`install` 只调用现有签名库解析 API 并落位产物。
- `steam update` 不强制预检 `appmanifest_<app>.acf`：由 steamcmd 自己处理；失败时仍按 3
  退出并保留完整日志，提示先跑 `steam install`。
