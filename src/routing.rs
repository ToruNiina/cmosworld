//! ノードベースの配線レイヤー。
//!
//! world のセルとは別に、配線を「ノード列で表す折れ線」として保持する。これを world
//! に `wire_low` として焼き込む (反映) と同時に、占有セル (footprint) を覚えておくこと
//! で、ノードを動かしたり配線を消したりした際に world 側の wire を特定して除去できる。
//!
//! 最初から一ピクセルずつ手描きした線はノード情報を持たないため対象外。ノードで引いた
//! 線だけが編集可能。
//!
//! `bits > 1` のバス (複数本まとめ) は将来対応。現状は 1 本のみラスタライズする。

/// ノード列で表す 1 本の配線。
#[derive(Clone)]
pub struct Route {
    pub nodes: Vec<[i32; 3]>,
    /// 束ねる本数 (バス)。現状 1 のみ実装。
    pub bits: u32,
    /// 直近に world へ書き込んだセル。移動・削除時に消すために覚えておく
    /// (serialize 対象外。nodes から再計算できる)。
    pub footprint: Vec<[i32; 3]>,
}

/// バス (複数本) のビット間隔 (セル)。並走 wire が 26 近傍で短絡しないよう離す。
/// - 軸並行 (Manhattan) のみのルート: 2 セル間隔 (間に Space を 1 つ挟む) で十分。
/// - 対角セグメントを含むルート: ラスタライズした斜め階段が 2 間隔だと Chebyshev 1 で
///   隣接してしまうため、3 セル間隔にする (全角度で隣接が消えることを実測済み)。
const BUS_SPACING_ORTHO: i32 = 2;
const BUS_SPACING_DIAG: i32 = 3;

/// ルートに対角 (dx,dy 両方非ゼロ) セグメントがあれば 3、無ければ 2。
fn bus_spacing(nodes: &[[i32; 3]]) -> i32 {
    for seg in nodes.windows(2) {
        if (seg[1][0] - seg[0][0]) != 0 && (seg[1][1] - seg[0][1]) != 0 {
            return BUS_SPACING_DIAG;
        }
    }
    BUS_SPACING_ORTHO
}

impl Route {
    pub fn new(nodes: Vec<[i32; 3]>) -> Self {
        Self {
            nodes,
            bits: 1,
            footprint: Vec::new(),
        }
    }

    /// 連続する重複ノードを除いたノード列 (ゼロ長セグメントは offset 計算を壊すため)。
    fn poly(&self) -> Vec<[i32; 3]> {
        let mut v: Vec<[i32; 3]> = Vec::with_capacity(self.nodes.len());
        for &n in &self.nodes {
            if v.last() != Some(&n) {
                v.push(n);
            }
        }
        v
    }

