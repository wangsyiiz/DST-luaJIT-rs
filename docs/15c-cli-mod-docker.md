# 15c · CLI 第三段：mod、Docker 与三条全局订正

本单新增 `dstjit mod add|list|remove|search` 与 `docker/` 镜像，并完成三条全局订正。

## 1. 三条全局订正

### 1.1 只保留长选项

删除了所有子命令的短选项（`sign --out` 不再有 `-o`），并用全局 `--help` 取代 clap
默认的 `-h`；现在 `--help` / `--version` 也只有长选项。

审计命令（对所有子命令逐个执行）：

```sh
for c in "sign" "verify" "check" "engine" "exports" "reset-sentinel" "plan" \
         "steam install" "steam update" "install" "uninstall" "status" "doctor" \
         "run" "cmd" "mod add" "mod list" "mod remove" "mod search"; do
  dstjit $c --help | grep -E '^[[:space:]]*-[a-zA-Z],' && echo "SHORT:$c"
done
```

结果：0 命中（集成测试 `help_uses_linux_wording` 也逐行断言 `-x,` 不存在）。

### 1.2 `cmd` 的 `--shard` 缺省改为 `master`

- `run --shard` 缺省 `all`；
- `mod add/remove --shard` 缺省 `all`；
- `cmd --shard` 缺省 `master`，广播必须显式 `--shard all`。

集成测试 `cmd_defaults_to_master_not_all` 在 3 shard 运行中只发送给 Master，并断言
Caves / CustomWorld 没有收到命令。

### 1.3 steamcmd 探测顺序

```
--steamcmd > $DSTJIT_STEAMCMD > PATH > /home/jerry/source/steamcmd/steamcmd.sh
           > /usr/local/bin/steamcmd > /opt/steamcmd/steamcmd.sh
```

集成测试 `policy.rs` 覆盖：env 覆盖 PATH、PATH 覆盖本机约定路径、PATH 为空时命中
`/home/jerry/source/steamcmd/steamcmd.sh`。

真 steamcmd 只读校验（未下载、未 validate）：

```sh
/home/jerry/source/steamcmd/steamcmd.sh +login anonymous +app_info_print 343050 +quit
```

结果：**成功**（exit 0），`AppID : 343050`，`public` 分支 `buildid 27075230`
（change number 42058465）。

## 2. `dstjit mod`

### 2.1 目录语义

本单把 mod 文件统一放在安装目录下：

```text
<install>/mods/
├ dedicated_server_mods_setup.lua     # 统一登记（ServerModSetup("<id>")）
└ <modid>/                            # 统一文件目录（modinfo.lua 必须在）
    ├ modinfo.lua
    └ ...
<install>/DoNotStarveTogether/<cluster>/<shard>/modoverrides.lua  # 仅 --enable / --purge-overrides 写
```

- 文件只下一份，不按 shard 复制；
- `--enable` / `--purge-overrides` 才按选中 shard 写 `modoverrides.lua`，写前备份 `.bak`；
- 不给 `--enable` 时不需要 cluster/shard，也不碰任何 `modoverrides.lua`。

### 2.2 子命令

```sh
# 下载/登记；不启用
dstjit mod add 123456 --dir /srv/dst
dstjit mod add "https://steamcommunity.com/sharedfiles/filedetails/?id=123456" --dir /srv/dst

# 下载并只在选中 shard 启用
dstjit mod add 123456 --dir /srv/dst --enable --shard Caves

# 列出文件 + 每个 shard 的启用状态
dstjit mod list --dir /srv/dst
dstjit mod list --dir /srv/dst --json

# 删除统一目录 + setup 登记；可选清理覆盖
dstjit mod remove 123456 --dir /srv/dst
dstjit mod remove 123456 --dir /srv/dst --purge-overrides --shard all

# 本地搜索；没有 key 时只搜本地
dstjit mod search test --dir /srv/dst
dstjit mod search test --dir /srv/dst --local-only
dstjit mod search test --dir /srv/dst --api-key "$STEAM_API_KEY"
dstjit mod search test --dir /srv/dst --json
```

行为：

