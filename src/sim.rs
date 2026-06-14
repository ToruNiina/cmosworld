//! セルオートマトンのルールエンジン。
//!
//! 各セルの次状態は現在の 26 近傍だけから決まる (完全にマルコフ的)。`step` は現在の
//! World を読み取り専用で参照し、新しい World を返す (ダブルバッファ)。トポロジ
//! (非 Space セルの集合) はルールで変化しないため、既存の非 Space セルだけを走査する。
//!
//! 規則の要点 (詳細は CLAUDE.md):
//! - 電圧伝播: front→high (常に)、term→low (常に)、low は導通隣接が front を示すとき
//!   front へ、high は導通隣接が term を示すとき term へ。
//! - 導通関係: wire↔任意、nmos↔nmos、pmos↔pmos は常に導通。nmos↔pmos はどちらかが
//!   inv のときのみ。Vdd/Vss/insulator (Power) は万能な導通相手。
//! - inv 判定 (毎ステップ現在状態から再計算): 中央 mos = 基板, 逆極性 mos = source/drain。
//!   nmos セル(=n 基板の PMOS) は「pmos 隣接≥2 ∧ insulator_low 隣接」、
//!   pmos セル(=p 基板の NMOS) は「nmos 隣接≥2 ∧ insulator_high 隣接」で反転。
//! - 導通の onset/offset: mos の格納 inv ビットと再計算 inv が食い違うステップに、導通
//!   状態が変わる隣接セルだけ high→front/low→term (onset) または high→term/low→front
//!   (offset) にキックする。当の mos の voltage は不変。
//! - insulator: low/high のみを取り波を伝播しない。隣接 high/front→high、low/term→low、
//!   両方 or どちらも無い場合は現状維持。
//! - Vdd (Power+Front) / Vss (Power+Term) は固定源で変化しない。

use crate::cell::{Cell, Material, VState};
use crate::world::{Block, Pos, World};

/// World を所有し、本物のダブルバッファで 1 ステップずつ進めるシミュレータ。
///
/// 現在の `world` と再利用バッファ `scratch` の 2 枚を持ち、`world` から `scratch` を
/// 計算して swap する。チャンク割当を再利用するので、トポロジが安定している間は毎
/// ステップのアロケーションが発生しない。ステップ実行の窓口はこの `step` ただ一つ。
#[derive(Default)]
pub struct Simulator {
    world: World,
    scratch: World,
    generation: u64,
}

impl Simulator {
    pub fn new(world: World) -> Self {
        Self {
            world,
            scratch: World::new(),
            generation: 0,
        }
    }

    /// 現在の世代数。
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// 現在の World への参照 (描画用)。
    pub fn world(&self) -> &World {
        &self.world
    }

    /// 現在の World への可変参照 (GUI 編集用; シミュレーション停止中に使う想定)。
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// World を取り出す。
    pub fn into_world(self) -> World {
        self.world
    }

    /// 1 ステップ進める。
    pub fn step(&mut self) {
        self.world.recompute_into(&mut self.scratch, step_cell);
        std::mem::swap(&mut self.world, &mut self.scratch);
        self.generation += 1;
    }
}

// ---- 1 セルの更新 ----

fn step_cell(world: &Block, pos: Pos) -> Cell {
    let c = world.get(pos);

    // Space / Vdd / Vss は不変。
    if c.is_space() || c.is_vdd() || c.is_vss() {
        return c;
    }
    // insulator は専用ルール。
    if c.is_insulator() {
        return insulator_next(world, pos, c);
    }

    // ここからは wire か mos。
    if c.is_mos() {
        let new_inv = should_be_inv(world, pos, c);
        if c.is_inv() != new_inv {
            // 導通状態が切り替わるステップ: 当セルの voltage は不変、inv だけ更新。
            return c.with_inv(new_inv);
        }
    }

    // 非遷移の活性セル: 1 回の近傍走査でキック判定と電圧伝播をまとめて行う。
    c.with_state(voltage_next(world, pos, c))
}

// ---- insulator ----

fn insulator_next(world: &Block, pos: Pos, c: Cell) -> Cell {
    // insulator は接続している wire の状態にしか影響を受けない。隣接 MOS の channel
    // 電圧でゲートが揺れるとスイッチが制御不能になるため、MOS・電源・Space は無視する。
    let mut has_high = false;
    let mut has_low = false;
    for_neighbors(pos, |np| {
        let n = world.get(np);
        if !n.is_wire() {
            return;
        }
        match n.state() {
            Some(VState::High) | Some(VState::Front) => has_high = true,
            Some(VState::Low) | Some(VState::Term) => has_low = true,
            _ => {}
        }
    });
    match (has_high, has_low) {
        (true, false) => Cell::INSULATOR_HIGH,
        (false, true) => Cell::INSULATOR_LOW,
        _ => c, // 競合 or 入力なし: 現状維持。
    }
}

