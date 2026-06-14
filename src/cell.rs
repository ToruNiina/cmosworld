//! セルの 8bit エンコードとデコード。
//!
//! ビット構成は `I_MMM_SSSS`:
//! - bit7   `I`    : inv フラグ (mos の極性反転)
//! - bit4-6 `MMM`  : 材質 (one-hot: 000=電源系, 001=wire, 010=nmos, 100=pmos)
//! - bit0-3 `SSSS` : 電圧状態 (one-hot: 0000=なし, 0001=term, 0010=low, 0100=front, 1000=high)
//!
//! 材質 000 (電源系) は状態ビットを再利用して Space / Vss / insulator_low / Vdd /
//! insulator_high を表す。これにより「Vdd は常に front」「Vss は常に term」が
//! エンコードレベルで一貫する。

use egui::Color32;

/// 1 セルの状態を表す 8bit 値。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Cell(pub u8);

// ---- ビットマスク ----
const INV_BIT: u8 = 0b1_000_0000;
const MATERIAL_MASK: u8 = 0b0_111_0000;
const STATE_MASK: u8 = 0b0_000_1111;

// ---- 材質ビット (bit4-6 を 4bit シフト後の値) ----
const MAT_POWER: u8 = 0b000;
const MAT_WIRE: u8 = 0b001;
const MAT_NMOS: u8 = 0b010;
const MAT_PMOS: u8 = 0b100;

// ---- 状態ビット (bit0-3) ----
const ST_NONE: u8 = 0b0000;
const ST_TERM: u8 = 0b0001;
const ST_LOW: u8 = 0b0010;
const ST_FRONT: u8 = 0b0100;
const ST_HIGH: u8 = 0b1000;

/// 材質 (mos の inv は含まない)。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Material {
    /// 電源系: Space / Vss / Vdd / insulator。
    Power,
    Wire,
    Nmos,
    Pmos,
}

/// 電圧状態。電源系セルでは Term=Vss, Front=Vdd, Low=insulator_low, High=insulator_high,
/// None=Space を兼ねる。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VState {
    None,
    Term,
    Low,
    Front,
    High,
}

impl Cell {
    // ---- 名前付き定数 (CLAUDE.md の表に一致) ----
    pub const SPACE: Cell = Cell(0b0_000_0000);
    pub const VSS: Cell = Cell(0b0_000_0001);
    pub const VDD: Cell = Cell(0b0_000_0100);
    pub const INSULATOR_LOW: Cell = Cell(0b0_000_0010);
    pub const INSULATOR_HIGH: Cell = Cell(0b0_000_1000);

    pub const WIRE_TERM: Cell = Cell(0b0_001_0001);
    pub const WIRE_LOW: Cell = Cell(0b0_001_0010);
    pub const WIRE_FRONT: Cell = Cell(0b0_001_0100);
    pub const WIRE_HIGH: Cell = Cell(0b0_001_1000);

    pub const NMOS_TERM: Cell = Cell(0b0_010_0001);
    pub const NMOS_LOW: Cell = Cell(0b0_010_0010);
    pub const NMOS_FRONT: Cell = Cell(0b0_010_0100);
    pub const NMOS_HIGH: Cell = Cell(0b0_010_1000);

    pub const NMOS_INV_TERM: Cell = Cell(0b1_010_0001);
    pub const NMOS_INV_LOW: Cell = Cell(0b1_010_0010);
    pub const NMOS_INV_FRONT: Cell = Cell(0b1_010_0100);
    pub const NMOS_INV_HIGH: Cell = Cell(0b1_010_1000);

    pub const PMOS_TERM: Cell = Cell(0b0_100_0001);
    pub const PMOS_LOW: Cell = Cell(0b0_100_0010);
    pub const PMOS_FRONT: Cell = Cell(0b0_100_0100);
    pub const PMOS_HIGH: Cell = Cell(0b0_100_1000);

    pub const PMOS_INV_TERM: Cell = Cell(0b1_100_0001);
    pub const PMOS_INV_LOW: Cell = Cell(0b1_100_0010);
    pub const PMOS_INV_FRONT: Cell = Cell(0b1_100_0100);
    pub const PMOS_INV_HIGH: Cell = Cell(0b1_100_1000);

