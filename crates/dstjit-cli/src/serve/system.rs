//! `GET /api/system`：请求时读取系统内存总量与在线 CPU 数。

use serde_json::{Value, json};

use crate::serve::metrics;

pub fn value() -> Value {
    let root = metrics::proc_root();
    json!({
        "mem_total_kb": metrics::read_mem_total_kb(&root),
        "cpu_count": metrics::read_cpu_count(&root),
    })
}