    /// この配線が占めるセル集合 (重複除去・両端含む)。`bits > 1` のときは、ノード列を
    /// 法線方向に `BUS_SPACING` ずつずらした平行線を本数分生成する (各線は連続)。
    pub fn cells(&self) -> Vec<[i32; 3]> {
        let mut out = Vec::new();
        let bits = self.bits.max(1);
        let base = self.poly();
        let spacing = bus_spacing(&base);
        if base.len() == 1 {
            out.push(base[0]);
        }
        for b in 0..bits {
            let dist = b as i32 * spacing;
            let path = if dist == 0 {
                base.clone()
            } else {
                self.offset_nodes(dist)
            };
            for seg in path.windows(2) {
                rasterize_segment(seg[0], seg[1], &mut out);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// 各ノードを (平面内の) 法線方向に `dist` だけずらした折れ線を返す。
    ///
    /// 直角などの曲がり角で平行線が重ならないよう、各セグメントをその法線方向にオフセット
    /// した「オフセット直線」を考え、隣接するオフセット直線の**交点**を曲がり角のノードと
    /// する。これにより各ビットが同心の折れ線になり、コーナーがビットごとにずれる。
    fn offset_nodes(&self, dist: i32) -> Vec<[i32; 3]> {
        let nodes = self.poly();
        let n = nodes.len();
        let d = dist as f64;

        // セグメント i (nodes[i] -> nodes[i+1]) の単位法線と方向。
        let seg_perp = |i: usize| -> (f64, f64) {
            let (a, b) = (nodes[i], nodes[i + 1]);
            let (ux, uy) = unit((b[0] - a[0]) as f64, (b[1] - a[1]) as f64);
            (-uy, ux)
        };
        let seg_dir = |i: usize| -> (f64, f64) {
            let (a, b) = (nodes[i], nodes[i + 1]);
            ((b[0] - a[0]) as f64, (b[1] - a[1]) as f64)
        };

        (0..n)
            .map(|i| {
                let node = nodes[i];
                let (nx, ny) = (node[0] as f64, node[1] as f64);
                let p = if n < 2 {
                    (nx, ny)
                } else if i == 0 {
                    let (px, py) = seg_perp(0);
                    (nx + px * d, ny + py * d)
                } else if i == n - 1 {
                    let (px, py) = seg_perp(n - 2);
                    (nx + px * d, ny + py * d)
                } else {
                    // 隣接 2 セグメントのオフセット直線の交点。
                    let (pax, pay) = seg_perp(i - 1);
                    let (pbx, pby) = seg_perp(i);
                    let (dax, day) = seg_dir(i - 1);
                    let (dbx, dby) = seg_dir(i);
                    let a0 = (nx + pax * d, ny + pay * d);
                    let b0 = (nx + pbx * d, ny + pby * d);
                    let cross = dax * dby - day * dbx;
                    if cross.abs() < 1e-9 {
                        // ほぼ直進 (平行): 単純オフセット。
                        (a0.0, a0.1)
                    } else {
                        let (rx, ry) = (b0.0 - a0.0, b0.1 - a0.1);
                        let t = (rx * dby - ry * dbx) / cross;
                        (a0.0 + t * dax, a0.1 + t * day)
                    }
                };
                [p.0.round() as i32, p.1.round() as i32, node[2]]
            })
            .collect()
    }
}

fn unit(x: f64, y: f64) -> (f64, f64) {
    let len = (x * x + y * y).sqrt();
    if len < 1e-9 { (0.0, 0.0) } else { (x / len, y / len) }
}

/// 3D 直線をセルへ離散化する (両端含む)。各軸の最大差分をステップ数とする。
fn rasterize_segment(a: [i32; 3], b: [i32; 3], out: &mut Vec<[i32; 3]>) {
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let steps = d[0].abs().max(d[1].abs()).max(d[2].abs());
    if steps == 0 {
        out.push(a);
        return;
    }
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        out.push([
            a[0] + (d[0] as f64 * t).round() as i32,
            a[1] + (d[1] as f64 * t).round() as i32,
            a[2] + (d[2] as f64 * t).round() as i32,
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_segment_cells() {
        let r = Route::new(vec![[0, 0, 0], [3, 0, 0]]);
        assert_eq!(
            r.cells(),
            vec![[0, 0, 0], [1, 0, 0], [2, 0, 0], [3, 0, 0]]
        );
    }

    #[test]
    fn diagonal_segment_is_connected() {
        let r = Route::new(vec![[0, 0, 0], [2, 2, 0]]);
        assert_eq!(r.cells(), vec![[0, 0, 0], [1, 1, 0], [2, 2, 0]]);
    }

    #[test]
    fn bus_makes_parallel_lines_two_apart() {
        let mut r = Route::new(vec![[0, 0, 0], [2, 0, 0]]);
        r.bits = 2;
        // 水平 2bit: y=0 と y=2 の 2 本 (間に y=1 の Space)。
        let cells = r.cells();
        assert_eq!(
            cells,
            vec![
                [0, 0, 0],
                [0, 2, 0],
                [1, 0, 0],
                [1, 2, 0],
                [2, 0, 0],
                [2, 2, 0],
            ]
        );
    }

    #[test]
    fn bus_bend_does_not_overlap() {
        // 直角 L 字の 2bit バス。各ビットが同心 L になりコーナーがずれ、重複しない。
        let mut r = Route::new(vec![[0, 0, 0], [4, 0, 0], [4, 4, 0]]);
        r.bits = 2;
        let cells = r.cells();
        // bit0: 水平 x0..4@y0 (5) + 垂直 y1..4@x4 (4) = 9。
        // bit1: 水平 x0..2@y2 (3) + 垂直 y3..4@x2 (2) = 5。コーナーは (2,2) にずれる。
        // 2 本は 1 セルも共有しない (重複なし) ので合計 14 セル。
        assert_eq!(cells.len(), 14, "bus bits must not overlap at the bend");
        assert!(cells.contains(&[4, 0, 0]), "bit0 corner");
        assert!(cells.contains(&[2, 2, 0]), "bit1 staggered corner");
        // y=1 / x=3 のギャップに wire が無い (隣接短絡しない)。
        assert!(!cells.contains(&[2, 1, 0]));
    }

    #[test]
    fn world_json_l_bus_has_no_overlap() {
        // プロジェクトルートの world.json と同じルート (4bit 直角 L)。
        let mut r = Route::new(vec![[-11, -3, 0], [1, -3, 0], [1, 8, 0]]);
        r.bits = 4;

        // 各ビットを個別にラスタライズし、ビット間で 1 セルも共有しないことを確認する。
        let spacing = bus_spacing(&r.poly());
        let mut per_bit_total = 0;
        for b in 0..r.bits {
            let path = if b == 0 {
                r.nodes.clone()
            } else {
                r.offset_nodes(b as i32 * spacing)
            };
            let mut cells = Vec::new();
            for seg in path.windows(2) {
                rasterize_segment(seg[0], seg[1], &mut cells);
            }
            cells.sort_unstable();
            cells.dedup();
            per_bit_total += cells.len();
        }
        // 重複が無ければ「各ビットのセル数の合計」=「全体の (重複除去後) セル数」。
        assert_eq!(
            per_bit_total,
            r.cells().len(),
            "bus bits overlap on the world.json L route"
        );
    }

    /// ルートを bit ごとに分けてラスタライズし、(overlap=同一セル, adjacent=Chebyshev 1)
    /// のペア数を数える。
    fn bus_overlap_adjacency(nodes: Vec<[i32; 3]>, bits: u32) -> (usize, usize) {
        let mut r = Route::new(nodes);
        r.bits = bits;
        let base = r.poly();
        let spacing = bus_spacing(&base);
        let mut per_bit: Vec<Vec<[i32; 3]>> = Vec::new();
        for b in 0..bits {
            let path = if b == 0 {
                base.clone()
            } else {
                r.offset_nodes(b as i32 * spacing)
            };
            let mut c = Vec::new();
            for seg in path.windows(2) {
                rasterize_segment(seg[0], seg[1], &mut c);
            }
            c.sort_unstable();
            c.dedup();
            per_bit.push(c);
        }
        let (mut overlap, mut adjacent) = (0, 0);
        for i in 0..per_bit.len() {
            for j in (i + 1)..per_bit.len() {
                for &a in &per_bit[i] {
                    for &b in &per_bit[j] {
                        let cheb = (a[0] - b[0])
                            .abs()
                            .max((a[1] - b[1]).abs())
                            .max((a[2] - b[2]).abs());
                        if cheb == 0 {
                            overlap += 1;
                        } else if cheb == 1 {
                            adjacent += 1;
                        }
                    }
                }
            }
        }
        (overlap, adjacent)
    }

    #[test]
    fn diagonal_bus_no_overlap_or_adjacency() {
        // 重複ノードや各種角度の対角バスで、ビット同士が重ならず隣接もしない
        // (隣接 = 26 近傍で短絡する) こと。
        let cases: &[(&str, Vec<[i32; 3]>)] = &[
            // 更新後の world.json (重複ノード + 55 度対角)。
            ("world.json", vec![[-11, -4, 0], [-2, -4, 0], [-2, -4, 0], [5, 6, 0]]),
            ("45deg", vec![[0, 0, 0], [10, 0, 0], [20, 10, 0]]),
            ("shallow", vec![[0, 0, 0], [10, 0, 0], [40, 3, 0]]),
            ("steep", vec![[0, 0, 0], [0, 10, 0], [3, 40, 0]]),
            ("pure_diag", vec![[0, 0, 0], [20, 20, 0]]),
        ];
        for (name, nodes) in cases {
            let (overlap, adjacent) = bus_overlap_adjacency(nodes.clone(), 4);
            assert_eq!(overlap, 0, "{name}: bits overlap");
            assert_eq!(adjacent, 0, "{name}: bits adjacent (would short)");
        }
    }

    #[test]
    fn polyline_dedups_shared_node() {
        // 角を共有する 2 セグメントで、共有ノードが重複しない。
        let r = Route::new(vec![[0, 0, 0], [2, 0, 0], [2, 2, 0]]);
        let cells = r.cells();
        assert_eq!(
            cells,
            vec![
                [0, 0, 0],
                [1, 0, 0],
                [2, 0, 0],
                [2, 1, 0],
                [2, 2, 0],
            ]
        );
    }
}