    /// エラー用 (本来は使用されない)。
    pub const UNKNOWN: Cell = Cell(0b1_111_1111);

    /// 生の 8bit 値。
    #[inline]
    pub const fn raw(self) -> u8 {
        self.0
    }

    /// inv フラグが立っているか。
    #[inline]
    pub const fn is_inv(self) -> bool {
        self.0 & INV_BIT != 0
    }

    /// 材質ビット (4bit シフト後)。
    #[inline]
    const fn material_bits(self) -> u8 {
        (self.0 & MATERIAL_MASK) >> 4
    }

    /// 状態ビット。
    #[inline]
    const fn state_bits(self) -> u8 {
        self.0 & STATE_MASK
    }

    /// 材質をデコード。未知ビットパターンなら `None`。
    pub const fn material(self) -> Option<Material> {
        match self.material_bits() {
            MAT_POWER => Some(Material::Power),
            MAT_WIRE => Some(Material::Wire),
            MAT_NMOS => Some(Material::Nmos),
            MAT_PMOS => Some(Material::Pmos),
            _ => None,
        }
    }

    /// 電圧状態をデコード。未知ビットパターンなら `None`。
    pub const fn state(self) -> Option<VState> {
        match self.state_bits() {
            ST_NONE => Some(VState::None),
            ST_TERM => Some(VState::Term),
            ST_LOW => Some(VState::Low),
            ST_FRONT => Some(VState::Front),
            ST_HIGH => Some(VState::High),
            _ => None,
        }
    }

    /// 材質・inv を保ったまま電圧状態だけ差し替える。
    /// シミュレータが次状態を作る際に用いる。
    #[inline]
    pub const fn with_state(self, state: VState) -> Cell {
        let s = match state {
            VState::None => ST_NONE,
            VState::Term => ST_TERM,
            VState::Low => ST_LOW,
            VState::Front => ST_FRONT,
            VState::High => ST_HIGH,
        };
        Cell((self.0 & !STATE_MASK) | s)
    }

    /// inv フラグを設定/解除する (材質・状態は保つ)。
    #[inline]
    pub const fn with_inv(self, inv: bool) -> Cell {
        if inv {
            Cell(self.0 | INV_BIT)
        } else {
            Cell(self.0 & !INV_BIT)
        }
    }

    /// 既知の有効なセルか (材質・状態がともにデコード可能)。
    pub const fn is_valid(self) -> bool {
        self.material().is_some() && self.state().is_some()
    }

    // ---- 判別ヘルパ ----
    #[inline]
    pub fn is_space(self) -> bool {
        self == Cell::SPACE
    }
    #[inline]
    pub fn is_wire(self) -> bool {
        self.material() == Some(Material::Wire)
    }
    #[inline]
    pub fn is_nmos(self) -> bool {
        self.material() == Some(Material::Nmos)
    }
    #[inline]
    pub fn is_pmos(self) -> bool {
        self.material() == Some(Material::Pmos)
    }
    #[inline]
    pub fn is_mos(self) -> bool {
        matches!(self.material(), Some(Material::Nmos | Material::Pmos))
    }
    /// insulator (電源系で low / high のもの)。
    #[inline]
    pub fn is_insulator(self) -> bool {
        self == Cell::INSULATOR_LOW || self == Cell::INSULATOR_HIGH
    }
    #[inline]
    pub fn is_vdd(self) -> bool {
        self == Cell::VDD
    }
    #[inline]
    pub fn is_vss(self) -> bool {
        self == Cell::VSS
    }

