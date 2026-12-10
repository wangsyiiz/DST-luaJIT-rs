//! 离线工具：对目标专服二进制生成/校验签名库。
//!
//! 用法（规划）：
//!   dstjit sign --bin <dontstarve_dedicated_server_nullrenderer_x64> -o signatures_server.json
//!   dstjit verify --db signatures_server.json --bin <...>

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(name = "dstjit", version, about = "DST LuaJIT injector tooling (server only)")]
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
        #[arg(short, long, default_value = "signatures_server.json")]
        output: PathBuf,
    },
    /// 校验现有签名库能否全部解析
    Verify {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        bin: PathBuf,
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
        Cmd::Sign { bin, output } => {
            let exports = dstjit_sig::elf::list_exports(&bin)?;
            println!("{} 个导出 → {}", exports.len(), output.display());
            Ok(())
        }
        Cmd::Verify { db, bin } => {
            let db = dstjit_sig::SignatureDb::load(&db)?;
            println!(
                "db={} platform={} role={} build={} symbols={} → 校验 {}",
                db.module, db.platform, db.role, db.build_id, db.symbols.len(), bin.display()
            );
            Ok(())
        }
        Cmd::Exports { bin } => {
            let info = dstjit_sig::elf::inspect_exports(&bin)?;
            let lua_exports: Vec<_> =
                info.exports.iter().filter(|e| dstjit_vm_api_filter(&e.name)).collect();
            for e in &lua_exports {
                println!("{:#x}  {}", e.addr, e.name);
            }
            println!("total_exports={} lua_exports={}", info.exports.len(), lua_exports.len());
            println!("bind={}", info.bind);
            Ok(())
        }
    }
}

fn dstjit_vm_api_filter(name: &str) -> bool {
    name.starts_with("lua_") || name.starts_with("luaL_") || name.starts_with("luaopen_")
}
