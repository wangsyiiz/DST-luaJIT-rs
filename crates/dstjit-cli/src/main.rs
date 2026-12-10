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
            report,
        } => {
            let analysis = if clues.exists() {
                let clues = dstjit_sig::clues::CluesFile::load(&clues)?;
                dstjit_sig::discover::sign_with_clues(&bin, &clues)?
            } else {
                eprintln!("clues 文件 {} 不存在，回退到结构性发现", clues.display());
                dstjit_sig::discover::sign(&bin)?
            };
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

fn dstjit_vm_api_filter(name: &str) -> bool {
    name.starts_with("lua_") || name.starts_with("luaL_") || name.starts_with("luaopen_")
}
