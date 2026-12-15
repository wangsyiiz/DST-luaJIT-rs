# 17 · 首字母短别名（argv 归一化）

短别名**不注册到 clap**，只在 `main()` 解析前做 argv 文本替换：

```rust
let argv: Vec<OsString> = std::env::args_os().collect();
let cli = Cli::parse_from(normalize_argv(argv));
```

因此 `--help` 里仍然只有长选项，不存在第二套 clap 定义；`dstjit run -d /srv/dst -v jit
-s all` 与 `dstjit run --dir /srv/dst --vm jit --shard all` 完全走后一套解析。

## 1. 别名表（唯一权威）

```
全局:        -h=--help  -v=--version
run:         -d=--dir -c=--cluster -s=--shard -v=--vm -k=--skip-sign -n=--no-console
cmd:         -d=--dir -c=--cluster -s=--shard -w=--wait -t=--timeout -r=--strict -j=--json
steam:       -d=--dir -a=--app -b=--branch -v=--validate -s=--steamcmd -u=--user -y=--yes
install:     -d=--dir -f=--from -v=--vm -y=--yes
uninstall:   -d=--dir
status:      -d=--dir -j=--json
doctor:      -d=--dir -s=--steamcmd
sign:        -b=--bin -o=--out -c=--clues -j=--ref-json -s=--ref-so -t=--strict -r=--report
verify:      -d=--db -b=--bin
check:       -b=--bin -d=--db
engine:      -b=--bin -j=--ref-json -s=--ref-so -c=--clues -o=--out
exports:     -b=--bin
reset-sentinel: -d=--dir -c=--config
plan:        -d=--db -b=--base
mod add:     -d=--dir -c=--cluster -e=--enable -s=--shard -t=--steamcmd -j=--json -J=--json-events
mod update:  -d=--dir -c=--cluster -e=--enable -s=--shard -t=--steamcmd -j=--json -J=--json-events
mod list:    -d=--dir -c=--cluster -j=--json
mod remove:  -d=--dir -p=--purge-overrides -s=--shard -j=--json
mod search:  -l=--local-only -a=--api-key -j=--json
mod check-updates: -d=--dir -c=--cluster -j=--json
dev new:     -d=--dir -n=--name -j=--json
dev list:    -d=--dir -j=--json
dev apply:   -d=--dir -c=--cluster -s=--shard -j=--json
```

steam 的 `-d/-a/-b/-v/-s/-u/-y` 对 `steam install` 与 `steam update` 都适用。
`mod add/list/remove/search/check-updates` 各用自己那一行，不与 `mod` 单独的命令共享。

冲突处理：同一子命令里 `-v` 有业务含义时（run/install/steam 的 `--vm`/`--validate`）
按子命令表优先；没有定义 `-v` 的子命令才回落到全局 `--version`。`-h` 始终是
`--help`。

## 2. 归一化规则

1. 只处理 `-x` 与 `-x=value`（x 为单个 ASCII 字母）；命中当前子命令表就换成 `--long` /
   `--long=value`。
2. 当前子命令 = 第一个非选项参数（跳过全局 `-h`/`-v`）；`mod` / `steam` / `dev` 再看第二个
   非选项参数。子命令应写在参数最前面，例如 `dstjit mod add ...`。
3. `--` 之后一律原样透传：`dstjit run -- -s foo` 的 `-s foo` 交给服务端。
4. 单独的 `-`、负数（`-1`、`-0.5`）、未知别名（`-z`）、多字母组合（`-abc`）不改写，
   交给 clap 按未知参数报错（退出码 2）。
5. 非 UTF-8 参数不改写，保持原样。
6. 帮助正文不出现短选项；`--help` / `--version` 仍只有长形式。

## 3. 验证

- 单元测试 `alias_tests`：逐条覆盖上表、`-x=value`、`--` 透传、负数/未知别名、
  全局与子命令 `-v` 冲突。
- 集成测试 `tests/short_alias.rs`：每个子命令至少一组 `-x` vs `--long`，断言退出码
  与 stdout 逐字节相同；另测 `-d=/path`、`-z` 退出 2、`-- -s foo` 原样透传。
- 现有 `help_uses_linux_wording` 继续断言 `dstjit <cmd> --help` 中 `-x,` 为 0 命中。
