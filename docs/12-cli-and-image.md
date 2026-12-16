# 12 · CLI 与 Docker 交付形态

> 所有者已定：交付**不照上游 Mod 包形态**。对外只出两件东西：
> 一个 `dstjit` 二进制，和一个携带 SteamCMD、DST 专服、dstjit 与 Web 前端的 all-in-one 运行镜像。
> 本文只定接口与契约；代码放哪个 crate、哪个模块由实现单决定。
> 边界不变：只做 Linux x64 专服；不写存档（steam 自身缓存见 C）；所有命令可无人值守运行。

## 0. 公共目录契约

```
<dir>/                                      # 服务器根，所有命令的 --dir
├ bin64/
│  ├ dontstarve_dedicated_server_nullrenderer_x64     # 我们的 wrapper（唯一替换的入口）
│  ├ dontstarve_dedicated_server_nullrenderer_x64_1   # 真身备份，install 之后不再改动
│  └ lib64/dstjit/
│     ├ libInjector.so           # shim，由 wrapper 的 LD_PRELOAD 加载
│     ├ libdstjit_host.so        # host
│     ├ libluajit-5.1.so.2       # 我们带的 LuaJIT（实际文件名随发布物）
│     ├ signatures_server.json   # 本机签名库（权威）
│     ├ dstjit.json              # 本机配置（权威）
│     ├ install.json             # marker，可选，成功切换后最后写
│     ├ dstjit-cli.log           # CLI 追加日志，见 B6
│     ├ dstjit-host.log          # 运行时 host 日志
│     ├ DSTJIT_<cluster>_<shard>.log   # dstjit run 的每 shard 日志
│     ├ console.<cluster>.<shard>      # dstjit run 的控制通道（FIFO 或 Unix socket）
│     └ dstjit.running           # 运行哨兵：host 启动写、正常退出删
├ data/ mods/ ...                # 游戏文件；install/update 不碰存档与 mod 配置
├ ugc_mods/<cluster>/<shard>/content/322330/<modid>   # 仅 dstjit mod 写
└ DoNotStarveTogether/ ...      # 集群与存档：只读
```

Wrapper 是 `#!/bin/sh` 的稳定契约：设 `LD_PRELOAD=<dir>/bin64/lib64/dstjit/libInjector.so`，
设 `LD_LIBRARY_PATH` 含 `<dir>/bin64/lib64/dstjit` 与 `<dir>/bin64/lib64`，然后
`exec <dir>/bin64/dontstarve_dedicated_server_nullrenderer_x64_1 "$@"`。必须 `exec`（保 PID/信号/退出码），
不得 `cd`，不得吞参数或环境变量；`_1` 缺失时打印一行错误并以 `5` 退出。

## A. CLI 子命令面

公共规则：`--dir` 一律取绝对路径；不跟随需要人工输入的 prompt。二次确认统一用 `--yes`。
`--help`/`--version` 永远成功（0）。

