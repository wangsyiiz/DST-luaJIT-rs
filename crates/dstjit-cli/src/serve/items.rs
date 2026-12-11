//! 物品目录 API：直接读 `artifacts/items_catalog.json`。

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::serve::error::ApiError;

pub fn value() -> Result<Value, ApiError> {
    let path = catalog_path();
    let text = std::fs::read_to_string(&path).map_err(|err| {
        ApiError::internal(format!(
            "items catalog missing or unreadable: {} ({err})",
            path.display()
        ))
    })?;
    let value: Value = serde_json::from_str(&text).map_err(|err| {
        ApiError::internal(format!("invalid items catalog {}: {err}", path.display()))
    })?;
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            ApiError::internal(format!(
                "items catalog has no items array: {}",
                path.display()
            ))
        })?;
    Ok(json!({ "count": items.len(), "items": items }))
}

fn catalog_path() -> PathBuf {
    if let Some(path) = std::env::var_os("DSTJIT_ITEMS_CATALOG") {
        return PathBuf::from(path);
    }
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let preferred = repo.join("artifacts/items_catalog.json");
    if preferred.is_file() {
        return preferred;
    }
    PathBuf::from("artifacts/items_catalog.json")
}
