//! 离线工具：对目标专服二进制生成/校验签名库。
//!
//! 用法（规划）：
//!   dstjit sign --bin <dontstarve_dedicated_server_nullrenderer_x64> -o signatures_server.json
//!   dstjit verify --db signatures_server.json --bin <...>

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "dstjit",
    version,
    about = "DST LuaJIT injector tooling (server only)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// 扫描目标二进制，产出签名库 JSON
    Sign {
        #[arg(long)]
        bin: PathBuf,
        #[arg(
            short,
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

fn main() -> anyhow::Result<()> {
    env_logger::init();
    let cli = Cli::parse();
    match cli.cmd {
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
            println!(
                "signatures → {} (io_hijack hotfixes merged)",
                output.display()
            );
            Ok(())
        }
        Cmd::Verify { db, bin } => {
            let report = dstjit_sig::verify_binary(&bin, &db)?;
            println!("{}", report.summary());
            if !report.ok() {
                anyhow::bail!("verify FAILED: {}", report.errors.join("; "));
            }
            Ok(())
        }
        Cmd::Check { bin, db } => {
            let report = dstjit_sig::verify_binary(&bin, &db)?;
            println!("{}", report.summary());
            if !report.ok() {
                anyhow::bail!("check FAILED: {}", report.errors.join("; "));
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
        Cmd::ResetSentinel { dir, config } => reset_sentinel(dir, config.as_deref()),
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