// ---- inv 判定 ----

fn should_be_inv(world: &Block, pos: Pos, c: Cell) -> bool {
    // 挟まれた中央 mos セルは基板 (substrate) を表す。逆極性 mos がその source/drain。
    // - pmos セル = p 基板 に n+(nmos) を埋めた NMOS 構造 → ゲート high(正)で反転。
    // - nmos セル = n 基板 に p+(pmos) を埋めた PMOS 構造 → ゲート low で反転。
    match c.material() {
        Some(Material::Nmos) => {
            count_material(world, pos, Material::Pmos) >= 2
                && has_neighbor(world, pos, Cell::INSULATOR_LOW)
        }
        Some(Material::Pmos) => {
            count_material(world, pos, Material::Nmos) >= 2
                && has_neighbor(world, pos, Cell::INSULATOR_HIGH)
        }
        _ => false,
    }
}

// ---- 電圧の次状態 (キック + 通常伝播を 1 回の近傍走査で) ----

/// 非遷移の活性セル (wire / 非遷移 mos) の次電圧。
/// - front は必ず high、term は必ず low (近傍走査不要)。
/// - high/low は近傍を 1 度だけ走査し、(a) 遷移中の逆極性 mos によるキックと、
///   (b) 導通隣接が示す term/front を同時に集めて決める。キックが伝播より優先。
fn voltage_next(world: &Block, pos: Pos, c: Cell) -> VState {
    let s = match c.state() {
        Some(VState::Front) => return VState::High,
        Some(VState::Term) => return VState::Low,
        Some(s @ (VState::High | VState::Low)) => s,
        _ => return VState::None,
    };

    let mut onset = false;
    let mut offset = false;
    let mut has_term = false; // 導通隣接が term を示す。
    let mut has_front = false; // 導通隣接が front を示す。
    for_neighbors(pos, |np| {
        let m = world.get(np);
        if m.is_space() {
            return;
        }
        let conducts_m = conducts(c, m);
        if conducts_m {
            match m.state() {
                Some(VState::Term) => has_term = true,
                Some(VState::Front) => has_front = true,
                _ => {}
            }
        }
        // キック: 遷移中の mos 隣接で導通状態が変わるもの。
        if m.is_mos() {
            let m_should = should_be_inv(world, np, m);
            if m.is_inv() != m_should {
                let after = conducts(c, m.with_inv(m_should));
                match (conducts_m, after) {
                    (false, true) => onset = true,
                    (true, false) => offset = true,
                    _ => {}
                }
            }
        }
    });

    if onset {
        return if s == VState::High { VState::Front } else { VState::Term };
    }
    if offset {
        return if s == VState::High { VState::Term } else { VState::Front };
    }
    match s {
        VState::High if has_term => VState::Term,
        VState::Low if has_front => VState::Front,
        _ => s,
    }
}

// ---- 導通関係 ----

/// a と b が電圧を交換するか。Space は不参加。Power (Vdd/Vss/insulator) は万能。
fn conducts(a: Cell, b: Cell) -> bool {
    if a.is_space() || b.is_space() {
        return false;
    }
    let (ma, mb) = match (a.material(), b.material()) {
        (Some(x), Some(y)) => (x, y),
        _ => return false,
    };
    use Material::*;
    if ma == Power || mb == Power {
        return true;
    }
    match (ma, mb) {
        (Wire, _) | (_, Wire) => true,
        (Nmos, Nmos) | (Pmos, Pmos) => true,
        (Nmos, Pmos) | (Pmos, Nmos) => a.is_inv() || b.is_inv(),
        _ => false,
    }
}

// ---- 近傍ヘルパ ----

/// 26 近傍 (斜め含む) を走査する。
#[inline]
fn for_neighbors(pos: Pos, mut f: impl FnMut(Pos)) {
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                if dx == 0 && dy == 0 && dz == 0 {
                    continue;
                }
                f([pos[0] + dx, pos[1] + dy, pos[2] + dz]);
            }
        }
    }
}

fn count_material(world: &Block, pos: Pos, mat: Material) -> u32 {
    let mut n = 0;
    for_neighbors(pos, |np| {
        if world.get(np).material() == Some(mat) {
            n += 1;
        }
    });
    n
}

