//! チャンク分割された 3 次元の疎なグリッド。
//!
//! - World は「チャンク座標 → チャンク」の `HashMap` を持ち、存在しない領域は
//!   暗黙に Space を返す (境界条件 = Space ゼロ埋め)。
//! - チャンクは平たい固定サイズ。人間の設計が平面的になりやすいことを見込む。
//!   サイズは後で最適化する前提で、まずはキャッシュに複数載る小さめの値にする。
//! - 全セルが Space になったチャンクは取り除く (空チャンク回収)。
//!
//! なお、セルオートマトンのルールはセルの voltage 状態のみを変え、セルの生成・消滅は
//! しない (Space は不変)。したがってシミュレーションでチャンクの集合は増減せず、
//! シミュレータは「既存の非 Space セル」だけを走査すればよい。新規チャンクはユーザー
//! 編集でのみ現れる。

use crate::cell::Cell;
use std::collections::HashMap;

/// チャンクの寸法 (セル数)。平たい形状。実行中は不変。
pub const CHUNK_X: i32 = 16;
pub const CHUNK_Y: i32 = 16;
pub const CHUNK_Z: i32 = 4;

const CHUNK_LEN: usize = (CHUNK_X * CHUNK_Y * CHUNK_Z) as usize;

/// グローバルなセル座標。
pub type Pos = [i32; 3];
/// チャンク座標 (セル座標をチャンク寸法で割った商)。
pub type ChunkPos = [i32; 3];

/// 固定サイズのセル配列。`nonempty` で非 Space セル数を O(1) 把握し空判定を高速化。
pub struct Chunk {
    cells: [Cell; CHUNK_LEN],
    nonempty: u32,
}

impl Chunk {
    fn new() -> Self {
        Self {
            cells: [Cell::SPACE; CHUNK_LEN],
            nonempty: 0,
        }
    }

    #[inline]
    fn get(&self, idx: usize) -> Cell {
        self.cells[idx]
    }

    #[inline]
    fn set(&mut self, idx: usize, cell: Cell) {
        let was_space = self.cells[idx].is_space();
        let is_space = cell.is_space();
        match (was_space, is_space) {
            (true, false) => self.nonempty += 1,
            (false, true) => self.nonempty -= 1,
            _ => {}
        }
        self.cells[idx] = cell;
    }

    /// 全セルが Space か。
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.nonempty == 0
    }

    /// 全セルを Space に戻す。
    #[inline]
    fn clear(&mut self) {
        self.cells.fill(Cell::SPACE);
        self.nonempty = 0;
    }
}

/// セル座標 → 所属チャンク座標。
#[inline]
pub fn chunk_pos(p: Pos) -> ChunkPos {
    [
        p[0].div_euclid(CHUNK_X),
        p[1].div_euclid(CHUNK_Y),
        p[2].div_euclid(CHUNK_Z),
    ]
}

/// セル座標 → チャンク内ローカル添字。
#[inline]
fn local_index(p: Pos) -> usize {
    let lx = p[0].rem_euclid(CHUNK_X);
    let ly = p[1].rem_euclid(CHUNK_Y);
    let lz = p[2].rem_euclid(CHUNK_Z);
    (lx + ly * CHUNK_X + lz * CHUNK_X * CHUNK_Y) as usize
}

/// チャンク座標とローカル添字 → セル座標。
#[inline]
fn cell_pos(cp: ChunkPos, idx: usize) -> Pos {
    let i = idx as i32;
    let lx = i % CHUNK_X;
    let ly = (i / CHUNK_X) % CHUNK_Y;
    let lz = i / (CHUNK_X * CHUNK_Y);
    [
        cp[0] * CHUNK_X + lx,
        cp[1] * CHUNK_Y + ly,
        cp[2] * CHUNK_Z + lz,
    ]
}

