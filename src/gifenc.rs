//! world の Z スライスをオフスクリーンに描画し、GIF にエンコードする。
//!
//! セルの色は固定の小さなパレット (≤26 色) なので、量子化せずにインデックスカラーで
//! 正確にエンコードできる。GIF のグローバルパレットを 1 枚用意し、各フレームは
//! パレット添字の配列として書き出す。

use crate::cell::Cell;
use crate::world::World;
use egui::Color32;
use std::borrow::Cow;
use std::collections::HashMap;

/// 枠線の色 (app の描画と合わせる)。
const GRID_COLOR: Color32 = Color32::from_rgb(60, 60, 60);

fn color_key(c: Color32) -> u32 {
    ((c.r() as u32) << 16) | ((c.g() as u32) << 8) | c.b() as u32
}

/// GIF 用のグローバルパレットと色→添字の対応。
pub struct Palette {
    /// `[r, g, b, ...]` 形式。
    pub bytes: Vec<u8>,
    index: HashMap<u32, u8>,
    /// 枠線色の添字。
    grid: u8,
}

fn add_color(bytes: &mut Vec<u8>, index: &mut HashMap<u32, u8>, c: Color32) -> u8 {
    let k = color_key(c);
    if let Some(&i) = index.get(&k) {
        return i;
    }
    let i = (bytes.len() / 3) as u8;
    bytes.extend_from_slice(&[c.r(), c.g(), c.b()]);
    index.insert(k, i);
    i
}

/// 全セル色 + 枠線色 + unknown(緑) からパレットを構築する。
pub fn build_palette() -> Palette {
    let mut bytes = Vec::new();
    let mut index = HashMap::new();
    for &cell in Cell::ALL.iter() {
        add_color(&mut bytes, &mut index, cell.color());
    }
    let grid = add_color(&mut bytes, &mut index, GRID_COLOR);
    add_color(&mut bytes, &mut index, Color32::from_rgb(0, 255, 0)); // unknown
    Palette { bytes, index, grid }
}

impl Palette {
    fn index_of(&self, c: Color32) -> u8 {
        *self.index.get(&color_key(c)).unwrap_or(&0)
    }
}

/// world 領域 `[x0..=x1, y0..=y1]` の Z=`z` スライスを `scale` 倍で 1 フレーム描く。
/// 返すのはパレット添字の配列 (幅 = (x1-x0+1)*scale, 高さ同様)。
pub fn render_frame(
    world: &World,
    pal: &Palette,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    z: i32,
    scale: usize,
    draw_grid: bool,
) -> Vec<u8> {
    let cw = (x1 - x0 + 1).max(0) as usize;
    let ch = (y1 - y0 + 1).max(0) as usize;
    let w = cw * scale;
    let h = ch * scale;
    let mut buf = vec![0u8; w * h];
    for cy in 0..ch {
        for cx in 0..cw {
            let cell = world.get([x0 + cx as i32, y0 + cy as i32, z]);
            let ci = pal.index_of(cell.color());
            for py in 0..scale {
                let row = (cy * scale + py) * w + cx * scale;
                for px in 0..scale {
                    buf[row + px] = if draw_grid && (px == 0 || py == 0) {
                        pal.grid
                    } else {
                        ci
                    };
                }
            }
        }
    }
    buf
}

/// インデックスフレーム列を GIF (無限ループ) にエンコードして返す。
/// `delay_cs` はフレーム間隔 (1/100 秒単位)。
pub fn encode_gif(
    width: u16,
    height: u16,
    pal: &Palette,
    frames: &[Vec<u8>],
    delay_cs: u16,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc =
            gif::Encoder::new(&mut out, width, height, &pal.bytes).map_err(|e| e.to_string())?;
        enc.set_repeat(gif::Repeat::Infinite)
            .map_err(|e| e.to_string())?;
        for f in frames {
            let frame = gif::Frame {
                width,
                height,
                buffer: Cow::Borrowed(f),
                delay: delay_cs,
                ..Default::default()
            };
            enc.write_frame(&frame).map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_indices_are_within_bounds() {
        let pal = build_palette();
        // すべてのセル色が登録され、添字がパレット内に収まる。
        let count = (pal.bytes.len() / 3) as u8;
        for &cell in Cell::ALL.iter() {
            assert!(pal.index_of(cell.color()) < count);
        }
    }

    #[test]
    fn render_dimensions_and_encode() {
        let mut w = World::new();
        w.set([0, 0, 0], Cell::VDD);
        w.set([1, 0, 0], Cell::WIRE_HIGH);
        let pal = build_palette();
        let scale = 4;
        let frame = render_frame(&w, &pal, 0, 0, 2, 1, 0, scale, true);
        assert_eq!(frame.len(), 3 * scale * 2 * scale); // 3x2 cells
        let bytes = encode_gif((3 * scale) as u16, (2 * scale) as u16, &pal, &[frame], 10).unwrap();
        // GIF89a シグネチャ。
        assert_eq!(&bytes[0..6], b"GIF89a");
    }
}