```
dstjit steam install|update --dir <server-dir> [--app 343050] [--branch public]
                            [--validate] [--user anonymous]
用途：用 steamcmd 拉取/更新 DST 专服，默认匿名登录。
参数：--app 默认 343050；--branch public 表示正式分支，其他值转成 steamcmd 的 -beta；
      --validate 透传 validate；--user 只接受 anonymous，其他值直接 2。
输出：stdout 打印 app/branch/dir、steamcmd 阶段行、最终 build_id；完整输出进 dstjit-cli.log。
调用形态固定：`steamcmd +force_install_dir <dir> +login anonymous +app_update <app>
[validate] +quit`；不读 stdin、不保存密码。
失败：目录不可写/无法创建 → 5；steamcmd 缺失、非 0、或输出中没有
      `Success! App '<app>' fully installed.` / `already up to date.` → 3。steam install 成功后若
      <dir>/bin64/dontstarve_dedicated_server_nullrenderer_x64 不存在，也按 3。
      steam update 找不到 steamapps/appmanifest_<app>.acf 时提示先跑 steam install，退出 3。

dstjit install --dir <server-dir> [--from <release-dir>] [--yes]
用途：把发布物装进服务器：shim/host/libluajit/signatures/dstjit.json →
      <dir>/bin64/lib64/dstjit/；写 wrapper；把原可执行文件重命名为 *_1；最后写 marker。
参数：--from 查找顺序：显式值 → $DSTJIT_RELEASE_DIR → /usr/local/lib/dstjit/release
      → dstjit 同级的 release/ → 当前目录；必须含 shim、host、libluajit、
      signatures_server.json；dstjit.json 缺失时取 /config/dstjit.json，
      再缺失才写内置默认值。目标已有 dstjit.json 时默认不覆盖（用 config set 改）。
输出：每条产物的源/目标/哈希、wrapper 状态、备份路径、install_id；签名 build_id
      与真身不一致时额外打印 WARN 与两个 build_id（不阻止安装，交给 update 重签）。
失败：缺 shim/host/libluajit、目录或文件不可写 → 5；目标已被非我们写的
      文件占用且 *_1 已存在 → 5
      （加 --yes 才允许覆盖目标，*_1 永不被覆盖）；签名文件缺失或无法解析 → 4
      （真身 = 入口是我们的 wrapper 时取 *_1，否则取入口本身；build_id 不匹配只警告）。
      入口已是我们的 wrapper 但 *_1 缺失 → 5（不猜测真身，先人工/`uninstall` 处理）。
      切换 wrapper 前失败，原可执行文件不动；切换后失败，按 B2 回滚。

dstjit update --dir <server-dir> [--validate]
用途：一条龙：steam update → 对“新二进制”sign → check → 打印 status 六行。
参数：--validate 只作用于本轮的 steam 阶段。要求已 install（入口是 wrapper 且 *_1 存在）
      且服务器已停：dstjit.running 存在或同类进程仍在跑时拒绝（5），不替服主 kill。
输出：四个阶段各一行 step=steam|sign|check|status，最后打印 status 六行。
失败：steam 阶段 → 3；sign 或 check 阶段 → 4（旧签名库保留，见 B2/D2）；
      权限或运行中 → 5。任何失败都恢复上一份可起服的二进制/wrapper/签名。

dstjit uninstall --dir <server-dir> [--purge]
用途：一键恢复原可执行文件：仅当入口是我们的 wrapper 时删除 wrapper，并把 *_1 移回原名。
参数：--purge 额外删除 <dir>/bin64/lib64/dstjit/；该命令本身即明确动作，不再二次确认。
输出：恢复的路径；--purge 时列出删除项。失败：无 *_1、入口不是我们的 wrapper、
      或不可写 → 5，且不删除任何东西。

dstjit status --dir <server-dir>
用途：读日志/marker/哨兵，输出固定六行，并回答“本轮算不算接入成功”。
输出：见 D3 的六行格式；只诊断，不修改。退出 0 = 报告已生成（健康与否看六行），
      2 = 参数错，5 = 目录/日志完全不可读。

dstjit doctor --dir <server-dir>
用途：环境自检：steamcmd 是否存在、x86_64/glibc、端口占用（读集群配置，默认 10999）、写权限、
      签名 build_id 是否匹配当前真身、wrapper/备份是否完整、磁盘空间。
输出：每项一行 PASS|WARN|FAIL；端口被占用只 WARN（可能就是正在跑的服）。
失败：3 = steamcmd 缺失/不可执行；4 = 签名 build_id 不匹配；5 = 权限/架构/glibc/目录无效。
      多项同时失败按 5 > 4 > 3 取码；doctor 永不改文件。

dstjit config get|set --dir <server-dir> [key[=value]]
用途：读写 <dir>/bin64/lib64/dstjit/dstjit.json。
参数：get 无 key 打印全部键；set 只接受 LuaVmType(jit|game)、
      DisableJITWhenServer(bool)、EnabledGenGC(bool)、log_level。
输出：get 打印 key=value 与 source=<文件>；set 回显旧值→新值。
失败：未知键/非法值 → 2；文件不可写 → 5。写入必须原子替换，坏 JSON 不得落盘。

dstjit sign --bin <path> [-o signatures_server.json] [--build-id <id>]
用途：对目标 ELF 生成完整签名库；输出含 build_id、bin_sha256、符号数、生成时间。
失败：2 = 参数错；4 = 未能产出完整库；5 = 二进制/输出不可读写。

dstjit verify --db <db> --bin <bin>
用途：离线校验 db 中每个符号都能在当前二进制解析。
输出：逐条 miss + 汇总；失败：4 = 任一符号解析失败；5 = 文件不可读。

dstjit check --dir <server-dir> [--bin <bin>] [--db <db>]
用途：安装态校验：真身 + 本机签名库 + 预期导出集合是否一致（含 build_id）。
输出：build_id、符号总数、首个不匹配符号与汇总。
失败：4 = build_id 或符号不匹配；5 = 目录/文件不可读。

dstjit exports --bin <path>
用途：列出 lua_ / luaL_ / luaopen_ 导出及地址。失败：5 = 不是可读 ELF。
输出：每行 `<addr> <name>`；不是 ELF 时只看 `step=exports` 的错误行。

dstjit plan --bin <path> [--db <db>]
用途：只打印“符号 → 锚/偏移/解析状态”的计划，不写文件，用于上线前对照。
输出：逐符号 `name anchor offset status` 与汇总。
失败：4 = 存在无法解析的符号；5 = 输入不可读。

dstjit reset-sentinel --dir <server-dir> [--force]
用途：删除 dstjit.running。哨兵里的 PID 仍存活时拒绝（5），--force 才删。
输出：删除的路径；文件不存在时打印 `no sentinel` 并退出 0。
失败：5 = 进程仍在或目录不可写。
```

