//! 控制台插件入口（v1 只留接口，注册表默认为空）。
//!
//! 未来插件如何挂进来：实现 [`ConsolePlugin`]，在 `serve` 启动前调用
//! [`register_plugin`] 注册即可；`register` 收到的 [`Router`] 已带
//! `AppState`，插件用 `std::mem::take(r)` 取走 router、加完路由再放回：
//!
//! ```ignore
//! struct MyPlugin;
//! impl ConsolePlugin for MyPlugin {
//!     fn name(&self) -> &str { "my-plugin" }
//!     fn register(&self, r: &mut Router) {
//!         *r = std::mem::take(r).route("/api/plugins/my/ping", get(|| async { "pong" }));
//!     }
//! }
//! register_plugin(Box::new(MyPlugin));
//! ```

use std::sync::Mutex;

use crate::serve::state::Router;

/// 控制台插件：名字用于 `GET /api/plugins`，`register` 负责挂路由。
///
/// 插件新增路由必须放在 `/api/plugins/<name>/...` 下；未注册的插件路径由
/// 路由的 fallback 返回 404。
pub trait ConsolePlugin: Send + Sync {
    fn name(&self) -> &str;
    fn register(&self, r: &mut Router);
}

static REGISTRY: Mutex<Vec<Box<dyn ConsolePlugin>>> = Mutex::new(Vec::new());

/// 注册一个插件（v1 无任何插件调用它）。
#[allow(dead_code)] // v1 只留入口，测试会调用。
pub fn register_plugin(plugin: Box<dyn ConsolePlugin>) {
    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry.push(plugin);
}

/// 把已注册插件的路由挂到 router 上。
pub(crate) fn apply(router: &mut Router) {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    for plugin in registry.iter() {
        plugin.register(router);
    }
}

/// 已注册插件名（`GET /api/plugins` 返回）。
pub(crate) fn names() -> Vec<String> {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry
        .iter()
        .map(|plugin| plugin.name().to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;

    struct Dummy;

    impl ConsolePlugin for Dummy {
        fn name(&self) -> &str {
            "dummy"
        }

        fn register(&self, r: &mut Router) {
            *r = std::mem::take(r).route("/api/plugins/dummy/ping", get(|| async { "pong" }));
        }
    }

    #[test]
    fn registry_keeps_registered_plugin_names() {
        register_plugin(Box::new(Dummy));
        assert!(names().iter().any(|name| name == "dummy"));
    }
}
