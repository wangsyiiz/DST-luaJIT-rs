//! `dstjit` CLI：steam / install / uninstall / status / doctor，以及
//! 对目标专服二进制生成/校验签名库。
//!
//! 签名工具用法：
//!   dstjit sign --bin <dontstarve_dedicated_server_nullrenderer_x64> --out signatures_server.json
//!   dstjit verify --db signatures_server.json --bin <...>

mod acf;
mod cluster;
mod cmd;
mod dev;
mod doctor;
mod install;
mod log;
mod lua_value;
mod mod_cmd;
mod mod_info;
mod mod_updates;
mod release;
mod run;
mod serve;
mod status;
mod steam;
mod update;
mod util;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use util::CliError;

#[derive(Parser, Debug)]
#[command(
    name = "dstjit",
    version = env!("DSTJIT_VERSION_DISPLAY"),
    about = "DST LuaJIT injector tooling (server only)",
    disable_help_flag = true,
    disable_version_flag = true
)]
struct Cli {
    /// 打印帮助
    #[arg(long, global = true, action = clap::ArgAction::Help)]
    _help: Option<bool>,
    /// 打印版本
    #[arg(long, action = clap::ArgAction::Version)]
    _version: Option<bool>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// 服务器 mod：add / list / info / remove / search / check-updates
    Mod {
        #[command(subcommand)]
        cmd: ModCmd,
    },
    /// 本地模组开发：new / templates / add / mkdir / update / list / apply / files / read / write（工程在 dev_mods/，与 mods/ 隔离）
    Dev {
        #[command(subcommand)]
        cmd: DevCmd,
    },
    /// 按 shard 前台起服，聚合日志并建立控制台通道
    Run {
        /// 服务器根目录
        #[arg(long)]
        dir: PathBuf,
        /// cluster 名（缺省取唯一的 cluster）
        #[arg(long)]
        cluster: Option<String>,
        /// shard 名 / master / all / 逗号列表（缺省 all）
        #[arg(long)]
        shard: Option<String>,
        /// VM 选择，覆盖 dstjit.json
        #[arg(long, value_parser = ["jit", "puc"])]
        vm: Option<String>,
        /// 跳过 sign+check
        #[arg(long)]
        skip_sign: bool,
        /// 不建控制台通道
        #[arg(long)]
        no_console: bool,
        /// 机器可读事件：stdout 每行一个 JSON（serve 用）
        #[arg(long)]
        json_events: bool,
        /// 透传给服务端的参数（放在 -- 之后）
        #[arg(last = true, num_args = 0..)]
        extra: Vec<String>,
    },
    /// 向 run 建立的控制台通道发送命令
    #[command(name = "cmd")]
    Console {
        /// 要发送的命令（空格连接成一行；与 --text-file 二选一）
        #[arg(num_args = 0..)]
        command: Vec<String>,
        /// 从文件或 stdin（`-`）读取要发送的 Lua 文本（与位置参数二选一）
        #[arg(long = "text-file")]
        text_file: Option<PathBuf>,
        /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
        #[arg(long)]
        dir: Option<PathBuf>,
        /// cluster 名
        #[arg(long)]
        cluster: Option<String>,
        /// shard 名 / master / all（缺省 master）
        #[arg(long)]
        shard: Option<String>,
        /// 等待该 shard 日志里的新输出
        #[arg(long)]
        wait: bool,
        /// --wait 超时（如 5s / 500ms）
        #[arg(long, default_value = "5s")]
        timeout: String,
        /// --wait 超时按失败退出 4
        #[arg(long)]
        strict: bool,
        /// 等待日志里出现该 marker（隐含 --wait）
        #[arg(long)]
        marker: Option<String>,
        /// 输出 JSON（每个 shard 一行）
        #[arg(long)]
        json: bool,
    },
    /// 启动 Web 控制台后端（JSON API + 静态托管，无登录）
    Serve {
        /// 服务器根目录
        #[arg(long)]
        dir: PathBuf,
        /// 监听地址（缺省 127.0.0.1:8087；对外需显式 0.0.0.0:...）
        #[arg(long)]
        bind: Option<String>,
        /// 监听局域网（host 改为 0.0.0.0，端口沿用 --bind 或 8087）
        #[arg(long)]
        lan: bool,
        /// 启用内置 MCP 服务（/mcp，缺省关闭）
        #[arg(long)]
        mcp: bool,
        /// 关闭内置 Git HTTP（/git/...，缺省开启）
        #[arg(long)]
        no_git: bool,
        /// 前端 dist 目录
        #[arg(long = "static-dir")]
        static_dir: Option<PathBuf>,
        /// 存档根目录（缺省 ~/.klei/DoNotStarveTogether）
        #[arg(long = "saves-root")]
        saves_root: Option<PathBuf>,
        /// 对外公布的连接 IP（缺省自动探测默认路由地址）
        #[arg(long = "advertise-ip")]
        advertise_ip: Option<String>,
        /// 指标环形缓冲点数（缺省 600）
        #[arg(long, default_value_t = 600)]
        history: usize,
        /// 开启 tick 耗时探针（缺省读 dstjit.json 的 tick_probe）
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        tick_probe: Option<bool>,
        /// tick 窗口环形缓冲点数（缺省 600）
        #[arg(long, default_value_t = 600)]
        tick_history: usize,
        /// /api/doctor 缓存秒数（缺省读 dstjit.json 的 doctor_cache_s，0 = 不缓存）
        #[arg(long = "doctor-cache")]
        doctor_cache_s: Option<u64>,
    },
    /// 用 steamcmd 安装或更新 DST 专服
    Steam {
        #[command(subcommand)]
        cmd: SteamCmd,
    },
    /// 把发布物装进服务器目录并写 wrapper（幂等）
    Install {
        /// 服务器根目录
        #[arg(long)]
        dir: PathBuf,
        /// 发布目录（含 shim/host/libluajit/signatures_server.json）
        #[arg(long)]
        from: Option<PathBuf>,
        /// 写入 dstjit.json 的 VM 选择
        #[arg(long, value_parser = ["jit", "puc"])]
        vm: Option<String>,
        /// 允许覆盖冲突入口（*_1 永不被覆盖）
        #[arg(long)]
        yes: bool,
        /// GitHub release tag（缺省 latest）
        #[arg(long)]
        tag: Option<String>,
        /// 忽略 ~/.dstjit 缓存，重新下载 release zip
        #[arg(long)]
        refresh: bool,
    },
    /// 自更新 CLI，可选同时更新 JIT so
    Update {
        /// 只查询当前/最新版本，不下载
        #[arg(long)]
        check: bool,
        /// 同时更新 JIT so 并应用到服务器目录
        #[arg(long)]
        jit: bool,
        /// GitHub release tag（缺省 latest）
        #[arg(long)]
        tag: Option<String>,
        /// 目标服务器目录（--jit 时使用；缺省 $DSTJIT_DIR 或当前目录）
        #[arg(long)]
        dir: Option<PathBuf>,
        /// 透传 install 覆盖确认
        #[arg(long)]
        yes: bool,
        /// 同版本也强制重新下载/替换
        #[arg(long)]
        force: bool,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 恢复原服务器入口并删除 dstjit 目录（幂等）
    Uninstall {
        /// 服务器根目录
        #[arg(long)]
        dir: PathBuf,
    },
    /// 只读诊断：输出六行状态与一行判定
    Status {
        /// 服务器根目录
        #[arg(long)]
        dir: PathBuf,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 只读环境自检：逐项 PASS/WARN/FAIL
    Doctor {
        /// 服务器根目录
        #[arg(long)]
        dir: PathBuf,
        /// steamcmd 路径
        #[arg(long)]
        steamcmd: Option<PathBuf>,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 扫描目标二进制，产出签名库 JSON
    Sign {
        #[arg(long)]
        bin: PathBuf,
        #[arg(
            long = "out",
            alias = "output",
            default_value = "signatures_server.json"
        )]
        output: PathBuf,
        /// 线索文件（名字 → 地标/调用关系/尺寸/立即数）
        #[arg(long, default_value = "clues_server.json")]
        clues: PathBuf,
        /// 参考函数表（默认官方 lua.org 5.1.5 GCC9 artifacts，可用 DSTJIT_REF_JSON）
        #[arg(long)]
        ref_json: Option<PathBuf>,
        /// 参考 .so（默认官方 lua.org 5.1.5 GCC9 artifacts，可用 DSTJIT_REF_SO）
        #[arg(long)]
        ref_so: Option<PathBuf>,
        /// 关闭默认开启的 C2 size-equal（产出严格档 A 用于对照）
        #[arg(long)]
        strict: bool,
        /// 把逐条发现报告写到文件（stdout 也会打印）
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// 校验现有签名库能否全部解析
    Verify {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        bin: PathBuf,
    },
    /// 同 verify：按 pattern 复核二进制并打印报告（新增条目的唯一性检查）
    Check {
        #[arg(long)]
        bin: PathBuf,
        #[arg(long)]
        db: PathBuf,
    },
    /// 参考实现驱动的四级函数发现引擎
    Engine {
        #[arg(long)]
        bin: PathBuf,
        #[arg(
            long,
            default_value = "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/ref-functions-gcc9.json"
        )]
        ref_json: PathBuf,
        #[arg(
            long,
            default_value = "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so"
        )]
        ref_so: PathBuf,
        #[arg(long, default_value = "clues_server.json")]
        clues: PathBuf,
        #[arg(long, default_value = "engine-report.md")]
        out: PathBuf,
    },
    /// 打印目标二进制里的 Lua 导出（lua_ / luaL_ / luaopen_）
    Exports {
        #[arg(long)]
        bin: PathBuf,
    },
    /// 删除崩溃哨兵 `<sentinel_dir>/dstjit.alive`
    ResetSentinel {
        /// 直接指定 sentinel 目录（优先于配置）
        #[arg(long)]
        dir: Option<PathBuf>,
        /// 指定 dstjit.json（否则 DSTJIT_CONFIG > 可执行同目录 dstjit.json）
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// 只解析签名库地址并打印接管计划（不写内存）
    Plan {
        #[arg(long)]
        db: PathBuf,
        /// 目标模块基址（hex 或十进制；默认 0）
        #[arg(long, default_value = "0")]
        base: String,
    },
}

