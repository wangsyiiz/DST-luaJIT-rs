//! 离线工具：对目标专服二进制生成/校验签名库。
//!
//! 用法（规划）：
//!   dstjit sign --bin <dontstarve_dedicated_server_nullrenderer_x64> -o signatures_server.json
//!   dstjit verify --db signatures_server.json --bin <...>

use std::path::PathBuf;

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
        /// C2 专用 size-equal（target FDE size == source size 时接受比例越界）
        #[arg(long)]
        size_equal: bool,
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
    /// 只按 JSON pattern 复核二进制（供注入器启动时调用）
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
            size_equal,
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
                    accept_size_equal_c2: size_equal,
                },
            )?;
            let json = serde_json::to_string_pretty(&analysis.signature)?;
            std::fs::write(&output, format!("{json}\n"))?;
            if let Some(report_path) = report {
                std::fs::write(&report_path, &analysis.report)?;
            }
            print!("{}", analysis.report);
            println!("signatures → {}", output.display());
            Ok(())
        }
        Cmd::Verify { db, bin } => {
            let text = std::fs::read_to_string(&db)?;
            let expected: dstjit_sig::SignatureV2 = serde_json::from_str(&text)?;
            let analysis = dstjit_sig::discover::verify(&bin, &expected)?;
            println!(
                "verify OK: build_id={} anchor={} symbols={} → {}",
                analysis.signature.build_id,
                analysis.signature.anchor.name,
                analysis.signature.symbols.len(),
                bin.display()
            );
            Ok(())
        }
        Cmd::Check { bin, db } => {
            let text = std::fs::read_to_string(&db)?;
            let expected: dstjit_sig::SignatureV2 = serde_json::from_str(&text)?;
            let analysis = dstjit_sig::discover::verify(&bin, &expected)?;
            print!("{}", analysis.report);
            println!("check OK: symbols={}", analysis.signature.symbols.len());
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

fn dstjit_vm_api_filter(name: &str) -> bool {
    name.starts_with("lua_") || name.starts_with("luaL_") || name.starts_with("luaopen_")
}
