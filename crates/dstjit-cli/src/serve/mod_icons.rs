//! 模组图标：发现 `<install>/mods/<id>/` 里的现成 PNG，或把 KTEX/DXT5 转成 PNG 并缓存
//! 到 `serve.sqlite3` 的 `mod_icons` 表（不再写 modicons 目录文件）。
//!
//! KTEX = `KTEX` 魔数 + 128 字节头 + DXT5(BC3) mip 链；宽度/高度在头偏移 8/10
//! （u16 LE）。与 `tools/gen-item-catalog.py` 的 DDS 拼头做法一致，只是这里用 Rust
//! 直接解 BC3，不依赖系统 PIL。

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::mod_cmd;
use crate::serve::db;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;

/// 直接可用的 PNG 文件名，按优先级排列。
const PNG_NAMES: [&str; 3] = ["preview.png", "modicon.png", "icon.png"];
const TEX_NAME: &str = "modicon.tex";
const KTEX_MAGIC: &[u8; 4] = b"KTEX";
const KTEX_HEADER: usize = 128;
const MAX_ICON_DIM: u32 = 8192;

/// `GET /api/mods/{id}/icon` 的响应体。
pub fn icon_bytes(state: &AppState, raw_id: &str) -> Result<Vec<u8>, ApiError> {
    let id = mod_cmd::parse_modid(raw_id).map_err(|_| ApiError::bad_request("非法 mod id"))?;
    let mod_dir = state.dir.join("mods").join(&id);

    for name in PNG_NAMES {
        let path = mod_dir.join(name);
        if path.is_file() {
            return fs::read(&path)
                .map_err(|e| ApiError::internal(format!("读取 {} 失败: {e}", path.display())));
        }
    }

    let tex = mod_dir.join(TEX_NAME);
    if !tex.is_file() {
        return Err(ApiError::not_found("模组没有图标"));
    }
    let (mtime_ns, source_size) = tex_source_meta(&tex)?;
    if let Some(bytes) = load_db_cache(state, &id, mtime_ns, source_size)? {
        return Ok(bytes);
    }
    let converted = convert_tex_file(&tex)?;
    store_db_cache(state, &id, &converted, mtime_ns, source_size)?;
    Ok(converted)
}

fn tex_source_meta(tex: &Path) -> Result<(i64, i64), ApiError> {
    let meta = fs::metadata(tex)
        .map_err(|e| ApiError::internal(format!("读取 {} 元数据失败: {e}", tex.display())))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as i64)
        .unwrap_or(0);
    Ok((mtime, meta.len() as i64))
}

fn load_db_cache(
    state: &AppState,
    id: &str,
    mtime_ns: i64,
    source_size: i64,
) -> Result<Option<Vec<u8>>, ApiError> {
    let conn = db::connect(&state.dir)?;
    let row = conn
        .query_row(
            "SELECT png, source_mtime, source_size FROM mod_icons WHERE id = ?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .ok();
    Ok(match row {
        Some((png, cached_mtime, cached_size))
            if !png.is_empty() && cached_mtime == mtime_ns && cached_size == source_size =>
        {
            Some(png)
        }
        _ => None,
    })
}

fn store_db_cache(
    state: &AppState,
    id: &str,
    png: &[u8],
    mtime_ns: i64,
    source_size: i64,
) -> Result<(), ApiError> {
    let conn = db::connect(&state.dir)?;
    conn.execute(
        "INSERT INTO mod_icons(id, png, source_mtime, source_size, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET
           png = excluded.png,
           source_mtime = excluded.source_mtime,
           source_size = excluded.source_size,
           updated_at = excluded.updated_at",
        rusqlite::params![id, png, mtime_ns, source_size, db::now_ms()],
    )
    .map_err(db::sqlite_err)?;
    Ok(())
}

fn convert_tex_file(path: &Path) -> Result<Vec<u8>, ApiError> {
    let bytes = fs::read(path)
        .map_err(|e| ApiError::internal(format!("读取 {} 失败: {e}", path.display())))?;
    convert_ktex(&bytes).map_err(|err| ApiError::not_found(format!("KTEX 转换失败: {err}")))
}

/// KTEX → RGBA → PNG（只解 mip0）。
fn convert_ktex(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < KTEX_HEADER || &bytes[..4] != KTEX_MAGIC {
        return Err("不是 KTEX 文件或头不完整".into());
    }
    let width = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    let height = u16::from_le_bytes([bytes[10], bytes[11]]) as u32;
    if width == 0 || height == 0 || width > MAX_ICON_DIM || height > MAX_ICON_DIM {
        return Err(format!("尺寸非法: {width}×{height}"));
    }
    let rgba = decode_bc3(width, height, &bytes[KTEX_HEADER..])?;
    encode_png(width, height, &rgba)
}

fn decode_bc3(width: u32, height: u32, data: &[u8]) -> Result<Vec<u8>, String> {
    let blocks_x = width.div_ceil(4) as usize;
    let blocks_y = height.div_ceil(4) as usize;
    let block_count = blocks_x
        .checked_mul(blocks_y)
        .ok_or_else(|| "尺寸过大".to_string())?;
    let mut out = vec![0u8; width as usize * height as usize * 4];

    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let offset = (by * blocks_x + bx) * 16;
            let mut block = [0u8; 16];
            if offset < data.len() {
                let end = (offset + 16).min(data.len());
                block[..end - offset].copy_from_slice(&data[offset..end]);
            }
            decode_block(&block, bx, by, width, height, &mut out);
        }
    }
    if block_count == 0 {
        return Err("没有可解码的块".into());
    }
    Ok(out)
}

