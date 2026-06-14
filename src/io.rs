//! world データのセーブ・ロード用フォーマット。
//!
//! 外部ツールでの生成を容易にするため、汎用的な JSON とする。各非 Space セルを
//! `[x, y, z, raw]` の 4 要素配列で持つフラットなリスト形式。`raw` はセルの 8bit 値。

use crate::cell::Cell;
use crate::world::World;
use serde::{Deserialize, Serialize};

/// セーブファイルの内容。
#[derive(Serialize, Deserialize)]
pub struct SaveData {
    pub version: u32,
    /// 各非 Space セル: `[x, y, z, raw]`。
    pub cells: Vec<[i32; 4]>,
    /// ノードベースの配線。旧ファイル (routes 無し) との互換のため default 付き。
    #[serde(default)]
    pub routes: Vec<RouteData>,
}

/// 配線 1 本のシリアライズ表現。footprint は nodes から再計算できるので保存しない。
#[derive(Serialize, Deserialize)]
pub struct RouteData {
    pub nodes: Vec<[i32; 3]>,
    #[serde(default = "default_bits")]
    pub bits: u32,
}

fn default_bits() -> u32 {
    1
}

impl SaveData {
    pub fn from_world(world: &World) -> Self {
        let mut cells = Vec::with_capacity(world.occupied_count());
        world.for_each_occupied(|p, c| cells.push([p[0], p[1], p[2], c.raw() as i32]));
        cells.sort_unstable(); // 出力を決定的にする。
        Self {
            version: 1,
            cells,
            routes: Vec::new(),
        }
    }

    /// 配線情報を付与する (ビルダ)。
    pub fn with_routes(mut self, routes: Vec<RouteData>) -> Self {
        self.routes = routes;
        self
    }

    /// セルから World を組み立てる。
    pub fn to_world(&self) -> World {
        let mut world = World::new();
        for &[x, y, z, raw] in &self.cells {
            world.set([x, y, z], Cell(raw as u8));
        }
        world
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

/// スタンプ (小片) ライブラリ。世界データとは別フォーマット。
///
/// world ファイルは必須キー `cells`、ライブラリは必須キー `stamps` を持つため、
/// 読み込み時にどちらかを判別できる (一方は他方の必須フィールドを欠く)。
#[derive(Serialize, Deserialize)]
pub struct StampLibrary {
    pub version: u32,
    pub stamps: Vec<StampEntry>,
}

/// ライブラリ内の 1 スタンプ。`cells` は `[dx, dy, raw]` (左上を原点とした相対座標)。
#[derive(Serialize, Deserialize)]
pub struct StampEntry {
    pub name: String,
    pub cells: Vec<[i32; 3]>,
}

impl StampLibrary {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

/// コピー/カットでシステムクリップボードへ書く小片。`[dx, dy, raw]` (左上原点)。
/// egui は Cmd/Ctrl+V を「システムクリップボードに非空テキストがある時だけ」
/// `Event::Paste` にするため、内部クリップボードをテキスト化して経由させる。
#[derive(Serialize, Deserialize)]
pub struct ClipData {
    pub clip: Vec<[i32; 3]>,
}

impl ClipData {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_through_json() {
        let mut w = World::new();
        w.set([0, 0, 0], Cell::VDD);
        w.set([1, 0, 0], Cell::WIRE_HIGH);
        w.set([-3, 7, 2], Cell::NMOS_INV_LOW);

        let json = SaveData::from_world(&w).to_json();
        let restored = SaveData::from_json(&json).unwrap().to_world();

        assert_eq!(restored.get([0, 0, 0]), Cell::VDD);
        assert_eq!(restored.get([1, 0, 0]), Cell::WIRE_HIGH);
        assert_eq!(restored.get([-3, 7, 2]), Cell::NMOS_INV_LOW);
        assert_eq!(restored.occupied_count(), 3);
    }

    #[test]
    fn output_is_deterministic() {
        let mut w = World::new();
        w.set([5, 0, 0], Cell::WIRE_LOW);
        w.set([0, 0, 0], Cell::WIRE_HIGH);
        let a = SaveData::from_world(&w).to_json();
        let b = SaveData::from_world(&w).to_json();
        assert_eq!(a, b);
    }

    #[test]
    fn world_and_library_formats_are_distinguishable() {
        let mut w = World::new();
        w.set([0, 0, 0], Cell::VDD);
        let world_json = SaveData::from_world(&w).to_json();

        let lib = StampLibrary {
            version: 1,
            stamps: vec![StampEntry {
                name: "inv".to_string(),
                cells: vec![[0, 0, Cell::WIRE_LOW.raw() as i32]],
            }],
        };
        let lib_json = lib.to_json();

        // world は library として読めない (stamps が無い)、逆も同様 (cells が無い)。
        assert!(StampLibrary::from_json(&world_json).is_err());
        assert!(SaveData::from_json(&lib_json).is_err());
        // 自分のフォーマットとしては読める。
        assert!(SaveData::from_json(&world_json).is_ok());
        assert!(StampLibrary::from_json(&lib_json).is_ok());
    }
}