#[derive(Subcommand, Debug)]
enum ModCmd {
    /// 下载/登记 mod，可选写入 modoverrides.lua
    Add(ModAddArgs),
    /// 更新已下载的 mod（steamcmd 加 validate）
    Update(ModAddArgs),
    /// 列出本地 mod 与各 shard 启用状态
    List(ModListArgs),
    /// 在沙箱里执行 modinfo.lua，输出名称、配置项与版本
    Info(ModInfoArgs),
    /// 删除本地 mod 与 setup 登记
    Remove(ModRemoveArgs),
    /// 搜索本地 mod（有 key 时再查 Steam）
    Search(ModSearchArgs),
    /// 对比本地版本清单与 Steam 最新版本
    CheckUpdates(ModCheckUpdatesArgs),
}

#[derive(clap::Args, Debug)]
struct ModAddArgs {
    /// modid 或创意工坊 URL
    modid: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// cluster 名（--enable 时需要）
    #[arg(long)]
    cluster: Option<String>,
    /// 写入选中 shard 的 modoverrides.lua
    #[arg(long)]
    enable: bool,
    /// shard 名 / master / all（缺省 all；仅 --enable 使用）
    #[arg(long)]
    shard: Option<String>,
    /// steamcmd 路径
    #[arg(long)]
    steamcmd: Option<PathBuf>,
    /// 输出单行 JSON（供控制台等程序调用）
    #[arg(long)]
    json: bool,
    /// stdout 每行一个 JSON 事件：start / progress / staged / done / error
    #[arg(long)]
    json_events: bool,
}