/// 疎な 3 次元 world。
#[derive(Default)]
pub struct World {
    chunks: HashMap<ChunkPos, Box<Chunk>>,
}

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    /// 指定座標のセル。チャンクが無ければ Space。
    pub fn get(&self, p: Pos) -> Cell {
        match self.chunks.get(&chunk_pos(p)) {
            Some(c) => c.get(local_index(p)),
            None => Cell::SPACE,
        }
    }

    /// セルを書き込む。
    /// - 対象チャンクが無く、書き込む値も Space なら何もしない。
    /// - 書き込みの結果チャンクが空になったら回収する。
    pub fn set(&mut self, p: Pos, cell: Cell) {
        let cp = chunk_pos(p);
        let idx = local_index(p);

        if cell.is_space() && !self.chunks.contains_key(&cp) {
            return; // 何もないところに Space を置いても無意味。
        }

        let chunk = self.chunks.entry(cp).or_insert_with(|| Box::new(Chunk::new()));
        chunk.set(idx, cell);

        if chunk.is_empty() {
            self.chunks.remove(&cp);
        }
    }

    /// 空チャンクを一括回収する (バルク編集後の掃除用)。
    pub fn gc_empty_chunks(&mut self) {
        self.chunks.retain(|_, c| !c.is_empty());
    }

    /// 確保済みチャンク数。
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// 非 Space セルの総数。
    pub fn occupied_count(&self) -> usize {
        self.chunks.values().map(|c| c.nonempty as usize).sum()
    }

    /// 非 Space セルを走査する (座標とセルを渡す)。順序は未規定。
    pub fn for_each_occupied(&self, mut f: impl FnMut(Pos, Cell)) {
        for (&cp, chunk) in &self.chunks {
            if chunk.is_empty() {
                continue;
            }
            for (idx, &cell) in chunk.cells.iter().enumerate() {
                if !cell.is_space() {
                    f(cell_pos(cp, idx), cell);
                }
            }
        }
    }

    /// 確保済みチャンクの座標を走査する。
    pub fn chunk_positions(&self) -> impl Iterator<Item = ChunkPos> + '_ {
        self.chunks.keys().copied()
    }

    /// `other` と同じチャンク座標集合になるよう調整する。既存のチャンク割当は
    /// 再利用し、足りない座標だけ新規確保、余分な座標は除去する。
    fn mirror_chunks_from(&mut self, other: &World) {
        self.chunks.retain(|k, _| other.chunks.contains_key(k));
        for &cp in other.chunks.keys() {
            self.chunks
                .entry(cp)
                .or_insert_with(|| Box::new(Chunk::new()));
        }
    }

    /// ダブルバッファの片側更新。`self` を読み取り専用で参照し、各セルに `rule` を適用
    /// した結果を `out` に書き込む。`out` のチャンクは `self` に合わせて再利用されるため、
    /// トポロジが安定していれば新規確保は起きない。
    ///
    /// 高速化: 処理中のチャンクごとに 3×3×3 の近傍チャンク参照を [`Block`] に束ねて
    /// `rule` に渡す。26 近傍は必ずこのブロック内に収まるので、近傍アクセスが HashMap
    /// 参照ではなく直接の配列インデックスになる。
    ///
    /// ルールはセルの生成・消滅をしない (非 Space は非 Space のまま) ので、確保済み
    /// チャンク内の全セルを上書きすれば `out` のトポロジは `self` と一致する。
    pub fn recompute_into(&self, out: &mut World, rule: impl Fn(&Block, Pos) -> Cell) {
        out.mirror_chunks_from(self);
        let keys: Vec<ChunkPos> = self.chunks.keys().copied().collect();
        for cp in keys {
            // 中心 cp を含む 3×3×3 のチャンク参照を集める。
            let mut chunks: [Option<&Chunk>; 27] = [None; 27];
            for d0 in -1..=1 {
                for d1 in -1..=1 {
                    for d2 in -1..=1 {
                        let bidx = ((d0 + 1) * 9 + (d1 + 1) * 3 + (d2 + 1)) as usize;
                        chunks[bidx] = self
                            .chunks
                            .get(&[cp[0] + d0, cp[1] + d1, cp[2] + d2])
                            .map(|b| b.as_ref());
                    }
                }
            }
            let block = Block { base: cp, chunks };
            // 中心チャンク (= ブロックの index 13)。非 Space セルだけを評価するために使う。
            let src = block.chunks[13].expect("center chunk exists");

            let out_chunk = out
                .chunks
                .get_mut(&cp)
                .expect("mirror_chunks_from ensured this chunk exists");
            // 出力を一旦 Space にして、ソースの非 Space セルだけ計算・書き込みする。
            // ルールは非 Space を Space にしない (トポロジ不変) ので、これで一致する。
            out_chunk.clear();
            for idx in 0..CHUNK_LEN {
                if src.cells[idx].is_space() {
                    continue;
                }
                out_chunk.set(idx, rule(&block, cell_pos(cp, idx)));
            }
        }
    }
}

/// 3×3×3 のチャンク参照ブロック。中心チャンク内の全セルの 26 近傍を、HashMap 参照無しに
/// 直接の配列インデックスで読むための器。シミュレータのルール評価で使う。
pub struct Block<'a> {
    base: ChunkPos,
    chunks: [Option<&'a Chunk>; 27],
}