### A1. `dstjit run`（一键起服）

```
dstjit run --dir <server> [--vm jit|puc] [--shard <name>|master|all] [--cluster <name>]
           [--skip-sign] [-- <透传给服务端可执行文件的参数>]
用途：校验/补装 wrapper 与产物 →（除非 --skip-sign）先 sign+check → 按 --vm 设定注入侧
      VM → 按 shard 前台 exec 服务端可执行文件，聚合日志并透传信号/退出码。
参数：--dir 必填；--cluster 缺省取 <dir>/DoNotStarveTogether/ 下唯一含 cluster.ini 的目录，
      多个或没有 → 2 并列出候选；--shard 缺省 all，选择规则见 A4；
      --vm 缺省读 dstjit.json 的 LuaVmType，jit ⇒ jit，puc ⇒ 强制 game；
      --skip-sign 跳过 sign+check，但 build_id 不匹配仍降级 puc；
      -- 之后的参数原样追加到每个 shard 的服务端命令行。
启动：1) 入口不是我们的 wrapper 或 shim/host/libluajit 缺失 → 先按 install 契约补装（幂等），
         这些产物失败才 5；签名文件缺失/损坏不算补装失败，按下一步降 puc；
      2) 发现 cluster 与 shard；3) 对当前真身 sign+check，失败打 ERROR、保留旧签名库，
         只把受影响 shard 的 VM 降为 puc，不阻止起服；4) 每个 shard exec
         wrapper --conf_dir <cluster 根绝对路径> -shard <name> <透传参数>；
      VM 通过子进程的 LuaVmType 传递（CLI 覆盖 dstjit.json）。
输出：每个 shard 一行 `shard=<name> vm=jit|puc log=<path> channel=<path>`；
      聚合 stdout/stderr，前缀 `[<cluster>/<shard>]`；结束给汇总。
fail-safe：每个 shard 独立判定；某 shard 签名/VM 失败只降级它自己，不拖垮其他 shard。
前台：子进程输出同时进终端与 DSTJIT_<cluster>_<shard>.log；SIGINT/SIGTERM 转发给全部
      子进程；任一 shard 非 0 ⇒ run 非 0；子进程退出码原样透传（可能为 1）。
失败：参数/cluster/shard 选择错 → 2；补装/产物/权限 → 5；签名失败不退出，降级 puc 后继续；
      所有 shard 都起不来 → 返回首个非 0 子进程码。
```

### A2. `dstjit cmd`（送控制台命令）

```
dstjit cmd <command...> [--dir] [--cluster] [--shard <name>|master|all] [--wait] [--timeout 5s]
用途：把一条控制台命令送进 dstjit run 建立的通道。
通道：<dir>/bin64/lib64/dstjit/console.<cluster>.<shard>；Unix socket 优先，FIFO 次之。
参数：--dir 省略时取 $DSTJIT_DIR，否则当前目录；--cluster 规则同 A1；
      command 用空格连接成一行并补换行；--shard 缺省 master（广播必须显式 --shard all）；--wait 默认关闭；
      --timeout 默认 5s，接受 `5s`/`500ms`；--shard all 逐 shard 送并加前缀。
--wait：发送前记录 DSTJIT_<cluster>_<shard>.log 的偏移；发送后读新增行到超时；
        超时仍无新增 → 如实打印 `无输出`，命令本身仍算已送出（0）。
输出：每个 shard `sent`；带 --wait 时再打印该 shard 的响应；失败 shard 单独列出。
失败：无通道（服务端不是 dstjit run 起的，或 run 已退出）→ 明确报错
      `console channel not found; start the server with dstjit run`，退出 5，不假装成功；
      参数错 → 2；通道写失败 → 5；--wait 超时不算失败。
```

### A3. `dstjit mod`（add / search / list / remove）

```
dstjit mod add <modid|workshop-url> [--dir] [--cluster] [--shard <name>|master|all] [--enable]
dstjit mod search <keyword> [--local-only] [--api-key <key>]
dstjit mod list [--dir] [--cluster] [--json]
dstjit mod remove <modid> [--dir] [--cluster] [--purge-overrides]
```

子命令只有这四个动词；**不保留 `ls` 别名**，`dstjit mod ls` 按参数错退出 2。
`--dir` 省略时取 $DSTJIT_DIR，否则当前目录；`--cluster` 规则同 A1；`search` 没有
`--dir` 参数，也按这一规则定位本地 mod。