#[derive(clap::Args, Debug)]
struct ModListArgs {
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// cluster 名
    #[arg(long)]
    cluster: Option<String>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct ModInfoArgs {
    /// modid 或创意工坊 URL（--all 时省略）
    modid: Option<String>,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 输出该目录下所有已下载 mod
    #[arg(long)]
    all: bool,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
    /// 执行 modinfo 前设置的全局 locale（缺省 en）
    #[arg(long)]
    locale: Option<String>,
    /// PUC Lua 5.1 参考库路径（缺省 DSTJIT_REF_SO / artifacts）
    #[arg(long = "ref-so")]
    ref_so: Option<PathBuf>,
}

#[derive(clap::Args, Debug)]
struct ModRemoveArgs {
    /// modid
    modid: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// cluster 名（--purge-overrides 时需要）
    #[arg(long)]
    cluster: Option<String>,
    /// 同时清理 modoverrides.lua（先备份 .bak）
    #[arg(long)]
    purge_overrides: bool,
    /// shard 名 / master / all（缺省 all；仅 --purge-overrides 使用）
    #[arg(long)]
    shard: Option<String>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct ModSearchArgs {
    /// 搜索关键字
    keyword: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 只搜本地
    #[arg(long)]
    local_only: bool,
    /// Steam Web API key（缺省读 STEAM_API_KEY）
    #[arg(long)]
    api_key: Option<String>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct ModCheckUpdatesArgs {
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// cluster 名或 cluster 目录
    #[arg(long)]
    cluster: Option<String>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand, Debug)]
enum DevCmd {
    /// 在 <server>/dev_mods/<folder>/ 生成最小工程骨架
    New(DevNewArgs),
    /// 列出可用模板（blank / prefab / hook / recipe / worldgen / ui / server / character / component / widget）
    Templates(DevTemplatesArgs),
    /// 向已有工程追加模板文件或示例代码块
    Add(DevAddArgs),
    /// 在开发工程内创建目录（支持多级，父目录自动创建）
    Mkdir(DevMkdirArgs),
    /// 更新 <server>/dev_mods/<folder>/modinfo.lua 的顶层字段
    Update(DevUpdateArgs),
    /// 列出 <server>/dev_mods/*/ 开发工程
    List(DevListArgs),
    /// 把开发工程同步到 mods/<folder>/，可选合并 modoverrides.lua
    Apply(DevApplyArgs),
    /// 递归列出开发工程内文件
    Files(DevFilesArgs),
    /// 读取开发工程内单个文本文件
    Read(DevReadArgs),
    /// 写入开发工程内文本文件
    Write(DevWriteArgs),
}

#[derive(clap::Args, Debug)]
struct DevNewArgs {
    /// 工程文件夹名（[A-Za-z0-9_-]{1,64}，不能以 workshop- 开头）
    folder: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 模板（缺省 blank）
    #[arg(long, default_value = "blank")]
    template: String,
    /// prefab 模板的 prefab 名（缺省同 folder）
    #[arg(long = "prefab-name")]
    prefab_name: Option<String>,
    /// ui 模板的 widget 名（缺省 <folder>_widget）
    #[arg(long = "widget-name")]
    widget_name: Option<String>,
    /// character 模板的角色名（缺省同 folder）
    #[arg(long = "char-name")]
    char_name: Option<String>,
    /// 模组显示名称
    #[arg(long)]
    name: Option<String>,
    /// 模组描述
    #[arg(long)]
    description: Option<String>,
    /// 作者
    #[arg(long)]
    author: Option<String>,
    /// 版本
    #[arg(long)]
    version: Option<String>,
    /// 仅服务端（client_only_mod=false, all_clients_require_mod=false）
    #[arg(long, conflicts_with = "all_clients")]
    server_only: bool,
    /// 所有客户端必需（默认；client_only_mod=false, all_clients_require_mod=true）
    #[arg(long, conflicts_with = "server_only")]
    all_clients: bool,
    /// 跳过 git 初始化（默认会建 main 分支并做初始提交）
    #[arg(long)]
    no_git: bool,
    /// 写入 repo-local user.name（不传则继承 global）
    #[arg(long = "git-name")]
    git_name: Option<String>,
    /// 写入 repo-local user.email（不传则继承 global）
    #[arg(long = "git-email")]
    git_email: Option<String>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevTemplatesArgs {
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevAddArgs {
    /// 工程文件夹名
    folder: String,
    /// 模板：prefab / component / widget / character / worldgen / recipe / hook / server
    template: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 追加的文件/模板名（缺省同 folder；widget 缺省 <folder>_widget）
    #[arg(long)]
    name: Option<String>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevMkdirArgs {
    /// 工程文件夹名
    folder: String,
    /// 工程内相对目录路径（如 maps 或 scripts/prefabs）
    path: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevListArgs {
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevUpdateArgs {
    /// 工程文件夹名（[A-Za-z0-9_-]{1,64}，不能以 workshop- 开头）
    folder: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 模组显示名称
    #[arg(long)]
    name: Option<String>,
    /// 模组描述
    #[arg(long)]
    description: Option<String>,
    /// 作者
    #[arg(long)]
    author: Option<String>,
    /// 版本
    #[arg(long)]
    version: Option<String>,
    /// 仅服务端（client_only_mod=false, all_clients_require_mod=false）
    #[arg(long, conflicts_with = "all_clients")]
    server_only: bool,
    /// 所有客户端必需（client_only_mod=false, all_clients_require_mod=true）
    #[arg(long, conflicts_with = "server_only")]
    all_clients: bool,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevApplyArgs {
    /// 工程文件夹名
    folder: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// cluster 名或 cluster 目录；给出时合并写入 modoverrides.lua
    #[arg(long)]
    cluster: Option<String>,
    /// shard 名 / master / all（缺省 all）
    #[arg(long)]
    shard: Option<String>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevFilesArgs {
    /// 工程文件夹名
    folder: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevReadArgs {
    /// 工程文件夹名
    folder: String,
    /// 工程内相对路径（如 modinfo.lua 或 scripts/prefabs/demo.lua）
    path: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct DevWriteArgs {
    /// 工程文件夹名
    folder: String,
    /// 工程内相对路径（如 modinfo.lua 或 scripts/prefabs/demo.lua）
    path: String,
    /// 服务器根目录（缺省 $DSTJIT_DIR 或当前目录）
    #[arg(long)]
    dir: Option<PathBuf>,
    /// 内容来源；`-` 表示从 stdin 读取
    #[arg(long = "content-file")]
    content_file: PathBuf,
    /// 输出 JSON
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand, Debug)]
enum SteamCmd {
    /// 首次安装专服文件
    Install(SteamArgs),
    /// 更新已有专服文件
    Update(SteamArgs),
}

#[derive(clap::Args, Debug)]
struct SteamArgs {
    /// 服务器根目录
    #[arg(long)]
    dir: PathBuf,
    /// Steam app id
    #[arg(long, default_value_t = 343_050)]
    app: u32,
    /// 发布分支；public 表示正式分支，其他值转成 -beta
    #[arg(long, default_value = "public")]
    branch: String,
    /// 传给 steamcmd 做文件校验
    #[arg(long)]
    validate: bool,
    /// steamcmd 路径（默认从 PATH 或常见位置查找）
    #[arg(long)]
    steamcmd: Option<PathBuf>,
    /// 登录用户；仅支持 anonymous
    #[arg(long, default_value = "anonymous")]
    user: String,
    /// 无交互确认
    #[arg(long)]
    yes: bool,
}

fn main() -> ExitCode {
    env_logger::init();
    let argv: Vec<OsString> = std::env::args_os().collect();
    let cli = Cli::parse_from(normalize_argv(argv));
    match dispatch(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if !e.message.is_empty() {
                eprintln!("dstjit: {}", e.message);
            }
            ExitCode::from(e.code)
        }
    }
}

/// 首字母短别名 → 长选项。**只做 argv 文本替换，不注册 clap short**。
///
/// 规则见 `docs/17-cli-short-aliases.md`：`--` 之后原样透传；单独的 `-`、数字
/// （`-1`/`-0.5`）、未知别名与 `-xyz` 不处理，交给 clap 报错。
fn normalize_argv(argv: Vec<OsString>) -> Vec<OsString> {
    let key = command_key(&argv);
    let mut out = Vec::with_capacity(argv.len());
    let mut passthrough = false;
    for (index, arg) in argv.into_iter().enumerate() {
        if index == 0 {
            out.push(arg);
            continue;
        }
        if !passthrough {
            if arg.to_str() == Some("--") {
                passthrough = true;
                out.push(arg);
                continue;
            }
            if let Some(rewritten) = rewrite_alias(&arg, &key) {
                out.push(rewritten);
                continue;
            }
        }
        out.push(arg);
    }
    out
}

/// 第一个非选项参数，`mod`/`steam`/`dev` 再看第二个非选项参数。
fn command_key(argv: &[OsString]) -> String {
    let mut first: Option<(usize, String)> = None;
    for (index, arg) in argv.iter().enumerate().skip(1) {
        let Some(text) = arg.to_str() else {
            continue;
        };
        if text == "--" {
            break;
        }
        if text.starts_with('-') {
            continue;
        }
        first = Some((index, text.to_string()));
        break;
    }
    let Some((index, first)) = first else {
        return String::new();
    };
    if first == "mod" || first == "steam" || first == "dev" {
        for arg in &argv[index + 1..] {
            let Some(text) = arg.to_str() else {
                continue;
            };
            if text == "--" {
                break;
            }
            if text.starts_with('-') {
                continue;
            }
            return format!("{first} {text}");
        }
    }
    first
}

fn rewrite_alias(arg: &OsString, key: &str) -> Option<OsString> {
    let text = arg.to_str()?;
    if text == "-" || !text.starts_with('-') || text.starts_with("--") {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let letter = bytes[1] as char;
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    if bytes.len() > 2 && bytes[2] != b'=' {
        return None;
    }
    let long = alias_long(key, letter)?;
    if bytes.len() == 2 {
        Some(OsString::from(long))
    } else {
        Some(OsString::from(format!("{long}{}", &text[2..])))
    }
}

fn alias_long(key: &str, letter: char) -> Option<&'static str> {
    if let Some(found) = command_aliases(key)
        .iter()
        .find(|(short, _)| *short == letter)
    {
        return Some(found.1);
    }
    match letter {
        'h' => Some("--help"),
        'v' | 'V' => Some("--version"),
        _ => None,
    }
}

/// 每个子命令的短别名表；唯一权威版本在 `docs/17-cli-short-aliases.md`。
fn command_aliases(key: &str) -> &'static [(char, &'static str)] {
    match key {
        "run" => &[
            ('d', "--dir"),
            ('c', "--cluster"),
            ('s', "--shard"),
            ('v', "--vm"),
            ('k', "--skip-sign"),
            ('n', "--no-console"),
        ],
        "cmd" => &[
            ('d', "--dir"),
            ('c', "--cluster"),
            ('s', "--shard"),
            ('w', "--wait"),
            ('t', "--timeout"),
            ('r', "--strict"),
            ('j', "--json"),
        ],
        "steam install" | "steam update" => &[
            ('d', "--dir"),
            ('a', "--app"),
            ('b', "--branch"),
            ('v', "--validate"),
            ('s', "--steamcmd"),
            ('u', "--user"),
            ('y', "--yes"),
        ],
        "install" => &[
            ('d', "--dir"),
            ('f', "--from"),
            ('v', "--vm"),
            ('y', "--yes"),
        ],
        "uninstall" => &[('d', "--dir")],
        "status" => &[('d', "--dir"), ('j', "--json")],
        "doctor" => &[('d', "--dir"), ('s', "--steamcmd"), ('j', "--json")],
        "sign" => &[
            ('b', "--bin"),
            ('o', "--out"),
            ('c', "--clues"),
            ('j', "--ref-json"),
            ('s', "--ref-so"),
            ('t', "--strict"),
            ('r', "--report"),
        ],
        "verify" => &[('d', "--db"), ('b', "--bin")],
        "check" => &[('b', "--bin"), ('d', "--db")],
        "engine" => &[
            ('b', "--bin"),
            ('j', "--ref-json"),
            ('s', "--ref-so"),
            ('c', "--clues"),
            ('o', "--out"),
        ],
        "exports" => &[('b', "--bin")],
        "reset-sentinel" => &[('d', "--dir"), ('c', "--config")],
        "plan" => &[('d', "--db"), ('b', "--base")],
        "mod add" | "mod update" => &[
            ('d', "--dir"),
            ('c', "--cluster"),
            ('e', "--enable"),
            ('s', "--shard"),
            ('t', "--steamcmd"),
            ('j', "--json"),
            ('J', "--json-events"),
        ],
        "mod list" => &[('d', "--dir"), ('c', "--cluster"), ('j', "--json")],
        "mod remove" => &[
            ('d', "--dir"),
            ('p', "--purge-overrides"),
            ('s', "--shard"),
            ('j', "--json"),
        ],
        "mod search" => &[('l', "--local-only"), ('a', "--api-key"), ('j', "--json")],
        "mod check-updates" => &[('d', "--dir"), ('c', "--cluster"), ('j', "--json")],
        "dev new" => &[
            ('d', "--dir"),
            ('n', "--name"),
            ('t', "--template"),
            ('j', "--json"),
        ],
        "dev templates" => &[('d', "--dir"), ('j', "--json")],
        "dev add" => &[
            ('d', "--dir"),
            ('n', "--name"),
            ('j', "--json"),
        ],
        "dev mkdir" => &[('d', "--dir"), ('j', "--json")],
        "dev update" => &[('d', "--dir"), ('j', "--json")],
        "dev list" => &[('d', "--dir"), ('j', "--json")],
        "dev apply" => &[('d', "--dir"), ('c', "--cluster"), ('s', "--shard"), ('j', "--json")],
        _ => &[],
    }
}

fn dispatch(cli: Cli) -> Result<(), CliError> {
    match cli.cmd {
        Cmd::Mod { cmd } => match cmd {
            ModCmd::Add(args) => mod_cmd::run_add(mod_cmd::AddOptions {
                modid: args.modid,
                dir: args.dir,
                cluster: args.cluster,
                enable: args.enable,
                shard: args.shard,
                steamcmd: args.steamcmd,
                json: args.json,
                json_events: args.json_events,
                validate: false,
            }),
            ModCmd::Update(args) => mod_cmd::run_add(mod_cmd::AddOptions {
                modid: args.modid,
                dir: args.dir,
                cluster: args.cluster,
                enable: args.enable,
                shard: args.shard,
                steamcmd: args.steamcmd,
                json: args.json,
                json_events: args.json_events,
                validate: true,
            }),
            ModCmd::List(args) => mod_cmd::run_list(mod_cmd::ListOptions {
                dir: args.dir,
                cluster: args.cluster,
                json: args.json,
            }),
            ModCmd::Info(args) => mod_info::run_info(mod_info::InfoOptions {
                modid: args.modid,
                dir: args.dir,
                all: args.all,
                json: args.json,
                locale: args.locale,
                ref_so: args.ref_so,
            }),
            ModCmd::Remove(args) => mod_cmd::run_remove(mod_cmd::RemoveOptions {
                modid: args.modid,
                dir: args.dir,
                cluster: args.cluster,
                purge_overrides: args.purge_overrides,
                shard: args.shard,
                json: args.json,
            }),
            ModCmd::Search(args) => mod_cmd::run_search(mod_cmd::SearchOptions {
                keyword: args.keyword,
                dir: args.dir,
                local_only: args.local_only,
                api_key: args.api_key,
                json: args.json,
            }),
            ModCmd::CheckUpdates(args) => mod_updates::run(mod_updates::CheckUpdatesOptions {
                dir: args.dir,
                cluster: args.cluster,
                json: args.json,
            }),
        },
        Cmd::Dev { cmd } => match cmd {
            DevCmd::New(args) => dev::run_new(dev::NewOptions {
                folder: args.folder,
                dir: args.dir,
                template: args.template,
                prefab_name: args.prefab_name,
                widget_name: args.widget_name,
                char_name: args.char_name,
                name: args.name,
                description: args.description,
                author: args.author,
                version: args.version,
                server_only: args.server_only && !args.all_clients,
                no_git: args.no_git,
                git_name: args.git_name,
                git_email: args.git_email,
                json: args.json,
            }),
            DevCmd::Templates(args) => dev::run_templates(dev::TemplatesOptions {
                dir: args.dir,
                json: args.json,
            }),
            DevCmd::Add(args) => dev::run_add(dev::AddOptions {
                folder: args.folder,
                template: args.template,
                dir: args.dir,
                name: args.name,
                json: args.json,
            }),
            DevCmd::Mkdir(args) => dev::run_mkdir(dev::MkdirOptions {
                folder: args.folder,
                path: args.path,
                dir: args.dir,
                json: args.json,
            }),
            DevCmd::Update(args) => dev::run_update(dev::UpdateOptions {
                folder: args.folder,
                dir: args.dir,
                name: args.name,
                description: args.description,
                author: args.author,
                version: args.version,
                all_clients_require: if args.all_clients {
                    Some(true)
                } else if args.server_only {
                    Some(false)
                } else {
                    None
                },
                json: args.json,
            }),
            DevCmd::List(args) => dev::run_list(dev::ListOptions {
                dir: args.dir,
                json: args.json,
            }),
            DevCmd::Apply(args) => dev::run_apply(dev::ApplyOptions {
                folder: args.folder,
                dir: args.dir,
                cluster: args.cluster,
                shard: args.shard,
                json: args.json,
            }),
            DevCmd::Files(args) => dev::run_files(dev::FilesOptions {
                folder: args.folder,
                dir: args.dir,
                json: args.json,
            }),
            DevCmd::Read(args) => dev::run_read(dev::ReadOptions {
                folder: args.folder,
                path: args.path,
                dir: args.dir,
                json: args.json,
            }),
            DevCmd::Write(args) => dev::run_write(dev::WriteOptions {
                folder: args.folder,
                path: args.path,
                dir: args.dir,
                content_file: args.content_file,
                json: args.json,
            }),
        },
        Cmd::Run {
            dir,
            cluster,
            shard,
            vm,
            skip_sign,
            no_console,
            json_events,
            extra,
        } => run::run(run::RunOptions {
            dir,
            cluster,
            shard,
            vm,
            skip_sign,
            no_console,
            json_events,
            extra,
        }),
        Cmd::Console {
            command,
            text_file,
            dir,
            cluster,
            shard,
            wait,
            timeout,
            strict,
            marker,
            json,
        } => cmd::run(cmd::CmdOptions {
            dir,
            cluster,
            shard,
            wait,
            timeout,
            strict,
            marker,
            command,
            text_file,
            json,
        }),
        Cmd::Serve {
            dir,
            bind,
            lan,
            mcp,
            no_git,
            static_dir,
            saves_root,
            advertise_ip,
            history,
            tick_probe,
            tick_history,
            doctor_cache_s,
        } => serve::run(serve::ServeOptions {
            dir,
            bind,
            lan,
            mcp,
            git: !no_git,
            static_dir,
            saves_root,
            advertise_ip,
            history,
            tick_probe,
            tick_history,
            doctor_cache_s,
        }),
        Cmd::Steam { cmd } => {
            let (action, args) = match cmd {
                SteamCmd::Install(args) => (steam::SteamAction::Install, args),
                SteamCmd::Update(args) => (steam::SteamAction::Update, args),
            };
            steam::run(steam::SteamOptions {
                action,
                dir: args.dir,
                app: args.app,
                branch: args.branch,
                validate: args.validate,
                steamcmd: args.steamcmd,
                user: args.user,
                yes: args.yes,
            })
        }
        Cmd::Install {
            dir,
            from,
            vm,
            yes,
            tag,
            refresh,
        } => install::run_install(install::InstallOptions {
            dir,
            from,
            vm,
            yes,
            tag,
            refresh,
        })
        .map(|_| ()),
        Cmd::Update {
            check,
            jit,
            tag,
            dir,
            yes,
            force,
            json,
        } => update::run(update::UpdateOptions {
            check,
            jit,
            tag,
            dir,
            yes,
            force,
            json,
        }),
        Cmd::Uninstall { dir } => install::run_uninstall(&dir),
        Cmd::Status { dir, json } => status::run(status::StatusOptions { dir, json }),
        Cmd::Doctor {
            dir,
            steamcmd,
            json,
        } => doctor::run(doctor::DoctorOptions {
            dir,
            steamcmd,
            json,
        }),
        Cmd::Sign {
            bin,
            output,
            clues,
            ref_json,
            ref_so,
            strict,
            report,
        } => {
            let ref_json = resolve_ref(ref_json, "DSTJIT_REF_JSON", DEFAULT_REF_JSON);
            let ref_so = resolve_ref(ref_so, "DSTJIT_REF_SO", DEFAULT_REF_SO);
            // `--out` 已存在时，覆盖前先把旧签名库作为 baseline，合并时保留 engine 段落。
            let baseline_json = if output.is_file() {
                Some(std::fs::read_to_string(&output)?)
            } else {
                None
            };
            let analysis = dstjit_sig::engine::sign(
                &bin,
                &ref_json,
                &ref_so,
                &clues,
                dstjit_sig::engine::EngineOptions {
                    accept_size_equal_c2: !strict,
                },
            )?;
            let mut signature = serde_json::to_value(&analysis.signature)?;
            if let Some(obj) = signature.as_object_mut() {
                obj.entry("hotfixes")
                    .or_insert_with(|| serde_json::json!({}));
            }
            let json = serde_json::to_string_pretty(&signature)?;
            std::fs::write(&output, format!("{json}\n"))?;
            if let Some(report_path) = report {
                std::fs::write(&report_path, &analysis.report)?;
            }
            print!("{}", analysis.report);

            // 10c S1：在同一份签名库上定位并合并 io_hijack 三条签名。
            let db = dstjit_sig::SignatureDb::load_frozen(&output)?;
            let located = dstjit_sig::locate_io_hijack(&bin, &db)?;
            for item in &located {
                println!(
                    "{}: rva={:#x} pattern_offset=0 how=landmark{}",
                    item.name,
                    item.rva,
                    item.string_va
                        .map(|v| format!(" string_va={v:#x}"))
                        .unwrap_or_default()
                );
                println!("  依据: {}（置信度 {}）", item.evidence, item.confidence);
                println!("  pattern: {}", item.pattern);
            }
            dstjit_sig::merge_hotfixes_into_db(&output, &located)?;
            if let Some(baseline_json) = baseline_json.as_deref() {
                dstjit_sig::merge_engine_entries_from_baseline_json(&output, baseline_json)?;
                println!(
                    "signatures → {} (io_hijack hotfixes merged; engine entries preserved)",
                    output.display()
                );
            } else {
                println!(
                    "signatures → {} (io_hijack hotfixes merged)",
                    output.display()
                );
            }
            Ok(())
        }
        Cmd::Verify { db, bin } => {
            let report = dstjit_sig::verify_binary(&bin, &db)?;
            println!("{}", report.summary());
            if !report.ok() {
                return Err(CliError::new(
                    1,
                    format!("verify FAILED: {}", report.errors.join("; ")),
                ));
            }
            Ok(())
        }
        Cmd::Check { bin, db } => {
            let report = dstjit_sig::verify_binary(&bin, &db)?;
            println!("{}", report.summary());
            if !report.ok() {
                return Err(CliError::new(
                    1,
                    format!("check FAILED: {}", report.errors.join("; ")),
                ));
            }
            Ok(())
        }
        Cmd::Engine {
            bin,
            ref_json,
            ref_so,
            clues,
            out,
        } => {
            let report = dstjit_sig::engine::run(&bin, &ref_json, &ref_so, &clues)?;
            std::fs::write(&out, report.to_markdown())?;
            println!(
                "engine resolved={} failed={} L1={} L2={} L3={} → {}",
                report.resolved,
                report.failed,
                report.l1,
                report.l2,
                report.l3,
                out.display()
            );
            Ok(())
        }
        Cmd::Exports { bin } => {
            let info = dstjit_sig::elf::inspect_exports(&bin)?;
            let lua_exports: Vec<_> = info
                .exports
                .iter()
                .filter(|e| dstjit_vm_api_filter(&e.name))
                .collect();
            for e in &lua_exports {
                println!("{:#x}  {}", e.addr, e.name);
            }
            println!(
                "total_exports={} lua_exports={}",
                info.exports.len(),
                lua_exports.len()
            );
            println!("bind={}", info.bind);
            Ok(())
        }
        Cmd::ResetSentinel { dir, config } => {
            reset_sentinel(dir, config.as_deref()).map_err(CliError::from)
        }
        Cmd::Plan { db, base } => {
            let db = dstjit_sig::SignatureDb::load_frozen(&db)?;
            let base = parse_u64(&base)?;
            for (name, address) in dstjit_vm::plan_apis(&db, base)? {
                println!("{name} -> 0x{address:x}");
            }
            Ok(())
        }
    }
}

const DEFAULT_REF_JSON: &str =
    "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/ref-functions-gcc9.json";
const DEFAULT_REF_SO: &str =
    "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so";

fn resolve_ref(cli: Option<PathBuf>, env_key: &str, default: &str) -> PathBuf {
    cli.or_else(|| std::env::var_os(env_key).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(default))
}

fn parse_u64(text: &str) -> anyhow::Result<u64> {
    let trimmed = text.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        Ok(u64::from_str_radix(&hex.replace('_', ""), 16)?)
    } else {
        Ok(trimmed.parse()?)
    }
}

fn reset_sentinel(dir: Option<PathBuf>, config: Option<&Path>) -> anyhow::Result<()> {
    let sentinel_dir = dir
        .or_else(|| config_sentinel_dir(config))
        .unwrap_or_else(|| PathBuf::from("./unsafedata"));
    let sentinel_dir = if sentinel_dir.is_absolute() {
        sentinel_dir
    } else {
        std::env::current_dir()?.join(sentinel_dir)
    };
    let path = sentinel_dir.join("dstjit.alive");
    match std::fs::remove_file(&path) {
        Ok(()) => println!("reset-sentinel: removed {}", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("reset-sentinel: not found {}", path.display());
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

fn config_sentinel_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    let config = explicit
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("DSTJIT_CONFIG").map(PathBuf::from))
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            let path = exe.parent()?.join("dstjit.json");
            path.exists().then_some(path)
        })?;
    let text = std::fs::read_to_string(config).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("sentinel_dir")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
}

fn dstjit_vm_api_filter(name: &str) -> bool {
    name.starts_with("lua_") || name.starts_with("luaL_") || name.starts_with("luaopen_")
}

#[cfg(test)]
mod alias_tests {
    use super::*;

    fn norm(args: &[&str]) -> Vec<String> {
        normalize_argv(args.iter().map(OsString::from).collect())
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn run_aliases_match_long_options() {
        assert_eq!(
            norm(&["dstjit", "run", "-d", "/srv/dst", "-v", "jit", "-s", "all"]),
            vec![
                "dstjit", "run", "--dir", "/srv/dst", "--vm", "jit", "--shard", "all"
            ]
        );
        assert_eq!(
            norm(&["dstjit", "run", "-k", "-n", "--dir", "/x"]),
            vec![
                "dstjit",
                "run",
                "--skip-sign",
                "--no-console",
                "--dir",
                "/x"
            ]
        );
    }

    #[test]
    fn equals_form_preserves_value() {
        assert_eq!(
            norm(&["dstjit", "cmd", "-d=/tmp/x", "-t=500ms", "hi"]),
            vec!["dstjit", "cmd", "--dir=/tmp/x", "--timeout=500ms", "hi"]
        );
    }

    #[test]
    fn unknown_and_non_alias_tokens_are_unchanged() {
        for token in ["-z", "-1", "-0.5", "-", "-xyz", "--", "--dir"] {
            assert_eq!(
                norm(&["dstjit", "status", token]),
                vec!["dstjit", "status", token],
                "token={token}"
            );
        }
    }

    #[test]
    fn passthrough_after_double_dash() {
        assert_eq!(
            norm(&["dstjit", "run", "--skip-sign", "--", "-s", "foo", "-d=/tmp"]),
            vec!["dstjit", "run", "--skip-sign", "--", "-s", "foo", "-d=/tmp"]
        );
    }

    #[test]
    fn global_aliases_and_per_command_conflicts() {
        assert_eq!(norm(&["dstjit", "-v"]), vec!["dstjit", "--version"]);
        assert_eq!(norm(&["dstjit", "-V"]), vec!["dstjit", "--version"]);
        assert_eq!(norm(&["dstjit", "-h"]), vec!["dstjit", "--help"]);
        assert_eq!(
            norm(&["dstjit", "sign", "-v"]),
            vec!["dstjit", "sign", "--version"]
        );
        assert_eq!(
            norm(&["dstjit", "run", "-v", "puc"]),
            vec!["dstjit", "run", "--vm", "puc"]
        );
        assert_eq!(
            norm(&["dstjit", "install", "-v", "puc"]),
            vec!["dstjit", "install", "--vm", "puc"]
        );
        assert_eq!(
            norm(&["dstjit", "steam", "install", "-v"]),
            vec!["dstjit", "steam", "install", "--validate"]
        );
    }

    #[test]
    fn two_level_subcommands_use_their_own_table() {
        assert_eq!(
            norm(&["dstjit", "mod", "add", "-d", "/x", "-e", "-s", "Caves"]),
            vec![
                "dstjit", "mod", "add", "--dir", "/x", "--enable", "--shard", "Caves"
            ]
        );
        assert_eq!(
            norm(&["dstjit", "mod", "remove", "-p", "-s", "all"]),
            vec![
                "dstjit",
                "mod",
                "remove",
                "--purge-overrides",
                "--shard",
                "all"
            ]
        );
    }

    #[test]
    fn aliases_before_subcommand_are_not_guessed() {
        assert_eq!(
            norm(&["dstjit", "-d", "/x", "run"]),
            vec!["dstjit", "-d", "/x", "run"]
        );
    }
}