    /// 既定の表示色 (CLAUDE.md の配色)。
    pub fn color(self) -> Color32 {
        // 明度 4 段階 (term < low < front < high)。
        const VD: u8 = 64; // very dark
        const D: u8 = 128; // dark
        const B: u8 = 210; // bright
        const VB: u8 = 255; // very bright
        match self {
            // 電源系
            Cell::SPACE => Color32::from_rgb(128, 128, 128),
            Cell::VSS => Color32::BLACK,
            Cell::VDD => Color32::WHITE,
            Cell::INSULATOR_LOW => Color32::from_rgb(200, 200, 200),
            Cell::INSULATOR_HIGH => Color32::from_rgb(80, 80, 80),
            // wire: 黄
            Cell::WIRE_TERM => Color32::from_rgb(VD, VD, 0),
            Cell::WIRE_LOW => Color32::from_rgb(D, D, 0),
            Cell::WIRE_FRONT => Color32::from_rgb(B, B, 0),
            Cell::WIRE_HIGH => Color32::from_rgb(VB, VB, 0),
            // nmos: 青
            Cell::NMOS_TERM => Color32::from_rgb(0, 0, VD),
            Cell::NMOS_LOW => Color32::from_rgb(0, 0, D),
            Cell::NMOS_FRONT => Color32::from_rgb(0, 0, B),
            Cell::NMOS_HIGH => Color32::from_rgb(0, 0, VB),
            // nmos_inv: シアン
            Cell::NMOS_INV_TERM => Color32::from_rgb(0, VD, VD),
            Cell::NMOS_INV_LOW => Color32::from_rgb(0, D, D),
            Cell::NMOS_INV_FRONT => Color32::from_rgb(0, B, B),
            Cell::NMOS_INV_HIGH => Color32::from_rgb(0, VB, VB),
            // pmos: 赤
            Cell::PMOS_TERM => Color32::from_rgb(VD, 0, 0),
            Cell::PMOS_LOW => Color32::from_rgb(D, 0, 0),
            Cell::PMOS_FRONT => Color32::from_rgb(B, 0, 0),
            Cell::PMOS_HIGH => Color32::from_rgb(VB, 0, 0),
            // pmos_inv: マゼンタ
            Cell::PMOS_INV_TERM => Color32::from_rgb(VD, 0, VD),
            Cell::PMOS_INV_LOW => Color32::from_rgb(D, 0, D),
            Cell::PMOS_INV_FRONT => Color32::from_rgb(B, 0, B),
            Cell::PMOS_INV_HIGH => Color32::from_rgb(VB, 0, VB),
            // それ以外 (unknown 含む): 緑
            _ => Color32::from_rgb(0, 255, 0),
        }
    }

    /// 表示用の ASCII 名 (GUI はフォントの都合で ASCII のみ使う)。
    pub fn name(self) -> &'static str {
        match self {
            Cell::SPACE => "space",
            Cell::VSS => "vss",
            Cell::VDD => "vdd",
            Cell::INSULATOR_LOW => "insulator_low",
            Cell::INSULATOR_HIGH => "insulator_high",
            Cell::WIRE_TERM => "wire_term",
            Cell::WIRE_LOW => "wire_low",
            Cell::WIRE_FRONT => "wire_front",
            Cell::WIRE_HIGH => "wire_high",
            Cell::NMOS_TERM => "nmos_term",
            Cell::NMOS_LOW => "nmos_low",
            Cell::NMOS_FRONT => "nmos_front",
            Cell::NMOS_HIGH => "nmos_high",
            Cell::NMOS_INV_TERM => "nmos_inv_term",
            Cell::NMOS_INV_LOW => "nmos_inv_low",
            Cell::NMOS_INV_FRONT => "nmos_inv_front",
            Cell::NMOS_INV_HIGH => "nmos_inv_high",
            Cell::PMOS_TERM => "pmos_term",
            Cell::PMOS_LOW => "pmos_low",
            Cell::PMOS_FRONT => "pmos_front",
            Cell::PMOS_HIGH => "pmos_high",
            Cell::PMOS_INV_TERM => "pmos_inv_term",
            Cell::PMOS_INV_LOW => "pmos_inv_low",
            Cell::PMOS_INV_FRONT => "pmos_inv_front",
            Cell::PMOS_INV_HIGH => "pmos_inv_high",
            _ => "unknown",
        }
    }

    /// 左クリックでの状態巡回。
    /// - Vdd <-> Vss
    /// - insulator_low <-> insulator_high
    /// - wire/mos: 電圧 Term -> Low -> High -> Front -> Term (材質・inv は保つ)
    /// - Space はそのまま (新規配置は Paint ツールで行う)
    pub fn cycled(self) -> Cell {
        match self {
            Cell::SPACE => Cell::SPACE,
            Cell::VDD => Cell::VSS,
            Cell::VSS => Cell::VDD,
            Cell::INSULATOR_LOW => Cell::INSULATOR_HIGH,
            Cell::INSULATOR_HIGH => Cell::INSULATOR_LOW,
            _ => {
                let next = match self.state() {
                    Some(VState::Term) => VState::Low,
                    Some(VState::Low) => VState::High,
                    Some(VState::High) => VState::Front,
                    Some(VState::Front) => VState::Term,
                    _ => VState::Term,
                };
                self.with_state(next)
            }
        }
    }

    /// すべての名前付きセル (Space と各材質・状態・inv)。GUI の一覧表示用。
    pub const ALL: [Cell; 25] = [
        Cell::SPACE,
        Cell::VSS,
        Cell::VDD,
        Cell::INSULATOR_LOW,
        Cell::INSULATOR_HIGH,
        Cell::WIRE_TERM,
        Cell::WIRE_LOW,
        Cell::WIRE_FRONT,
        Cell::WIRE_HIGH,
        Cell::NMOS_TERM,
        Cell::NMOS_LOW,
        Cell::NMOS_FRONT,
        Cell::NMOS_HIGH,
        Cell::NMOS_INV_TERM,
        Cell::NMOS_INV_LOW,
        Cell::NMOS_INV_FRONT,
        Cell::NMOS_INV_HIGH,
        Cell::PMOS_TERM,
        Cell::PMOS_LOW,
        Cell::PMOS_FRONT,
        Cell::PMOS_HIGH,
        Cell::PMOS_INV_TERM,
        Cell::PMOS_INV_LOW,
        Cell::PMOS_INV_FRONT,
        Cell::PMOS_INV_HIGH,
    ];
}