`add`：接受 modid 或创意工坊 URL（`...?id=123` / `/sharedfiles/filedetails/?id=123`）；
非法 id → 2。steamcmd 固定 `+login anonymous +workshop_download_item 322330 <modid>`，
失败 → 3。先下载到临时目录，校验后落到
`<dir>/ugc_mods/<cluster>/<shard>/content/322330/<modid>`；缺省 `--shard all` 时每个 shard
各一份，已存在则 staging 后替换，旧内容在替换成功前不动。落位后必须有 `modinfo.lua`，
否则 → 5 并保留现场用于诊断。`--enable` 才写覆盖文件：优先
`<cluster>/<shard>/modoverrides.lua`，不存在时以 `<cluster>/modoverrides.lua` 为模板
（也没有则在 per-shard 路径新建）；写前把目标备份为 `.bak`，写入 `enabled=true` 与空配置项；不带 `--enable`
绝不碰 `modoverrides.lua`。逐 shard 落位/写覆盖：某个 shard 失败只列该项并继续其余，
最终退出 5。输出 modid/名字/大小/shard/写入的覆盖文件。

`search`：缺省只搜本地已装 mod（id 前缀 + `modinfo.lua` 的 name 关键字，扫所有 shard，
按 modid 去重）；有 `--api-key` 或环境 `STEAM_API_KEY` 时才额外查 Steam
`IPublishedFileService/QueryFiles`（appid 322330），结果标 `source=steam` 并去重。
`--local-only` 强制只搜本地。没有 key 必须明写“只能搜本地（未提供 STEAM_API_KEY）”，
不许编造远端结果；API 失败打印错误并保留本地结果，退出 3。

`list`：列出 modid / 名字（读 `modinfo.lua`）/ 大小 / 所在 shard / 是否在 `modoverrides` 中启用；
`--json` 输出 `{"mods":[{id,name,installed,size_kb,enabled,configuration_options}],"setup":[...]}`，
其中 `name` 由 `mod info` 的沙箱结果给出（locale 取 `cluster.ini` 的 `cluster_language`），
`configuration_options` 为各 shard `modoverrides.lua` 当前值；只读，目录不可读 → 5。

`remove`：删除所有 shard 下该 modid 的 ugc 目录；不存在也返回 0（幂等）。
`--purge-overrides` 才按 add 的路径规则从覆盖文件中删除条目，写前备份 `.bak`；否则覆盖文件
原样保留，并在 stdout 警告条目仍指向已删除 mod。`--json` 输出
`{id,removed_files,setup_removed,overrides_removed,purge_overrides,errors}`。
参数错 → 2；权限/删除失败 → 5。

### A4. shard 语义

```
发现：读 <cluster>/cluster.ini 的 [SHARD]；枚举 <cluster>/ 下每个含 server.ini 的子目录，
      一个子目录 = 一个 shard，shard 名 = 目录名；名字/数量不固定，不预设固定分片名。
选择：--shard <name> 精确匹配目录名；--shard master 解析 server.ini 中 is_master=true 的
      那个（找不到或不止一个 → 2 并列出候选）；--shard all = 全部。
      run / mod 缺省 = all；cmd 缺省 = master（15c 订正）。
命名：日志 <dir>/bin64/lib64/dstjit/DSTJIT_<cluster>_<shard>.log；
      通道 <dir>/bin64/lib64/dstjit/console.<cluster>.<shard>。
传参：run 对每个 shard 传 --conf_dir <cluster 根绝对路径> -shard <name>，再追加 `--` 后参数。
生灭：run 启动时为选中 shard 建通道，正常/异常退出都清理；残留旧文件视为 stale，
      cmd 必须报无通道，不得复用。
```

### A5. VM 选择（`--vm jit|puc`）

```
优先级：--vm > dstjit.json 的 LuaVmType > 默认 jit。
jit：子进程 LuaVmType=jit；要求签名 build_id 与当前真身匹配；不匹配 → ERROR + 本 shard
     降为 puc，仍然起服。
puc：子进程 LuaVmType=game；不依赖签名，JIT 失败不影响起服。
--skip-sign：沿用现有签名库；签名缺失/损坏或 build_id 仍不匹配时同样按 shard 降 puc。
每 shard 独立：降级互不影响；日志写 `VM=jit|game degrade=<reason>`。
```

## B. 关键契约

### B1 幂等

`install`/`update` 重复跑结果一致：产物按内容哈希比对，相同不重写；wrapper 已是我们的
（带 `# dstjit-wrapper v1` 标记）时不重复备份；`*_1` 一旦存在就永不覆盖。`install.json`
记录 install_id、dstjit_version、artifact 哈希、真身 build_id、签名 build_id；重跑只更新变化项。
`run` 补装时复用同一套 install 幂等逻辑；`mod add` 已存在同 modid 时先 staging 再替换，不堆积副本。

### B2 可回滚（fail-safe）

