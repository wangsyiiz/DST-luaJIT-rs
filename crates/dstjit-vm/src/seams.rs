//! VM 侧接缝契约（与 `replace_apis` v1 配套；这里只放 trait/句柄形状）。
//!
//! 与 `docs/08-seams.md` 的"签名→钩装""钩装→VM"两行对应。
//! 实现属于后续任务；这里的空实现一律返回 [`Error::Unsupported`]（`todo:` 前缀），
//! 不使用 `unimplemented!()` / `panic!()`。

use dstjit_common::Error;

/// "名字 → 运行期地址"的唯一提供方。
///
/// 不变量：
/// 1. anchor（`lua_newstate`）只装一次、跨 VM 切换保留；本表不得替换/删除 anchor 项。
/// 2. 装钩失败必须整体回滚到零钩子；本表只读，回滚由 [`HookInstaller`] 负责。
/// 3. 不做运行期热切换；表在启动时构建一次，运行期只读。
pub trait LuaApiTable {
    /// 解析名字；找不到返回 `None`，不得 panic。
    fn resolve(&self, name: &str) -> Option<usize>;
}

/// 不透明句柄。持有者只能把它原样交回 [`HookInstaller::revert`]。
///
/// 不变量：
/// 1. anchor（`lua_newstate`）只装一次、跨 VM 切换保留；句柄不得暴露给非安装方。
/// 2. 装钩失败必须整体回滚到零钩子；未成功安装的句柄不会被创建。
/// 3. 不做运行期热切换；句柄生命周期覆盖整个进程，不提供"切换到另一 VM"的入口。
///
/// 调用方**不得**解引用、解析或持久化本类型；`token` 只给 [`HookInstaller`] 实现者用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookHandle {
    token: u64,
}

impl HookHandle {
    /// 仅给 [`HookInstaller`] 实现者构造句柄。
    pub fn new(token: u64) -> Self {
        Self { token }
    }

    /// 仅给 [`HookInstaller`] 实现者解释句柄。
    pub fn token(&self) -> u64 {
        self.token
    }
}

/// 一次成功安装的结果：句柄 + 可直调原函数的 trampoline。
#[derive(Debug)]
pub struct HookInstall {
    pub handle: HookHandle,
    pub trampoline: usize,
}

/// "谁负责装/撤钩子"的唯一入口。
///
/// 不变量：
/// 1. anchor（`lua_newstate`）只装一次、跨 VM 切换保留；本 trait 的实现不得对 anchor 做
///    revert/reinstall 循环。
/// 2. 装钩失败必须整体回滚到零钩子：一次 `install` 失败后，调用方仍可通过已有句柄
///    `revert` 到"一个钩子都没有"。
/// 3. 不做运行期热切换；实现只在启动阶段安装，运行期不接受"换 VM 再重装"。
pub trait HookInstaller {
    /// 安装一个钩子；失败必须保证没有半装状态残留。
    fn install(&self, target: usize, replacement: usize) -> Result<HookInstall, Error>;

    /// 撤掉一个已安装的钩子；句柄按值消耗，防止重复撤销。
    fn revert(&self, h: HookHandle) -> Result<(), Error>;

    /// 目标若已安装，返回缓存的 trampoline（anchor 二次调用用）。
    fn installed_trampoline(&self, target: usize) -> Option<usize>;

    /// 按目标地址撤销（非 anchor 的"先 revert 再装"用）。
    fn revert_target(&self, target: usize) -> Result<(), Error>;
}

/// 空 API 表：实现 [`LuaApiTable`] 的最保守形态（任何名字都解析不到）。
///
/// 不变量：
/// 1. anchor（`lua_newstate`）只装一次、跨 VM 切换保留；空表不参与 anchor 管理。
/// 2. 装钩失败必须整体回滚到零钩子；空表本身不产生任何钩子。
/// 3. 不做运行期热切换；空表一旦创建即只读。
#[derive(Debug, Default, Clone, Copy)]
pub struct EmptyApiTable;

impl LuaApiTable for EmptyApiTable {
    fn resolve(&self, _name: &str) -> Option<usize> {
        None
    }
}

/// 尚未实现的安装器：所有方法都返回 `todo` / `None`，供宿主占位。
///
/// 不变量：
/// 1. anchor（`lua_newstate`）只装一次、跨 VM 切换保留；本类型拒绝一切安装。
/// 2. 装钩失败必须整体回滚到零钩子；本类型保证"从未装过"。
/// 3. 不做运行期热切换；本类型不提供切换入口。
#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedInstaller;

impl HookInstaller for UnsupportedInstaller {
    fn install(&self, _target: usize, _replacement: usize) -> Result<HookInstall, Error> {
        Err(Error::todo("HookInstaller::install"))
    }

    fn revert(&self, _h: HookHandle) -> Result<(), Error> {
        Err(Error::todo("HookInstaller::revert"))
    }

    fn installed_trampoline(&self, _target: usize) -> Option<usize> {
        None
    }

    fn revert_target(&self, _target: usize) -> Result<(), Error> {
        Err(Error::todo("HookInstaller::revert_target"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_table_resolves_nothing() {
        assert_eq!(EmptyApiTable.resolve("lua_newstate"), None);
    }

    #[test]
    fn unsupported_installer_is_todo_not_panic() {
        let inst = UnsupportedInstaller;
        assert!(matches!(
            inst.install(0x1000, 0x2000),
            Err(Error::Unsupported(msg)) if msg.starts_with("todo:")
        ));
    }
}