impl Default for Cell {
    fn default() -> Self {
        Cell::SPACE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (セル, 期待 raw, 期待材質, 期待状態, 期待 inv)
    const TABLE: &[(Cell, u8, Material, VState, bool)] = &[
        (Cell::SPACE, 0x00, Material::Power, VState::None, false),
        (Cell::VSS, 0x01, Material::Power, VState::Term, false),
        (Cell::VDD, 0x04, Material::Power, VState::Front, false),
        (Cell::INSULATOR_LOW, 0x02, Material::Power, VState::Low, false),
        (Cell::INSULATOR_HIGH, 0x08, Material::Power, VState::High, false),
        (Cell::WIRE_TERM, 0x11, Material::Wire, VState::Term, false),
        (Cell::WIRE_LOW, 0x12, Material::Wire, VState::Low, false),
        (Cell::WIRE_FRONT, 0x14, Material::Wire, VState::Front, false),
        (Cell::WIRE_HIGH, 0x18, Material::Wire, VState::High, false),
        (Cell::NMOS_TERM, 0x21, Material::Nmos, VState::Term, false),
        (Cell::NMOS_LOW, 0x22, Material::Nmos, VState::Low, false),
        (Cell::NMOS_FRONT, 0x24, Material::Nmos, VState::Front, false),
        (Cell::NMOS_HIGH, 0x28, Material::Nmos, VState::High, false),
        (Cell::NMOS_INV_TERM, 0xA1, Material::Nmos, VState::Term, true),
        (Cell::NMOS_INV_LOW, 0xA2, Material::Nmos, VState::Low, true),
        (Cell::NMOS_INV_FRONT, 0xA4, Material::Nmos, VState::Front, true),
        (Cell::NMOS_INV_HIGH, 0xA8, Material::Nmos, VState::High, true),
        (Cell::PMOS_TERM, 0x41, Material::Pmos, VState::Term, false),
        (Cell::PMOS_LOW, 0x42, Material::Pmos, VState::Low, false),
        (Cell::PMOS_FRONT, 0x44, Material::Pmos, VState::Front, false),
        (Cell::PMOS_HIGH, 0x48, Material::Pmos, VState::High, false),
        (Cell::PMOS_INV_TERM, 0xC1, Material::Pmos, VState::Term, true),
        (Cell::PMOS_INV_LOW, 0xC2, Material::Pmos, VState::Low, true),
        (Cell::PMOS_INV_FRONT, 0xC4, Material::Pmos, VState::Front, true),
        (Cell::PMOS_INV_HIGH, 0xC8, Material::Pmos, VState::High, true),
    ];

    #[test]
    fn raw_values_match_spec() {
        for &(cell, raw, _, _, _) in TABLE {
            assert_eq!(cell.raw(), raw, "raw mismatch for {cell:?}");
        }
    }

    #[test]
    fn decode_material_state_inv() {
        for &(cell, _, mat, st, inv) in TABLE {
            assert_eq!(cell.material(), Some(mat), "material for {cell:?}");
            assert_eq!(cell.state(), Some(st), "state for {cell:?}");
            assert_eq!(cell.is_inv(), inv, "inv for {cell:?}");
            assert!(cell.is_valid(), "should be valid: {cell:?}");
        }
    }

    #[test]
    fn with_state_preserves_material_and_inv() {
        for &(cell, _, _, _, _) in TABLE {
            for st in [VState::Term, VState::Low, VState::Front, VState::High] {
                let c2 = cell.with_state(st);
                assert_eq!(c2.material(), cell.material());
                assert_eq!(c2.is_inv(), cell.is_inv());
                assert_eq!(c2.state(), Some(st));
            }
        }
    }

    #[test]
    fn with_inv_toggles_only_inv() {
        let c = Cell::NMOS_HIGH;
        let inv = c.with_inv(true);
        assert_eq!(inv, Cell::NMOS_INV_HIGH);
        assert_eq!(inv.with_inv(false), Cell::NMOS_HIGH);
    }

    #[test]
    fn unknown_is_invalid() {
        // 材質 111 は未定義。
        assert_eq!(Cell::UNKNOWN.material(), None);
        assert!(!Cell::UNKNOWN.is_valid());
    }

    #[test]
    fn predicates() {
        assert!(Cell::SPACE.is_space());
        assert!(Cell::WIRE_LOW.is_wire());
        assert!(Cell::NMOS_HIGH.is_nmos());
        assert!(Cell::NMOS_INV_HIGH.is_nmos());
        assert!(Cell::PMOS_LOW.is_pmos());
        assert!(Cell::NMOS_HIGH.is_mos());
        assert!(Cell::INSULATOR_LOW.is_insulator());
        assert!(Cell::INSULATOR_HIGH.is_insulator());
        assert!(!Cell::VDD.is_insulator());
        assert!(Cell::VDD.is_vdd());
        assert!(Cell::VSS.is_vss());
    }

    #[test]
    fn default_is_space() {
        assert_eq!(Cell::default(), Cell::SPACE);
    }

    #[test]
    fn cycled_voltage_loop_for_wire() {
        // Term -> Low -> High -> Front -> Term。
        assert_eq!(Cell::WIRE_TERM.cycled(), Cell::WIRE_LOW);
        assert_eq!(Cell::WIRE_LOW.cycled(), Cell::WIRE_HIGH);
        assert_eq!(Cell::WIRE_HIGH.cycled(), Cell::WIRE_FRONT);
        assert_eq!(Cell::WIRE_FRONT.cycled(), Cell::WIRE_TERM);
    }

    #[test]
    fn cycled_preserves_material_and_inv() {
        assert_eq!(Cell::NMOS_INV_HIGH.cycled(), Cell::NMOS_INV_FRONT);
        assert_eq!(Cell::PMOS_TERM.cycled(), Cell::PMOS_LOW);
    }

    #[test]
    fn cycled_special_cells() {
        assert_eq!(Cell::VDD.cycled(), Cell::VSS);
        assert_eq!(Cell::VSS.cycled(), Cell::VDD);
        assert_eq!(Cell::INSULATOR_LOW.cycled(), Cell::INSULATOR_HIGH);
        assert_eq!(Cell::INSULATOR_HIGH.cycled(), Cell::INSULATOR_LOW);
        assert_eq!(Cell::SPACE.cycled(), Cell::SPACE);
    }

    #[test]
    fn all_cells_have_distinct_names() {
        let mut names: Vec<&str> = Cell::ALL.iter().map(|c| c.name()).collect();
        names.sort();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "names must be unique");
    }
}