所有写操作先在 `<dir>/bin64/lib64/dstjit/.staging/` 落盘并校验，再切换；**wrapper 切换是最后一步**。
`update` 的顺序固定为：快照上一代可起服状态（入口真身、wrapper、signatures，以及 steam
本轮可能改写的 `bin64/`、`data/`）到 `rollback/` → 把真身放回入口
（让 steam 更新真身而不是我们的 wrapper）→ steam update → 新真身为 `*_1`、重写 wrapper →
sign → check。快照粒度可用硬链接/增量，不复制存档。任一步失败：恢复 `rollback/`，旧 build
继续可起服；旧签名库保留（成功替换后旧库以 `signatures_server.json.prev` 留存，不删除）。
`uninstall` 是最终一键回滚。
`run` 的 sign 步骤同样先 staging；失败只保留旧库并把该 shard 降为 puc，不改写已安装的
wrapper/产物，也不触发回滚。

### B3 无交互

禁止任何 stdin prompt/密码输入/“按回车继续”。CI、docker run、systemd 下必须直接跑完。
需要二次确认的动作只认 `--yes`（如 install 覆盖冲突）；缺 `--yes` 时打印所需参数并退出 2，
不等待。`uninstall` 这类命令本身就是明确动作，不再二次确认，也绝不 prompt。
steam 只走 `+login anonymous`；stdin 视为关闭。非 TTY 与 TTY 行为一致。

### B4 退出码

`0` 成功（status 表示“报告已生成”）；`2` 参数/用法错；`3` steam 失败；
`4` 签名失败（fail-safe 已生效）；`5` 安装/权限/环境失败。
参数错误优先；运行期多项失败按 `5 > 4 > 3` 取码。不得用 1 表示业务失败；
`run` 是唯一例外：子进程退出码原样透传（可能为 1），run 自身前置失败仍用 2/5。

| 命令 | 退出码（非 0） | 失败后怎么办 |
|---|---|---|
| `steam install/update` | 2 参数/非 anonymous；3 steamcmd 缺失、非 0、无 Success 行；5 目录/权限 | 看 `step=steam` 与 `steamcmd:` 行；查网络/磁盘/app 343050/branch，修复后原命令重跑 |
| `install` | 2 参数；4 签名文件缺失/损坏；5 缺产物、权限、`*_1` 冲突 | 看 `step=install` 的缺项/冲突行；补 `--from` 或处理 `*_1`（冲突时人工确认后 `--yes`）；build_id 不匹配属 WARN，跑 `update` |
| `update` | 2 参数；3 steam；4 sign/check；5 运行中/权限 | 先停服；steam 看 3 的日志；sign/check 看 `step=sign/check`，旧库仍在，修好后重跑 |
| `run` | 2 参数/cluster/shard 选择；5 补装/产物/权限；子进程非 0 原样透传（可能为 1） | 看 `DSTJIT_<cluster>_<shard>.log` 与 run 汇总；签名失败只降 puc；查 `VM=`/`degrade=` 行 |
| `cmd` | 2 参数；5 无通道/通道写失败 | 确认 `dstjit run` 在跑且 `console.<cluster>.<shard>` 存在；无通道按提示改用 run；`--wait` 无输出返回 0 |
| `mod add/search/list/remove` | 2 参数/modid；3 steam 下载或 Steam API；5 落位/权限/缺 modinfo | 看 `step=mod` 与 steamcmd 行；缺 modinfo 保留现场；只有 `--purge-overrides` 才动覆盖文件，先查 `.bak` |
| `uninstall` | 2 参数；5 无备份/入口非 wrapper/不可写 | 先 `doctor` 确认 `*_1`；不要手删文件；修权限后重跑 |
| `sign` | 2 参数；4 产库失败；5 读写 | 看 `step=sign` 的 miss/解析行；用 `verify`/`plan` 对照，换目标 build 或补锚 |
| `verify`/`check`/`plan` | 2 参数；4 符号/build_id 不匹配；5 不可读 | 看首个 `CHECK_SYMBOL_MISS` 行；对照 `exports` 与 `signatures_server.json`；必要时重签 |
| `exports` | 2 参数；5 不可读 ELF | 确认路径与 x86-64 ELF；看 `step=exports` 的 `dlerror` 类信息 |
| `status` | 2 参数；5 目录/日志不可读 | 六行里首个非 OK 行就是下一步入口；见 D3 |
| `doctor` | 2 参数；3 steamcmd；4 签名；5 环境/权限 | 按 FAIL 行逐项修；端口占用属 WARN，先确认是否本服在跑 |
| `config get/set` | 2 未知键/非法值；5 不可写 | 看 `step=config` 的 key/allowed 行；修值或权限后重跑 |
| `reset-sentinel` | 2 参数；5 进程仍在/不可写 | 先停服；确认不是误判后才 `--force` |

### B5 不碰存档