impl Block<'_> {
    /// 指定座標のセル。ブロック外 (中心チャンクから ±1 チャンクを超える) なら Space。
    #[inline]
    pub fn get(&self, p: Pos) -> Cell {
        let cp = chunk_pos(p);
        let d0 = cp[0] - self.base[0];
        let d1 = cp[1] - self.base[1];
        let d2 = cp[2] - self.base[2];
        if !(-1..=1).contains(&d0) || !(-1..=1).contains(&d1) || !(-1..=1).contains(&d2) {
            return Cell::SPACE;
        }
        let bidx = ((d0 + 1) * 9 + (d1 + 1) * 3 + (d2 + 1)) as usize;
        match self.chunks[bidx] {
            Some(ch) => ch.get(local_index(p)),
            None => Cell::SPACE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_world_returns_space() {
        let w = World::new();
        assert_eq!(w.get([0, 0, 0]), Cell::SPACE);
        assert_eq!(w.get([100, -50, 3]), Cell::SPACE);
        assert_eq!(w.chunk_count(), 0);
    }

    #[test]
    fn set_then_get() {
        let mut w = World::new();
        w.set([1, 2, 3], Cell::WIRE_HIGH);
        assert_eq!(w.get([1, 2, 3]), Cell::WIRE_HIGH);
        assert_eq!(w.get([1, 2, 2]), Cell::SPACE);
        assert_eq!(w.chunk_count(), 1);
        assert_eq!(w.occupied_count(), 1);
    }

    #[test]
    fn negative_coords_use_euclidean_division() {
        let mut w = World::new();
        // -1 は div_euclid で -1 チャンク、rem_euclid で CHUNK_X-1 のローカル。
        w.set([-1, -1, -1], Cell::VDD);
        assert_eq!(w.get([-1, -1, -1]), Cell::VDD);
        assert_eq!(chunk_pos([-1, -1, -1]), [-1, -1, -1]);
        // 別チャンクに漏れていないこと。
        assert_eq!(w.get([0, 0, 0]), Cell::SPACE);
        assert_eq!(w.chunk_count(), 1);
    }

    #[test]
    fn cell_pos_roundtrips_with_indexing() {
        // いくつかの座標で chunk_pos/local_index と cell_pos の整合を確認。
        for p in [[0, 0, 0], [15, 15, 3], [16, 0, 0], [-1, -1, -1], [-17, 33, -5]] {
            let cp = chunk_pos(p);
            let idx = local_index(p);
            assert_eq!(cell_pos(cp, idx), p, "roundtrip failed for {p:?}");
        }
    }

    #[test]
    fn empty_chunk_is_collected_on_set_space() {
        let mut w = World::new();
        w.set([5, 5, 1], Cell::WIRE_LOW);
        assert_eq!(w.chunk_count(), 1);
        // 同じセルを Space に戻すとチャンクが空になり回収される。
        w.set([5, 5, 1], Cell::SPACE);
        assert_eq!(w.chunk_count(), 0);
        assert_eq!(w.get([5, 5, 1]), Cell::SPACE);
    }

    #[test]
    fn set_space_into_absent_chunk_is_noop() {
        let mut w = World::new();
        w.set([1000, 1000, 0], Cell::SPACE);
        assert_eq!(w.chunk_count(), 0);
    }

    #[test]
    fn neighbor_access_across_chunk_boundary() {
        let mut w = World::new();
        // x=15 と x=16 は別チャンク。隣接アクセスがまたいで読めること。
        w.set([15, 0, 0], Cell::WIRE_HIGH);
        w.set([16, 0, 0], Cell::WIRE_LOW);
        assert_ne!(chunk_pos([15, 0, 0]), chunk_pos([16, 0, 0]));
        assert_eq!(w.get([15, 0, 0]), Cell::WIRE_HIGH);
        assert_eq!(w.get([16, 0, 0]), Cell::WIRE_LOW);
        assert_eq!(w.chunk_count(), 2);
    }

    #[test]
    fn for_each_occupied_visits_all_nonspace() {
        let mut w = World::new();
        let placed = [
            ([0, 0, 0], Cell::VDD),
            ([20, 1, 2], Cell::WIRE_LOW),
            ([-5, -5, -1], Cell::NMOS_HIGH),
        ];
        for (p, c) in placed {
            w.set(p, c);
        }
        let mut seen = Vec::new();
        w.for_each_occupied(|p, c| seen.push((p, c)));
        seen.sort();
        let mut expected: Vec<_> = placed.to_vec();
        expected.sort();
        assert_eq!(seen, expected);
    }
}