- `add`：接受纯数字 id 或含 `?id=` / `&id=` 的创意工坊 URL；非法 id → 2。
  - 优先使用本地缓存 `<install>/steamapps/workshop/content/322330/<id>`；
  - 否则用探测到的 steamcmd 执行
    `+force_install_dir <install> +login anonymous +workshop_download_item 322330 <id> +quit`；
  - steamcmd 不可用时只写 `dedicated_server_mods_setup.lua`（由服务端自行拉取），打印 WARN；
  - 下载/复制后必须有 `modinfo.lua`，否则退出 5 并保留 staging 现场；
  - setup 追加 `ServerModSetup("<id>")`，已存在不重复。
- `list`：本地 `<mods>/<id>` + 每个 shard `modoverrides.lua` 的启用状态；
  `--json` 输出 `{"mods":[{id,name,installed,size_kb,enabled,configuration_options}],"setup":[...]}`。
- `remove`：删除 `<mods>/<id>` 与 setup 中该 id 的登记（幂等）；不 purge 时只警告覆盖文件
  仍引用该 mod；`--purge-overrides` 按选中 shard 删除覆盖条目并写 `.bak`。
  `--json` 输出 `{id,removed_files,setup_removed,overrides_removed,purge_overrides,errors}`。
- `search`：默认只搜本地（modid 前缀 + `modinfo.lua` name 关键字）；没有 key 时明确打印
  `只能搜本地（未提供 STEAM_API_KEY）`。有 key 且未加 `--local-only` 时调用
  `IPublishedFileService/QueryFiles`（appid 322330），结果标 `source=steam`；
  API 失败保留本地结果并退出 3。

退出码：参数/modid → 2；steam 下载 → 3；落位/权限/缺 modinfo → 5；其余 0。

## 3. Docker 镜像

文件：

```text
docker/Dockerfile
docker/build.sh
docs/16-docker.md
```

构建上下文是仓库根目录（builder 需要 `crates/` 与 `Cargo.lock`）：

```sh
sh docker/build.sh
# 等价：docker build -t dstjit:local -f docker/Dockerfile .
```

镜像要点：

- builder：`rust:1-bookworm`，`cargo build --release -p dstjit-cli --bin dstjit`。
- runner：`debian:bookworm-slim` + `lib32gcc-s1 lib32stdc++6 libstdc++6 ca-certificates
  curl tar xz-utils`；steamcmd 装到 `/opt/steamcmd` 并软链 `/usr/local/bin/steamcmd`。
- `ENTRYPOINT ["/usr/local/bin/dstjit"]`，`CMD ["--help"]`。
- 非 root 用户 `steam`（uid/gid 1000），`HOME=/home/steam`。
- 卷：`/server`、`/home/steam/.steam`、`/config`。
- 基线签名：`/usr/local/lib/dstjit/release/signatures_server.json`。
- 镜像不含游戏本体与存档，不做 HEALTHCHECK，不自我更新；只支持 `linux/amd64`。

本机验证：安装了 docker CLI（29.9.2），但 docker daemon socket 不可用
（`/var/run/docker.sock` 不存在 / permission denied），因此**未真 build**；
Dockerfile 与 build.sh 已按上述上下文写成，可评读。

## 4. 验收结果

- 无短选项：help 审计 0 命中，并纳入集成测试。
- `cmd` 缺省 master：`cmd_defaults_to_master_not_all` 通过。
- steamcmd 探测：3 条顺序用例通过；真 steamcmd `+app_info_print 343050` 成功，
  public buildid 27075230。
- mod：假 install + 3 shard 覆盖 add（统一目录 + setup）、`--enable` 只改 Caves、
  list（文本/JSON）、remove + `--purge-overrides`、search 无 key 明示只搜本地。
- `cargo test --workspace` 全绿；依赖的 gitignored 产物
  `artifacts/libluajit-p1a.so`、`artifacts/liblua51ref-gcc9.so` 从
  `/home/jerry/source/DST-luaJIT-rs/artifacts` 临时拷入验证后删除，未提交。
- clippy：改动文件无新增 warning。