允许写：`<dir>/bin64/`（仅 wrapper、`*_1`、`lib64/dstjit/`）与 steam 自己管理的
`<dir>/steamapps/`、游戏文件。存档/集群目录（`DoNotStarveTogether/`、`~/.klei` 下被指向的目录）
只读。`install/update/run/sign/verify/check/status/doctor` 不写 `ugc_mods/` 与
`modoverrides.lua`；只有 `dstjit mod add`（写 `ugc_mods/`，`--enable` 才写覆盖）与
`dstjit mod remove`（删 `ugc_mods/`，`--purge-overrides` 才写覆盖）可以写这两处，
覆盖文件写前必须备份 `.bak`。`mod` 的下载目录固定为
`<dir>/ugc_mods/<cluster>/<shard>/content/322330/<modid>`。
任何命令的日志/哨兵/控制通道都落在 `lib64/dstjit/`，不落到存档目录。

### B6 日志

每一步追加写 `<dir>/bin64/lib64/dstjit/dstjit-cli.log`，同时关键行打 stdout。
行格式：`<UTC RFC3339> <level> step=<name> code=<CODE> msg=<...>`；代码稳定，便于 grep 与 D3 定位。
steamcmd 原始输出全文进日志（`steamcmd:` 前缀）。日志不轮转、不截断；host 的
`dstjit-host.log` 由运行时写，CLI 不截断。`dstjit run` 另为每个 shard 写
`DSTJIT_<cluster>_<shard>.log`（同时也是 cmd --wait 的响应来源）；`cmd` 的发送与响应、
`mod` 的下载/落位/覆盖文件改写都写 `step=cmd|mod` 行。日志路径建不出来时，写命令直接以 5 退出，
读命令（status/doctor）退化为 stdout 并明确告警。

## C. Docker 镜像契约

镜像用途：**all-in-one 运行镜像**，同时携带 SteamCMD、DST 专服（Steam app `343050`，
安装在 `/server`）、dstjit CLI、JIT 发布产物/签名输入与 Web 控制台前端；默认入口启动
`dstjit serve`，可在 Web 控制台里启动/停止 DST 专服，也可用同一镜像执行
`doctor`/`status`/`steam update` 等 CLI 子命令。

```
多阶段：web-builder 用 node:22-bookworm-slim 执行 npm ci && npm run build，产物 /src/web/dist；
        builder 用 rust:1-bookworm 先把 /src/web/dist 复制到 workspace 的 web/dist 供 build.rs 嵌入，
        再执行 fetch-vendor、shortbody/build-ref-gcc9（固定 Ubuntu 20.04
        GCC 9.4 debs，LUA_TARBALL 来自 fetch-vendor）、build-luajit(p1a,p4,p6a)
        与 cargo build --release -p dstjit-cli -p dstjit-host -p dstjit-shim；
        参考库必须与 DST 二进制的 GCC 9.4 代码生成匹配，否则运行期 sign 失败会降级 puc/JIT 不生效。
        运行层用 debian:bookworm-slim，装 SteamCMD 32 位依赖（lib32gcc-s1 lib32stdc++6
        libc6-i386）与 DST 64 位依赖（libstdc++6 libcurl3-gnutls ca-certificates curl tar xz-utils）。
steamcmd：安装到 /opt/steamcmd，包装脚本 /usr/local/bin/steamcmd（exec /opt/steamcmd/steamcmd.sh "$@"）；下载包校验 SHA256。
DST 专服：构建期以 steam 用户执行 app_update 343050 validate 到 /server。
dstjit：/usr/local/bin/dstjit；JIT 产物、签名与参考/线索输入在 /usr/local/lib/dstjit/release/。
前端：构建期由 web-builder 产出 web/dist 后由 build.rs 嵌入 dstjit 二进制，运行层不单独部署静态目录。
install：构建期以 steam 用户执行 dstjit install --dir /server --from /usr/local/lib/dstjit/release --vm jit
         （LuaJIT VM）；不执行 dstjit sign（镜像默认 DSTJIT_SKIP_SIGN=1，直接使用安装期完整签名）。
签名库：artifacts/signatures_server.json 现含 107 symbols、engine hotfix（engine.register_debug_getsize）
        与 engine_slots（core.vm.execution_error）；runtime sign（dstjit sign / run::sign_and_check）
        会从旧签名库合并保留 engine hotfix 与 engine_slots。
默认 VM：镜像默认 jit；Docker smoke 断言 vm: mode=jit、hotfix: installed=1 与 World generated。
入口：ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]，CMD ["serve"]；
      entrypoint 默认 exec dstjit serve --dir /server，参数由 DSTJIT_SERVE_* 环境变量决定：
      DSTJIT_SERVE_LAN（默认 1 → --lan）、DSTJIT_SERVE_GIT（默认 1；0 → --no-git 关闭 /git/*）、
      DSTJIT_SERVE_MCP（默认 1 → --mcp）、DSTJIT_SERVE_BIND / DSTJIT_SERVE_ADVERTISE_IP（可选）、
      DSTJIT_SERVE_STATIC_DIR（可选，默认空；非空时追加 --static-dir 覆盖内嵌前端）、
      DSTJIT_SERVE_SAVES_ROOT（默认 /home/steam/.klei/DoNotStarveTogether）。
      非 serve 子命令与显式 serve 参数原样 exec 给 dstjit（显式参数优先，不再读取 DSTJIT_SERVE_*）。
用户：非 root 的 steam 用户，uid/gid 1000，HOME=/home/steam，USER steam
端口：8087/tcp（Web/API/MCP）、10999/udp（master）、10998/udp（caves）
卷：镜像声明 /home/steam/.klei 为 VOLUME（存档/cluster）；/server（服务端目录，含游戏文件、mods、
    ugc_mods、serve.sqlite3、dev_mods 与 JIT 产物）与 /home/steam/.steam（steam 缓存/凭据）
    是镜像/容器内目录，不映射卷；compose 只使用命名卷 dstjit-saves:/home/steam/.klei
配置优先级：install 时 --from/dstjit.json → /config/dstjit.json → 内置默认；
            已存在的 <server>/.../dstjit.json 永不被镜像覆盖。
架构：仅 linux/amd64；不支持 arm64/armv7（镜像与二进制都不标多架构）。
标签：ghcr.io/wangsyiiz/dst-luajit-rs:<version> 与 :latest；生产建议钉 digest。
```

