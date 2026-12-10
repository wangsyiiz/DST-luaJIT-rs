//! Host 侧接缝契约（只为未来插件留位，不含插件系统实现）。
//!
//! 与 `docs/08-seams.md` 的"host→VM"一行对应。这里只定义类型与不变量，
//! 具体加载顺序/服务表仍由 `plugin` 模块的静态骨架承担。

/// 插件阶段。当前只有两个占位值，名字与 `feat/exports` 之后的插件计划对齐。
///
/// 不变量：
/// 1. anchor（`lua_newstate`）只装一次、跨 VM 切换保留；本阶段枚举不得用于表达"重装 anchor"。
/// 2. 装钩失败必须整体回滚到零钩子；阶段推进不得吞掉失败或跳过回滚。
/// 3. 不做运行期热切换；阶段只在启动流程中单向推进，不提供回退到前一阶段的入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// 早期原生插件：VM 已就位、mod 尚未加载。
    EarlyNative,
    /// 之后的 Lua 面插件阶段（需要 mod 环境）。
    Late,
}

/// 最小插件描述：只承诺"名字 + 阶段"。
///
/// 不变量：
/// 1. anchor（`lua_newstate`）只装一次、跨 VM 切换保留；任何插件都不得把 anchor 当作
///    可重装资源。
/// 2. 装钩失败必须整体回滚到零钩子；插件初始化失败时宿主回到"零插件、零钩子"状态。
/// 3. 不做运行期热切换；`phase` 在注册后不变，运行期不重排。
pub trait PluginDesc {
    /// 稳定 id（例如 `core.vm`）。
    fn name(&self) -> &str;

    /// 注册时确定的阶段。
    fn phase(&self) -> Phase;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl PluginDesc for Fake {
        fn name(&self) -> &str {
            "core.vm"
        }

        fn phase(&self) -> Phase {
            Phase::EarlyNative
        }
    }

    #[test]
    fn plugin_desc_surface() {
        let p = Fake;
        assert_eq!(p.name(), "core.vm");
        assert_eq!(p.phase(), Phase::EarlyNative);
        assert_ne!(Phase::EarlyNative, Phase::Late);
    }
}