fn has_neighbor(world: &Block, pos: Pos, target: Cell) -> bool {
    let mut found = false;
    for_neighbors(pos, |np| {
        if world.get(np) == target {
            found = true;
        }
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ベンチ: `cargo test --release bench_step -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_step() {
        let mut w = World::new();
        let n = 200;
        for y in 0..n {
            for x in 0..n {
                w.set([x, y, 0], Cell::WIRE_LOW);
            }
        }
        // mos/insulator のクラスタも散らして kick/should_be_inv 経路を踏ませる。
        for y in (5..n - 5).step_by(25) {
            for x in (5..n - 5).step_by(25) {
                w.set([x, y, 0], Cell::NMOS_LOW);
                w.set([x + 1, y, 0], Cell::PMOS_LOW);
                w.set([x, y + 1, 0], Cell::NMOS_LOW);
                w.set([x, y - 1, 0], Cell::INSULATOR_HIGH);
            }
        }
        for y in (0..n).step_by(20) {
            w.set([0, y, 0], Cell::VDD);
        }
        let mut sim = Simulator::new(w);
        let cells = sim.world().occupied_count();
        let steps = 60;
        let t = std::time::Instant::now();
        for _ in 0..steps {
            sim.step();
        }
        let el = t.elapsed();
        eprintln!(
            "BENCH {cells} cells x {steps} steps in {:.3}s = {:.1} Mcell-steps/s ({:.2} ms/step)",
            el.as_secs_f64(),
            cells as f64 * steps as f64 / el.as_secs_f64() / 1e6,
            el.as_secs_f64() * 1000.0 / steps as f64,
        );
    }

    fn world_of(cells: &[(Pos, Cell)]) -> World {
        let mut w = World::new();
        for &(p, c) in cells {
            w.set(p, c);
        }
        w
    }

    /// 1 ステップだけ進めた結果の World を返す (ステップは Simulator 経由のみ)。
    fn stepped(cells: &[(Pos, Cell)]) -> World {
        let mut s = Simulator::new(world_of(cells));
        s.step();
        s.into_world()
    }

    // ---- 基本の電圧伝播 ----

    #[test]
    fn front_becomes_high_term_becomes_low() {
        let n = stepped(&[([0, 0, 0], Cell::WIRE_FRONT), ([5, 0, 0], Cell::WIRE_TERM)]);
        assert_eq!(n.get([0, 0, 0]), Cell::WIRE_HIGH);
        assert_eq!(n.get([5, 0, 0]), Cell::WIRE_LOW);
    }

    #[test]
    fn front_propagates_into_low_high_into_term() {
        // low-front 隣接: front→high, low→front。
        let n = stepped(&[([0, 0, 0], Cell::WIRE_LOW), ([1, 0, 0], Cell::WIRE_FRONT)]);
        assert_eq!(n.get([0, 0, 0]), Cell::WIRE_FRONT);
        assert_eq!(n.get([1, 0, 0]), Cell::WIRE_HIGH);

        // high-term 隣接: term→low, high→term。
        let n = stepped(&[([0, 0, 0], Cell::WIRE_HIGH), ([1, 0, 0], Cell::WIRE_TERM)]);
        assert_eq!(n.get([0, 0, 0]), Cell::WIRE_TERM);
        assert_eq!(n.get([1, 0, 0]), Cell::WIRE_LOW);
    }

    #[test]
    fn isolated_high_and_low_are_stable() {
        let n = stepped(&[([0, 0, 0], Cell::WIRE_HIGH), ([5, 0, 0], Cell::WIRE_LOW)]);
        assert_eq!(n.get([0, 0, 0]), Cell::WIRE_HIGH);
        assert_eq!(n.get([5, 0, 0]), Cell::WIRE_LOW);
    }

    #[test]
    fn vdd_drives_high_vss_drives_low() {
        // Vdd は front 源: 隣の low は front へ。
        let n = stepped(&[([0, 0, 0], Cell::VDD), ([1, 0, 0], Cell::WIRE_LOW)]);
        assert_eq!(n.get([0, 0, 0]), Cell::VDD); // 固定。
        assert_eq!(n.get([1, 0, 0]), Cell::WIRE_FRONT);

        // Vss は term 源: 隣の high は term へ。
        let n = stepped(&[([0, 0, 0], Cell::VSS), ([1, 0, 0], Cell::WIRE_HIGH)]);
        assert_eq!(n.get([0, 0, 0]), Cell::VSS);
        assert_eq!(n.get([1, 0, 0]), Cell::WIRE_TERM);
    }

    #[test]
    fn nonconducting_nmos_pmos_low_front_settles() {
        // inv でない nmos/pmos 間は導通せず、low/front は単に low/high に安定化する。
        let n = stepped(&[([0, 0, 0], Cell::NMOS_LOW), ([1, 0, 0], Cell::PMOS_FRONT)]);
        assert_eq!(n.get([0, 0, 0]), Cell::NMOS_LOW); // 導通しないので low のまま。
        assert_eq!(n.get([1, 0, 0]), Cell::PMOS_HIGH); // front→high。
    }

    // ---- insulator ----

    #[test]
    fn insulator_follows_wire_high_and_low() {
        // 隣の wire が high → high。
        let n = stepped(&[([0, 0, 0], Cell::INSULATOR_LOW), ([1, 0, 0], Cell::WIRE_HIGH)]);
        assert_eq!(n.get([0, 0, 0]), Cell::INSULATOR_HIGH);
        // 隣の wire が front でも high。
        let n = stepped(&[([0, 0, 0], Cell::INSULATOR_LOW), ([1, 0, 0], Cell::WIRE_FRONT)]);
        assert_eq!(n.get([0, 0, 0]), Cell::INSULATOR_HIGH);
        // 隣の wire が low → low。
        let n = stepped(&[([0, 0, 0], Cell::INSULATOR_HIGH), ([1, 0, 0], Cell::WIRE_LOW)]);
        assert_eq!(n.get([0, 0, 0]), Cell::INSULATOR_LOW);
        // 隣の wire が term でも low。
        let n = stepped(&[([0, 0, 0], Cell::INSULATOR_HIGH), ([1, 0, 0], Cell::WIRE_TERM)]);
        assert_eq!(n.get([0, 0, 0]), Cell::INSULATOR_LOW);
    }

    #[test]
    fn insulator_ignores_adjacent_mos() {
        // 隣の MOS が high でも insulator は影響を受けない (wire のみに反応)。
        let n = stepped(&[([0, 0, 0], Cell::INSULATOR_LOW), ([1, 0, 0], Cell::NMOS_HIGH)]);
        assert_eq!(n.get([0, 0, 0]), Cell::INSULATOR_LOW); // low のまま。
    }

    #[test]
    fn insulator_keeps_state_on_conflict_or_no_input() {
        // 競合 (wire の high と low 両方): 現状維持。
        let n = stepped(&[
            ([0, 0, 0], Cell::INSULATOR_LOW),
            ([1, 0, 0], Cell::WIRE_HIGH),
            ([-1, 0, 0], Cell::WIRE_LOW),
        ]);
        assert_eq!(n.get([0, 0, 0]), Cell::INSULATOR_LOW);
        // 入力なし (Space に囲まれる): 現状維持。
        let n = stepped(&[([0, 0, 0], Cell::INSULATOR_HIGH)]);
        assert_eq!(n.get([0, 0, 0]), Cell::INSULATOR_HIGH);
    }

    #[test]
    fn insulator_does_not_propagate_wave() {
        // insulator は front/term にならない。front 隣接の insulator_low は high になるが、
        // それ以上 front を作り出さない。
        let n = stepped(&[
            ([0, 0, 0], Cell::WIRE_FRONT),
            ([1, 0, 0], Cell::INSULATOR_LOW),
        ]);
        assert_eq!(n.get([1, 0, 0]), Cell::INSULATOR_HIGH); // front/term ではない。
    }

    // ---- onset キック (CLAUDE.md の遷移例) ----

    /// NMOS に挟まれた PMOS (= p 基板の NMOS 構造) が insulator_high で反転する設定。
    /// A=(0,0,0), B=(1,0,0)=pmos, C=(2,0,0), insulator_high=(1,1,0)。
    /// B は nmos 隣接 2 (A,C) かつ insulator_high 隣接で should_be_inv=true。
    ///
    /// insulator は wire にしか反応しないので、隣接する channel(MOS) には左右されず
    /// 入力なし扱いで high を保つ (gate を別系統で駆動する必要がない)。
    fn pmos_between_nmos(a: Cell, b: Cell, c: Cell) -> World {
        world_of(&[
            ([0, 0, 0], a),
            ([1, 0, 0], b),
            ([2, 0, 0], c),
            ([1, 1, 0], Cell::INSULATOR_HIGH),
        ])
    }

    #[test]
    fn onset_h_h_l_sequence() {
        // 導通前 H-H-L → F-H-T → H-T-L → T-L-L。
        let mut s = Simulator::new(pmos_between_nmos(
            Cell::NMOS_HIGH,
            Cell::PMOS_HIGH,
            Cell::NMOS_LOW,
        ));

        s.step();
        let w = s.world();
        assert_eq!(w.get([0, 0, 0]), Cell::NMOS_FRONT, "step1 A");
        assert_eq!(w.get([1, 0, 0]), Cell::PMOS_INV_HIGH, "step1 B");
        assert_eq!(w.get([2, 0, 0]), Cell::NMOS_TERM, "step1 C");
        assert_eq!(w.get([1, 1, 0]), Cell::INSULATOR_HIGH, "step1 insulator stays high");

        s.step();
        let w = s.world();
        assert_eq!(w.get([0, 0, 0]), Cell::NMOS_HIGH, "step2 A");
        assert_eq!(w.get([1, 0, 0]), Cell::PMOS_INV_TERM, "step2 B");
        assert_eq!(w.get([2, 0, 0]), Cell::NMOS_LOW, "step2 C");

        s.step();
        let w = s.world();
        assert_eq!(w.get([0, 0, 0]), Cell::NMOS_TERM, "step3 A");
        assert_eq!(w.get([1, 0, 0]), Cell::PMOS_INV_LOW, "step3 B");
        assert_eq!(w.get([2, 0, 0]), Cell::NMOS_LOW, "step3 C");
    }

    #[test]
    fn onset_h_l_h_first_step() {
        // 導通前 H-L-H → F-L-F (中央 pmos の voltage は不変)。
        let w = {
            let mut s = Simulator::new(pmos_between_nmos(
                Cell::NMOS_HIGH,
                Cell::PMOS_LOW,
                Cell::NMOS_HIGH,
            ));
            s.step();
            s.into_world()
        };
        assert_eq!(w.get([0, 0, 0]), Cell::NMOS_FRONT);
        assert_eq!(w.get([1, 0, 0]), Cell::PMOS_INV_LOW); // 中央 low のまま inv。
        assert_eq!(w.get([2, 0, 0]), Cell::NMOS_FRONT);
    }

    #[test]
    fn onset_h_h_h_settles_without_oscillation() {
        // 導通前 H-H-H → F-H-F → H-H-H → H-H-H (再キックしない)。
        let mut s = Simulator::new(pmos_between_nmos(
            Cell::NMOS_HIGH,
            Cell::PMOS_HIGH,
            Cell::NMOS_HIGH,
        ));

        s.step();
        let w = s.world();
        assert_eq!(w.get([0, 0, 0]), Cell::NMOS_FRONT);
        assert_eq!(w.get([1, 0, 0]), Cell::PMOS_INV_HIGH);
        assert_eq!(w.get([2, 0, 0]), Cell::NMOS_FRONT);

        s.step();
        let w = s.world();
        assert_eq!(w.get([0, 0, 0]), Cell::NMOS_HIGH);
        assert_eq!(w.get([1, 0, 0]), Cell::PMOS_INV_HIGH);
        assert_eq!(w.get([2, 0, 0]), Cell::NMOS_HIGH);

        // 安定: 以降変化しない (振動なし)。
        s.step();
        let w = s.world();
        assert_eq!(w.get([0, 0, 0]), Cell::NMOS_HIGH);
        assert_eq!(w.get([1, 0, 0]), Cell::PMOS_INV_HIGH);
        assert_eq!(w.get([2, 0, 0]), Cell::NMOS_HIGH);
    }

    #[test]
    fn should_be_inv_requires_two_opposite_mos_and_insulator() {
        // pmos は insulator_high で反転するが、nmos 隣接 1 個だけでは反転しない。
        let n = stepped(&[
            ([0, 0, 0], Cell::NMOS_HIGH),
            ([1, 0, 0], Cell::PMOS_HIGH),
            ([1, 1, 0], Cell::INSULATOR_HIGH),
        ]);
        // B(pmos) の nmos 隣接は A のみ (1 個) なので反転しない。
        assert_eq!(n.get([1, 0, 0]), Cell::PMOS_HIGH);
    }

    #[test]
    fn double_buffer_preserves_topology_across_steps() {
        // ダブルバッファでチャンク集合・トポロジが保たれることを確認。
        let mut s = Simulator::new(world_of(&[
            ([0, 0, 0], Cell::VDD),
            ([1, 0, 0], Cell::WIRE_LOW),
            ([50, 50, 2], Cell::WIRE_HIGH),
        ]));
        let chunks_before = s.world().chunk_count();
        let occupied_before = s.world().occupied_count();
        for _ in 0..5 {
            s.step();
        }
        assert_eq!(s.world().chunk_count(), chunks_before);
        assert_eq!(s.world().occupied_count(), occupied_before);
        assert_eq!(s.world().get([0, 0, 0]), Cell::VDD); // 固定源は不変。
        // Vdd 隣の wire は front→high と進み high で安定。
        assert_eq!(s.world().get([1, 0, 0]), Cell::WIRE_HIGH);
    }
}