示例：

```sh
docker compose up -d

docker compose run --rm dstjit doctor --dir /server
docker compose run --rm dstjit status --dir /server

docker compose run --rm dstjit steam update --dir /server --validate

docker run --rm ghcr.io/wangsyiiz/dst-luajit-rs:latest doctor --dir /server
```

使用宿主机 bind mount 存档目录时，目录必须让 uid 1000 可写；compose 默认使用 `dstjit-saves`
命名卷避免宿主机 uid 映射问题。镜像默认 CMD 是 `dstjit serve`，运行时由容器内 dstjit 进程管理专服。

## D. 还要写清的三件事

### D1 与 startup runbook 的关系

现有手动起服/装配步骤（`docs/…startup-flow` 一类 runbook，本分支未合入时以
`docs/03-injection.md` + `docs/04-rust-port.md` 的装配步骤为准）按下表迁移：

| 原手动步骤 | 现在由谁做 |
|---|---|
| 装 steamcmd、`app_update 343050`、切 branch、validate | `dstjit steam install/update` |
| 拷 shim/host/libluajit/signatures 到 `bin64`，改启动脚本加 LD_PRELOAD | `dstjit install` |
| 备份原可执行文件、写 wrapper、写 marker | `dstjit install`（幂等，不重复备份） |
| 每个新 build 重新生成/校验签名 | `dstjit update` 内的 sign + check，或单独 `sign`/`verify` |
| 按 shard 起服、聚合日志、处理信号 | `dstjit run`（缺省全部 shard，单 shard 独立 fail-safe） |
| 向运行中的 shard 送控制台命令 | `dstjit cmd`（无通道必须报错，不假装成功） |
| 下载/启用/列出/删除服务器 mod | `dstjit mod add/search/list/remove` |
| 崩后清 sentinel、判断上次是否崩过 | `dstjit reset-sentinel` + `dstjit status` |
| 根据日志判断 boot/hook/inject/VM/world 到哪一步 | `dstjit status` / `dstjit doctor` |

仍需人工、CLI 不代劳：首次集群配置（`cluster.ini`、每个 shard 的 `server.ini`、
`worldgenoverride.lua`、`is_master` 设置与 shard 目录布局）、mod 内容与启用策略、
防火墙/NAT/端口映射、systemd/supervisor 守护、存档备份策略、停机窗口、
`LuaVmType` 的最终选择（可用 `config set` 或 `run --vm` 落值）、
非匿名 Steam 凭据（明确不支持）、CLI/镜像自身升级（拉新镜像，不自我更新）。

### D2 签名分发

镜像在 `/usr/local/lib/dstjit/release/signatures_server.json` 带一份**默认基线**（`source=image-baseline`）。
它只用于首次 bootstrap 与解释“还没为本机重签”，绝不跨 build 套用。

`install` 仅在服务器没有本机签名库时拷入基线，**不因基线 build_id 与当前真身不同而拒绝**，
只打印 WARN；`update` 必须对**本机新二进制**重签，产物写 `source=local-resign`，
记录 `build_id` 与 `bin_sha256`。两份不一致时：

1. 以本机重签为准；stdout 与日志同时打印两份的 `source`、`build_id`、路径；
2. 本机库 build_id 与当前真身不一致 = 无效，`status` 的 `verify` 行给 `FAIL`，
   `doctor` 给 `4`，提示重跑 `dstjit update`；
3. 新签名未通过 `check` 前，旧库只改名 `.prev`，不删除也不覆盖（B2/D2 共用同一条 fail-safe）。