fn decode_block(block: &[u8; 16], bx: usize, by: usize, width: u32, height: u32, out: &mut [u8]) {
    let a0 = block[0];
    let a1 = block[1];
    let mut alpha = [0u8; 8];
    alpha[0] = a0;
    alpha[1] = a1;
    if a0 > a1 {
        for i in 0..6 {
            alpha[2 + i] = (((6 - i) as u32 * a0 as u32 + (i + 1) as u32 * a1 as u32) / 7) as u8;
        }
    } else {
        for i in 0..4 {
            alpha[2 + i] = (((4 - i) as u32 * a0 as u32 + (i + 1) as u32 * a1 as u32) / 5) as u8;
        }
        alpha[6] = 0;
        alpha[7] = 255;
    }
    let mut alpha_bits = 0u64;
    for (i, byte) in block[2..8].iter().enumerate() {
        alpha_bits |= (*byte as u64) << (i * 8);
    }

    let c0 = u16::from_le_bytes([block[8], block[9]]);
    let c1 = u16::from_le_bytes([block[10], block[11]]);
    let p0 = rgb565(c0);
    let p1 = rgb565(c1);
    let mut colors = [[0u8; 3]; 4];
    colors[0] = p0;
    colors[1] = p1;
    if c0 > c1 {
        colors[2] = mix(p0, p1, 2, 1, 3);
        colors[3] = mix(p0, p1, 1, 2, 3);
    } else {
        colors[2] = mix(p0, p1, 1, 1, 2);
        colors[3] = [0, 0, 0];
    }
    let color_bits = u32::from_le_bytes([block[12], block[13], block[14], block[15]]) as u64;

    for py in 0..4usize {
        for px in 0..4usize {
            let x = bx * 4 + px;
            let y = by * 4 + py;
            if x >= width as usize || y >= height as usize {
                continue;
            }
            let pixel = py * 4 + px;
            let alpha_index = ((alpha_bits >> (pixel * 3)) & 0x7) as usize;
            let color_index = ((color_bits >> (pixel * 2)) & 0x3) as usize;
            let target = (y * width as usize + x) * 4;
            out[target] = colors[color_index][0];
            out[target + 1] = colors[color_index][1];
            out[target + 2] = colors[color_index][2];
            out[target + 3] = alpha[alpha_index];
        }
    }
}

fn rgb565(value: u16) -> [u8; 3] {
    let r = ((value >> 11) & 0x1f) as u32;
    let g = ((value >> 5) & 0x3f) as u32;
    let b = (value & 0x1f) as u32;
    [
        ((r * 255 + 15) / 31) as u8,
        ((g * 255 + 31) / 63) as u8,
        ((b * 255 + 15) / 31) as u8,
    ]
}

fn mix(a: [u8; 3], b: [u8; 3], wa: u32, wb: u32, div: u32) -> [u8; 3] {
    [
        ((wa * a[0] as u32 + wb * b[0] as u32) / div) as u8,
        ((wa * a[1] as u32 + wb * b[1] as u32) / div) as u8,
        ((wa * a[2] as u32 + wb * b[2] as u32) / div) as u8,
    ]
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG 头写入失败: {e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("PNG 数据写入失败: {e}"))?;
        writer.finish().map_err(|e| format!("PNG 收尾失败: {e}"))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn four_by_four_tex() -> Vec<u8> {
        let mut tex = vec![0u8; KTEX_HEADER];
        tex[..4].copy_from_slice(KTEX_MAGIC);
        tex[8..10].copy_from_slice(&4u16.to_le_bytes());
        tex[10..12].copy_from_slice(&4u16.to_le_bytes());
        let mut block = [0u8; 16];
        block[0] = 0xff;
        block[1] = 0xff;
        block[8..10].copy_from_slice(&0xf800u16.to_le_bytes());
        block[10..12].copy_from_slice(&0u16.to_le_bytes());
        tex.extend_from_slice(&block);
        tex
    }

    #[test]
    fn decodes_solid_red_dxt5() {
        let png = convert_ktex(&four_by_four_tex()).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(frame.width, 4);
        assert_eq!(frame.height, 4);
        assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn rejects_bad_magic() {
        assert!(convert_ktex(b"nope").is_err());
    }
}