### D3 失败可诊断

`status` 固定输出六行（`vm/world` 合并为第 6 行，同时给总判定），每行都带证据文件/关键字；
有 `DSTJIT_<cluster>_<shard>.log` 时优先读它，缺失再看 `dstjit-host.log`：

```
boot    OK|FAIL|UNKNOWN   证据：dstjit-host.log 首行 "boot:"；FAIL 时看 shim 是否被 LD_PRELOAD
hook    OK|FAIL|UNKNOWN   证据：dstjit-host.log "installed injector startup hook"
inject  OK|FAIL|UNKNOWN   证据：dstjit-host.log "Inject start"/"Inject failed"
config  OK|FAIL|UNKNOWN   证据：dstjit.json 生效键 + source=<文件>
verify  OK|FAIL|UNKNOWN   证据：signatures_server.json 的 build_id 对比当前真身
vm/world OK|FAIL|UNKNOWN  VM=jit|game  world=generated|pending|stale  sentinel=clear|present  result=接入成功|未成功|运行中 first=<行名>
```

判定：六行中 `boot/hook/inject/config/verify/vm-world` 全 OK、`VM=jit` 且 `world=generated`
才算“本轮接入成功”；`world=stale` 表示 update 后尚未重启验证，不是失败；哨兵 present
表示服正在跑，此时 `world=pending` 只表示还没到 `World generated`，也不判失败。
`status` 还对比 marker 里的上一轮 build_id 与当前真身：不一致时 `boot/hook/inject/vm/world`
一律标 `STALE`，`result` 不判成功，提示重启后再看。

| 现象 | 先看哪一行/文件 | 下一步 |
|---|---|---|
| steam 失败 | `dstjit-cli.log` 的 `step=steam` + `steamcmd:` 末 40 行 | 查网络/磁盘/`appmanifest_343050.acf`/branch，重跑 |
| 4 签名失败 | `step=sign` 的 `code=SIGN_*`、`signatures_server.json.prev` | 跑 `verify`/`plan` 对照；旧库仍在，修锚后重签 |
| 符号 miss | `step=check` 的 `CHECK_SYMBOL_MISS symbol=<name>` | `exports` 对数量，`plan` 看锚，必要时更新目标 build 支持 |
| 5 权限 | `step=install` 的 `code=INSTALL_PERM`；`ls -ld <dir>/bin64` | 修 owner/uid 映射；不要手改 `*_1` |
| boot FAIL | `dstjit-host.log` 的 `boot:`/`dlerror` | 查 wrapper 的 LD_PRELOAD 路径与 libInjector 是否存在 |
| hook FAIL | host log 的 `installed injector startup hook` | 查 host 是否加载、`../data` 触发点是否到达 |
| inject FAIL | host log 的 `Inject start` 附近 | 查依赖（`ldd`）、配置级联、签名 provider |
| config FAIL | `dstjit.json` + `dstjit config get` 的 source | 修非法/冲突键；确认 host 读的是本机文件 |
| verify FAIL | status 的 `verify build_id=… want=…` | 重跑 `dstjit update`；不要混用其他 build 的 JSON |
| vm FAIL | host log 的 `VM=` 与 `CreateLuaStateForCurrentVm` | 看签名/anchor；临时 `config set LuaVmType=game` 可回 PUC 起服 |
| run 起不来/选错 shard | `DSTJIT_<cluster>_<shard>.log` 首行 + `cluster.ini`/各 `server.ini` | 修 `[SHARD]`/`is_master`/目录名；`--shard` 列候选后重试 |
| run 降级 puc | `DSTJIT_<cluster>_<shard>.log` 的 `VM=`/`degrade=` | 是 fail-safe，不是起服失败；跑 `sign`/`check` 后重启该 shard |
| cmd 无通道 | `<dir>/bin64/lib64/dstjit/console.<cluster>.<shard>` | 服务端必须由 `dstjit run` 启动；确认 cluster/shard 名一致 |
| mod 下载/落位失败 | `dstjit-cli.log` 的 `step=mod` + `steamcmd:` 行 | 查 modid/网络/磁盘/权限；缺 `modinfo.lua` 时现场保留，不要先删 |
| mod search 结果不对 | `step=mod search source=local|steam` 行 | 无 key 时只可能有 local；有 key 查 API 错误与 appid 322330 |
| world 未生成 | 游戏 `server_log.txt`（只读）里 `World generated` | 先确认是 stale（重启）还是 worldgen 报错；看集群配置 |
| status/doctor 5 | CLI 错误行 + `<dir>/bin64/lib64/dstjit/` 权限 | 修 uid 映射/挂载/日志路径；doctor 的首个 FAIL 行即入口 |
| Docker 异常 | `status`/`doctor` 输出 + `docker inspect` 的挂载/用户 | 修 uid 映射或 `--platform linux/amd64` |
