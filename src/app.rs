//! eframe アプリケーション本体。
//!
//! 左側に作業バー、残りに world の Z スライスを 2D 描画する。
//!
//! 操作系 (仕様準拠):
//! - 左クリック(同一セルで離す): Select ツールではセルの電圧状態を 1 段巡回、
//!   Paint ツールでは選択中ブラシを配置。
//! - 左ドラッグ: Select ツールでは矩形選択、Paint ツールでは連続配置。
//! - 右クリック(同一セル): セルの情報表示と編集ウィンドウを開く。
//! - 右ドラッグ: 視界をパン (カーソル下のセルがついてくる)。
//! - Cmd/Ctrl+Z: undo, Cmd/Ctrl+R: redo, Cmd/Ctrl+C/X/V: コピー/カット/ペースト,
//!   Delete/Backspace: 選択削除。PgUp/PgDn: Z 移動。ホイール: ズーム。
//!
//! 編集はすべて [`EditAction`] (セル単位の old/new 変更リスト) に記録し、undo/redo を
//! 統一的に扱う。仕様では「操作 enum」を想定していたが、どの操作も結局は変更前後の
//! セル値を覚える必要があるため、変更リスト表現に一本化した (= 各操作の逆操作を
//! 正確かつ均一に表せる)。

use crate::cell::{Cell, Material, VState};
use crate::routing::Route;
use crate::sim::Simulator;
use eframe::egui;
use egui::{Color32, Key, PointerButton, Pos2, Rect, Sense, Stroke, pos2, vec2};

/// 左クリックの挙動を切り替えるツール。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    /// クリックで状態巡回、ドラッグで矩形選択。
    Select,
    /// クリック/ドラッグでブラシ配置。
    Paint,
    /// クリックでノードを置いて配線、ノードをドラッグで移動。
    Wire,
}

/// 現在の Z スライス上の矩形選択 (両端含む)。
#[derive(Clone, Copy)]
struct Selection {
    min: [i32; 2],
    max: [i32; 2],
    z: i32,
}

/// 1 セルの変更 (undo/redo 用)。
#[derive(Clone)]
struct CellChange {
    pos: [i32; 3],
    old: Cell,
    new: Cell,
}

/// 1 回の編集操作 (複数セル変更をまとめて undo/redo する単位)。
///
/// 配線 (route) 操作の場合は、セル変更に加えて routes レイヤーの before/after
/// スナップショットも持つ。これにより route の内部表現に依存せず undo/redo でき、
/// 将来のバス route なども自動的に対象になる。
#[derive(Default, Clone)]
struct EditAction {
    changes: Vec<CellChange>,
    routes_before: Option<Vec<Route>>,
    routes_after: Option<Vec<Route>>,
}

/// 保存しておける小片 (標準セルや自作のまとまり)。min を原点にした相対セル群。
struct Stamp {
    name: String,
    cells: Vec<([i32; 2], Cell)>,
}

/// ドロップされたファイルを判別した結果 (確認ダイアログ待ち)。
enum PendingLoad {
    /// world データ (差し替え)。world・配線・セル数を保持。
    World(crate::world::World, Vec<Route>, usize),
    /// スタンプライブラリ (一覧へ追加)。
    Stamps(Vec<Stamp>),
    /// cmosworld のファイルとして解釈できなかった。
    Invalid,
}

/// StampLibrary を app の Stamp 一覧へ変換する。
fn stamps_from_library(lib: crate::io::StampLibrary) -> Vec<Stamp> {
    lib.stamps
        .into_iter()
        .map(|e| Stamp {
            name: e.name,
            cells: e
                .cells
                .into_iter()
                .map(|[dx, dy, raw]| ([dx, dy], Cell(raw as u8)))
                .collect(),
        })
        .collect()
}

/// 起動時にデフォルトで読み込む標準セルライブラリ (コンパイル時に埋め込み)。
fn default_stamps() -> Vec<Stamp> {
    crate::io::StampLibrary::from_json(include_str!("../stdcell.json"))
        .map(stamps_from_library)
        .unwrap_or_default()
}

/// ドロップ内容を world / ライブラリ / 不正 に分類する。
fn classify_load(content: &str) -> PendingLoad {
    if let Ok(lib) = crate::io::StampLibrary::from_json(content) {
        PendingLoad::Stamps(stamps_from_library(lib))
    } else if let Ok(data) = crate::io::SaveData::from_json(content) {
        let n = data.cells.len();
        let routes = data
            .routes
            .iter()
            .map(|r| {
                let mut route = Route::new(r.nodes.clone());
                route.bits = r.bits;
                route.footprint = route.cells(); // ロード時に footprint を復元。
                route
            })
            .collect();
        PendingLoad::World(data.to_world(), routes, n)
    } else {
        PendingLoad::Invalid
    }
}

/// Paint で配置できるブラシ一覧。
const BRUSHES: &[(&str, Cell)] = &[
    ("Space (erase)", Cell::SPACE),
    ("Vdd", Cell::VDD),
    ("Vss", Cell::VSS),
    ("insulator_low", Cell::INSULATOR_LOW),
    ("wire_low", Cell::WIRE_LOW),
    ("wire_high", Cell::WIRE_HIGH),
    ("wire_front", Cell::WIRE_FRONT),
    ("nmos_low", Cell::NMOS_LOW),
    ("pmos_low", Cell::PMOS_LOW),
];

/// 枠線を描く最小セルサイズ (これ未満では見づらいので省略)。
const GRID_MIN_PX: f32 = 4.0;
/// undo 履歴の上限。
const UNDO_LIMIT: usize = 1000;

pub struct CmosApp {
    sim: Simulator,
    z: i32,
    /// 別 Z レイヤーをゴースト表示する (None = 無効, Some(z) = その層を半透明表示)。
    ghost: Option<i32>,
    cell_px: f32,
    view_center: [f32; 2],
    running: bool,
    /// 自動実行の速度 (steps / 秒)。
    steps_per_sec: f32,
    /// 端数ステップの蓄積。
    step_accum: f64,
    /// 直近フレームの時刻 (秒)。
    last_time: f64,
    tool: Tool,
    brush: Cell,

    selection: Option<Selection>,
    /// Select ドラッグの始点セル。
    sel_drag_start: Option<[i32; 3]>,
    /// Paint ストロークの一時バッファ (ドラッグ離しでまとめて undo に積む)。
    current_stroke: Option<EditAction>,

    clipboard: Vec<([i32; 2], Cell)>,
    undo: Vec<EditAction>,
    redo: Vec<EditAction>,

    /// 右クリックで開いたセル編集対象。
    edit_target: Option<[i32; 3]>,
    /// 直近にホバーしていたセル (ペーストのアンカー等に使う)。
    hover_cell: Option<[i32; 3]>,

    /// セーブ先ファイル名。
    save_name: String,
    /// 直近の save/load 結果メッセージ。
    status: String,
    /// ワープ先座標入力。
    warp: [i32; 3],
    /// 保存した小片。
    stamps: Vec<Stamp>,
    /// 小片保存時の名前入力。
    stamp_name: String,
    /// ロード確認待ちの (ファイル名, 判別結果)。
    pending_load: Option<(String, PendingLoad)>,
    /// スタンプライブラリの保存ファイル名。
    stamps_file: String,

    /// GIF 記録: 領域 [x0, y0, x1, y1]。
    gif_region: [i32; 4],
    gif_z: i32,
    gif_frames: u32,
    gif_delay_ms: u32,
    gif_scale: u32,
    gif_file: String,

    /// ノードベースの配線。
    routes: Vec<Route>,
    /// 作成中のルートのノード列 (Wire ツール)。
    route_draft: Option<Vec<[i32; 3]>>,
    /// ドラッグ移動中のノード (route 添字, node 添字)。
    dragging_node: Option<(usize, usize)>,
    /// ノードドラッグ開始時の routes スナップショット (undo 用)。
    route_drag_before: Option<Vec<Route>>,
    /// 新規ルートに付けるビット数 (バス本数)。
    wire_bits: u32,
}

impl CmosApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            sim: Simulator::default(),
            z: 0,
            ghost: None,
            cell_px: 20.0,
            view_center: [0.0, 0.0],
            running: false,
            steps_per_sec: 10.0,
            step_accum: 0.0,
            last_time: 0.0,
            tool: Tool::Select,
            brush: Cell::WIRE_LOW,
            selection: None,
            sel_drag_start: None,
            current_stroke: None,
            clipboard: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            edit_target: None,
            hover_cell: None,
            save_name: "world.json".to_string(),
            status: String::new(),
            warp: [0, 0, 0],
            stamps: default_stamps(),
            stamp_name: String::new(),
            pending_load: None,
            stamps_file: "stamps.json".to_string(),
            gif_region: [0, 0, 31, 31],
            gif_z: 0,
            gif_frames: 60,
            gif_delay_ms: 100,
            gif_scale: 8,
            gif_file: "out.gif".to_string(),
            routes: Vec::new(),
            route_draft: None,
            dragging_node: None,
            route_drag_before: None,
            wire_bits: 1,
        }
    }

    // ---- 座標変換 ----

    fn world_to_screen(&self, viewport: Rect, wx: f32, wy: f32) -> Pos2 {
        let c = viewport.center();
        pos2(
            c.x + (wx - self.view_center[0]) * self.cell_px,
            c.y + (wy - self.view_center[1]) * self.cell_px,
        )
    }

    fn screen_to_world(&self, viewport: Rect, sx: f32, sy: f32) -> (f32, f32) {
        let c = viewport.center();
        (
            self.view_center[0] + (sx - c.x) / self.cell_px,
            self.view_center[1] + (sy - c.y) / self.cell_px,
        )
    }

    fn screen_to_cell(&self, viewport: Rect, p: Pos2) -> [i32; 3] {
        let (wx, wy) = self.screen_to_world(viewport, p.x, p.y);
        [wx.floor() as i32, wy.floor() as i32, self.z]
    }

    // ---- 編集とその undo/redo ----

    /// 一連のセル変更を適用し、undo に積む。
    fn apply_edit(&mut self, changes: Vec<([i32; 3], Cell)>) {
        let mut action = EditAction::default();
        for (pos, new) in changes {
            let old = self.sim.world().get(pos);
            if old == new {
                continue;
            }
            self.sim.world_mut().set(pos, new);
            action.changes.push(CellChange { pos, old, new });
        }
        if !action.changes.is_empty() {
            self.push_undo(action);
        }
    }

    fn push_undo(&mut self, action: EditAction) {
        self.undo.push(action);
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn undo_action(&mut self) {
        if let Some(action) = self.undo.pop() {
            for c in action.changes.iter().rev() {
                self.sim.world_mut().set(c.pos, c.old);
            }
            if let Some(before) = &action.routes_before {
                self.routes = before.clone();
            }
            self.redo.push(action);
        }
    }

    fn redo_action(&mut self) {
        if let Some(action) = self.redo.pop() {
            for c in &action.changes {
                self.sim.world_mut().set(c.pos, c.new);
            }
            if let Some(after) = &action.routes_after {
                self.routes = after.clone();
            }
            self.undo.push(action);
        }
    }

    fn cycle_at(&mut self, pos: [i32; 3]) {
        let new = self.sim.world().get(pos).cycled();
        self.apply_edit(vec![(pos, new)]);
    }

    /// Paint ストロークへ 1 セル足す (即座に world へ反映し、後でまとめて undo 化)。
    fn paint_into_stroke(&mut self, pos: [i32; 3]) {
        let old = self.sim.world().get(pos);
        if old == self.brush {
            return;
        }
        self.sim.world_mut().set(pos, self.brush);
        self.current_stroke
            .get_or_insert_with(EditAction::default)
            .changes
            .push(CellChange {
                pos,
                old,
                new: self.brush,
            });
    }

    fn commit_stroke(&mut self) {
        if let Some(stroke) = self.current_stroke.take()
            && !stroke.changes.is_empty()
        {
            self.push_undo(stroke);
        }
    }

    // ---- 選択範囲への操作 ----

    fn for_selection_cells(sel: Selection, mut f: impl FnMut([i32; 3])) {
        for y in sel.min[1]..=sel.max[1] {
            for x in sel.min[0]..=sel.max[0] {
                f([x, y, sel.z]);
            }
        }
    }

    fn set_selection_voltage(&mut self, v: VState) {
        let Some(sel) = self.selection else { return };
        let mut changes = Vec::new();
        Self::for_selection_cells(sel, |pos| {
            let c = self.sim.world().get(pos);
            let nc = set_voltage(c, v);
            if nc != c {
                changes.push((pos, nc));
            }
        });
        self.apply_edit(changes);
    }

    fn delete_selection(&mut self) {
        let Some(sel) = self.selection else { return };
        let mut changes = Vec::new();
        Self::for_selection_cells(sel, |pos| changes.push((pos, Cell::SPACE)));
        self.apply_edit(changes);
    }

    fn copy_selection(&mut self, ctx: &egui::Context) {
        let Some(sel) = self.selection else { return };
        self.clipboard.clear();
        Self::for_selection_cells(sel, |pos| {
            let c = self.sim.world().get(pos);
            if !c.is_space() {
                self.clipboard
                    .push(([pos[0] - sel.min[0], pos[1] - sel.min[1]], c));
            }
        });
        // システムクリップボードにも書く (Cmd/Ctrl+V を Event::Paste で確実に拾うため)。
        if !self.clipboard.is_empty() {
            ctx.copy_text(self.clip_to_text());
            self.status = format!(
                "copied {} cells (Ctrl/Cmd+V to paste, Esc to clear)",
                self.clipboard.len()
            );
        }
    }

    fn cut_selection(&mut self, ctx: &egui::Context) {
        self.copy_selection(ctx);
        self.delete_selection();
    }

    /// 内部クリップボードを ClipData の JSON 文字列にする。
    fn clip_to_text(&self) -> String {
        crate::io::ClipData {
            clip: self
                .clipboard
                .iter()
                .map(|&([dx, dy], c)| [dx, dy, c.raw() as i32])
                .collect(),
        }
        .to_json()
    }

    /// システムからペーストされたテキストを ClipData として解釈し、ペーストする。
    /// 自分の形式でなければ無視 (外部テキストを誤って貼らない)。
    fn paste_text(&mut self, text: &str) {
        if let Ok(cd) = crate::io::ClipData::from_json(text) {
            self.clipboard = cd
                .clip
                .into_iter()
                .map(|[dx, dy, raw]| ([dx, dy], Cell(raw as u8)))
                .collect();
            self.paste();
        }
    }

    fn paste(&mut self) {
        if self.clipboard.is_empty() {
            return;
        }
        let anchor = self.hover_cell.unwrap_or([0, 0, self.z]);
        let z = self.z;
        let changes: Vec<_> = self
            .clipboard
            .iter()
            .map(|&([dx, dy], c)| ([anchor[0] + dx, anchor[1] + dy, z], c))
            .collect();
        self.apply_edit(changes);
    }

    // ---- セーブ・ロード ----

    fn save_world(&mut self) {
        let routes: Vec<crate::io::RouteData> = self
            .routes
            .iter()
            .map(|r| crate::io::RouteData {
                nodes: r.nodes.clone(),
                bits: r.bits,
            })
            .collect();
        let json = crate::io::SaveData::from_world(self.sim.world())
            .with_routes(routes)
            .to_json();
        let name = self.save_name.trim();
        let name = if name.is_empty() { "world.json" } else { name };
        self.status = match crate::fileio::save(name, &json) {
            Ok(where_) => format!("saved: {where_}"),
            Err(e) => format!("save failed: {e}"),
        };
    }

    fn replace_world(&mut self, world: crate::world::World, routes: Vec<Route>) {
        self.sim = Simulator::new(world);
        self.routes = routes;
        self.undo.clear();
        self.redo.clear();
        self.selection = None;
        self.sel_drag_start = None;
        self.current_stroke = None;
        self.route_draft = None;
        self.dragging_node = None;
        self.running = false;
    }

    /// ドラッグ&ドロップされたファイルを受け取り、ロード確認待ちにする。
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let Some(file) = dropped.into_iter().next() else {
            return;
        };
        let content = if let Some(bytes) = &file.bytes {
            String::from_utf8(bytes.to_vec()).ok()
        } else {
            #[cfg(not(target_arch = "wasm32"))]
            {
                file.path.as_ref().and_then(|p| std::fs::read_to_string(p).ok())
            }
            #[cfg(target_arch = "wasm32")]
            {
                None
            }
        };
        let name = if !file.name.is_empty() {
            file.name.clone()
        } else {
            #[cfg(not(target_arch = "wasm32"))]
            {
                file.path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".to_string())
            }
            #[cfg(target_arch = "wasm32")]
            {
                "file".to_string()
            }
        };
        match content {
            Some(s) => self.pending_load = Some((name, classify_load(&s))),
            None => self.status = "load failed (could not read file)".to_string(),
        }
    }

    /// ロード確認ダイアログ。world なら差し替え、ライブラリならスタンプ一覧へ追加。
    fn load_dialog(&mut self, ctx: &egui::Context) {
        let Some((name, kind)) = self.pending_load.as_ref() else {
            return;
        };
        let name = name.clone();
        let (line1, line2, valid) = match kind {
            PendingLoad::World(_, _, n) => (
                format!("Load world \"{name}\"?"),
                format!("Replaces the current world ({n} cells)."),
                true,
            ),
            PendingLoad::Stamps(s) => (
                format!("Load stamp library \"{name}\"?"),
                format!("Adds {} stamps to your list.", s.len()),
                true,
            ),
            PendingLoad::Invalid => (
                format!("\"{name}\""),
                "Not a valid cmosworld file.".to_string(),
                false,
            ),
        };

        let mut decision: Option<bool> = None;
        egui::Window::new("Load file")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(line1);
                ui.label(line2);
                ui.horizontal(|ui| {
                    if valid && ui.button("Load").clicked() {
                        decision = Some(true);
                    }
                    let dismiss = if valid { "Cancel" } else { "Close" };
                    if ui.button(dismiss).clicked() {
                        decision = Some(false);
                    }
                });
            });

        match decision {
            Some(true) => {
                if let Some((name, kind)) = self.pending_load.take() {
                    match kind {
                        PendingLoad::World(world, routes, n) => {
                            self.replace_world(world, routes);
                            self.status = format!("loaded {n} cells from {name}");
                        }
                        PendingLoad::Stamps(mut s) => {
                            let c = s.len();
                            self.stamps.append(&mut s);
                            self.status = format!("loaded {c} stamps from {name}");
                        }
                        PendingLoad::Invalid => {}
                    }
                }
            }
            Some(false) => {
                self.pending_load = None;
                self.status = "load canceled".to_string();
            }
            None => {}
        }
    }

    /// スタンプ一覧をライブラリファイルとして保存する。
    fn save_stamps(&mut self) {
        let lib = crate::io::StampLibrary {
            version: 1,
            stamps: self
                .stamps
                .iter()
                .map(|st| crate::io::StampEntry {
                    name: st.name.clone(),
                    cells: st
                        .cells
                        .iter()
                        .map(|&([dx, dy], c)| [dx, dy, c.raw() as i32])
                        .collect(),
                })
                .collect(),
        };
        let json = lib.to_json();
        let name = self.stamps_file.trim();
        let name = if name.is_empty() { "stamps.json" } else { name };
        self.status = match crate::fileio::save(name, &json) {
            Ok(where_) => format!("saved {} stamps: {where_}", self.stamps.len()),
            Err(e) => format!("save failed: {e}"),
        };
    }

    // ---- GIF 記録 ----

    /// 表示範囲・倍率を固定したまま N ステップ進め、その間の Z スライスを GIF に保存する。
    /// シミュレーションはスナップショット上で行い、編集中の world は進めない。
    fn record_gif(&mut self) {
        let [x0, y0, x1, y1] = self.gif_region;
        if x1 < x0 || y1 < y0 {
            self.status = "GIF: invalid region (x1<x0 or y1<y0)".to_string();
            return;
        }
        let scale = self.gif_scale.max(1) as usize;
        let w = (x1 - x0 + 1) as usize * scale;
        let h = (y1 - y0 + 1) as usize * scale;
        if w > 4096 || h > 4096 {
            self.status = "GIF: too large (max 4096 px per side)".to_string();
            return;
        }
        let frames_n = self.gif_frames.clamp(1, 2000) as usize;
        let draw_grid = scale >= 4;

        // 編集中の world を進めないよう、スナップショット上で記録する。
        let snapshot = crate::io::SaveData::from_world(self.sim.world());
        let mut rec = Simulator::new(snapshot.to_world());
        let pal = crate::gifenc::build_palette();

        let mut frames = Vec::with_capacity(frames_n);
        for _ in 0..frames_n {
            frames.push(crate::gifenc::render_frame(
                rec.world(),
                &pal,
                x0,
                y0,
                x1,
                y1,
                self.gif_z,
                scale,
                draw_grid,
            ));
            rec.step();
        }

        let delay_cs = (self.gif_delay_ms / 10).clamp(1, 65535) as u16;
        let name = {
            let n = self.gif_file.trim();
            if n.is_empty() { "out.gif" } else { n }
        }
        .to_string();

        self.status = match crate::gifenc::encode_gif(w as u16, h as u16, &pal, &frames, delay_cs) {
            Ok(bytes) => match crate::fileio::save_bytes(&name, &bytes) {
                Ok(where_) => format!("GIF saved ({frames_n} frames): {where_}"),
                Err(e) => format!("GIF save failed: {e}"),
            },
            Err(e) => format!("GIF encode failed: {e}"),
        };
    }

    // ---- スタンプ (小片) ----

    fn save_selection_as_stamp(&mut self) {
        let Some(sel) = self.selection else { return };
        let mut cells = Vec::new();
        Self::for_selection_cells(sel, |pos| {
            let c = self.sim.world().get(pos);
            if !c.is_space() {
                cells.push(([pos[0] - sel.min[0], pos[1] - sel.min[1]], c));
            }
        });
        if cells.is_empty() {
            return;
        }
        let name = self.stamp_name.trim();
        let name = if name.is_empty() {
            format!("stamp{}", self.stamps.len() + 1)
        } else {
            name.to_string()
        };
        self.stamps.push(Stamp { name, cells });
    }

    /// スタンプはライブラリからクリップボードへロードするだけ。以降の配置・ゴースト・
    /// 回転・解除はクリップボード共通の仕組みで扱う。
    fn use_stamp(&mut self, idx: usize) {
        if let Some(s) = self.stamps.get(idx) {
            self.clipboard = s.cells.clone();
            self.status = format!("'{}' -> clipboard: click or Ctrl/Cmd+V to place, R to rotate, Esc to clear", s.name);
        }
    }

    // ---- 配線 (ノードベース) ----

    /// world へ 1 セル書き込み、変更を記録する (undo 用)。
    fn world_set_rec(&mut self, pos: [i32; 3], cell: Cell, rec: &mut Vec<CellChange>) {
        let old = self.sim.world().get(pos);
        if old == cell {
            return;
        }
        self.sim.world_mut().set(pos, cell);
        rec.push(CellChange { pos, old, new: cell });
    }

    /// ルートを world へ反映する (セル変更を rec に記録)。古い footprint の wire を
    /// 消してから、現在の折れ線を `wire_low` で書き直す (編集後は low/high を保持しない)。
    fn apply_route_rec(&mut self, idx: usize, rec: &mut Vec<CellChange>) {
        let old = std::mem::take(&mut self.routes[idx].footprint);
        for p in old {
            if self.sim.world().get(p).is_wire() {
                self.world_set_rec(p, Cell::SPACE, rec);
            }
        }
        let fp = self.routes[idx].cells();
        for &p in &fp {
            self.world_set_rec(p, Cell::WIRE_LOW, rec);
        }
        self.routes[idx].footprint = fp;
    }

    /// route 操作を 1 つの undo アクションとして積む。
    fn push_route_action(&mut self, cells: Vec<CellChange>, before: Vec<Route>, after: Vec<Route>) {
        self.push_undo(EditAction {
            changes: cells,
            routes_before: Some(before),
            routes_after: Some(after),
        });
    }

    /// ルートを削除し、その wire を world から除く。
    fn delete_route(&mut self, idx: usize) {
        let before = self.routes.clone();
        let mut rec = Vec::new();
        let route = self.routes.remove(idx);
        for p in route.footprint {
            if self.sim.world().get(p).is_wire() {
                self.world_set_rec(p, Cell::SPACE, &mut rec);
            }
        }
        let after = self.routes.clone();
        self.push_route_action(rec, before, after);
    }

    /// 作成中の折れ線を確定し、ルート化して world へ反映する (ノード 2 個以上)。
    fn finalize_draft(&mut self) {
        if let Some(nodes) = self.route_draft.take()
            && nodes.len() >= 2
        {
            let before = self.routes.clone();
            let mut rec = Vec::new();
            let idx = self.routes.len();
            let mut route = Route::new(nodes);
            route.bits = self.wire_bits.max(1);
            self.routes.push(route);
            self.apply_route_rec(idx, &mut rec);
            let after = self.routes.clone();
            self.push_route_action(rec, before, after);
        }
    }

    /// ルートのビット数 (バス本数) を変更し、再ラスタライズする (undo 対象)。
    fn set_route_bits(&mut self, idx: usize, bits: u32) {
        let bits = bits.max(1);
        if self.routes[idx].bits == bits {
            return;
        }
        let before = self.routes.clone();
        let mut rec = Vec::new();
        self.routes[idx].bits = bits;
        self.apply_route_rec(idx, &mut rec);
        let after = self.routes.clone();
        self.push_route_action(rec, before, after);
    }

    /// 指定セルに一致するノードを探す (route 添字, node 添字)。
    fn find_node_at(&self, cell: [i32; 3]) -> Option<(usize, usize)> {
        for (ri, r) in self.routes.iter().enumerate() {
            for (ni, &n) in r.nodes.iter().enumerate() {
                if n == cell {
                    return Some((ri, ni));
                }
            }
        }
        None
    }
}

/// `p` を固定点 `base` に対して軸並行 (水平 or 垂直) になるようスナップする。
/// ドミナント軸 (差が大きい方) を残し、もう一方を base に合わせる。z は base に合わせ、
/// 配線が同一平面に留まるようにする。
fn snap_axis(base: [i32; 3], p: [i32; 3]) -> [i32; 3] {
    if (p[0] - base[0]).abs() >= (p[1] - base[1]).abs() {
        [p[0], base[1], base[2]] // 水平
    } else {
        [base[0], p[1], base[2]] // 垂直
    }
}

/// 中間ノードを、両隣 `prev`/`next` への両セグメントが軸並行に保たれる位置へスナップ。
/// 隣ノードは動かさないので端点がずれない。L 字なら 2 つの角候補のうちカーソルに近い方。
fn snap_corner(prev: [i32; 3], next: [i32; 3], cursor: [i32; 3]) -> [i32; 3] {
    if prev[0] == next[0] {
        [prev[0], cursor[1], prev[2]] // 同じ列: 縦線上をスライド
    } else if prev[1] == next[1] {
        [cursor[0], prev[1], prev[2]] // 同じ行: 横線上をスライド
    } else {
        let c1 = [prev[0], next[1], prev[2]];
        let c2 = [next[0], prev[1], prev[2]];
        let d = |c: [i32; 3]| (c[0] - cursor[0]).abs() + (c[1] - cursor[1]).abs();
        if d(c1) <= d(c2) { c1 } else { c2 }
    }
}

/// スタンプを 90 度時計回りに回転する。左上原点 (非負オフセット) になるよう正規化。
fn rotate_stamp_cw(cells: &[([i32; 2], Cell)]) -> Vec<([i32; 2], Cell)> {
    // (dx, dy) -> (-dy, dx) で 90 度回転し、min を 0 に揃える。
    let mut rotated: Vec<_> = cells.iter().map(|&([dx, dy], c)| ([-dy, dx], c)).collect();
    let minx = rotated.iter().map(|e| e.0[0]).min().unwrap_or(0);
    let miny = rotated.iter().map(|e| e.0[1]).min().unwrap_or(0);
    for e in rotated.iter_mut() {
        e.0[0] -= minx;
        e.0[1] -= miny;
    }
    rotated
}

/// セルの電圧状態を high/low へ揃える (材質は保つ)。Vdd/Vss/Space は変えない。
fn set_voltage(c: Cell, v: VState) -> Cell {
    match c.material() {
        Some(Material::Wire | Material::Nmos | Material::Pmos) => c.with_state(v),
        Some(Material::Power) => match (c, v) {
            (Cell::INSULATOR_LOW | Cell::INSULATOR_HIGH, VState::High) => Cell::INSULATOR_HIGH,
            (Cell::INSULATOR_LOW | Cell::INSULATOR_HIGH, VState::Low) => Cell::INSULATOR_LOW,
            _ => c,
        },
        None => c,
    }
}

impl eframe::App for CmosApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_dropped_files(ui.ctx());
        self.toolbar(ui);
        self.world_view(ui);
        self.cell_editor(ui.ctx());
        self.load_dialog(ui.ctx());

        // 時間ベースで steps/秒 に合わせて進める。
        let now = ui.ctx().input(|i| i.time);
        if self.running {
            let dt = (now - self.last_time).clamp(0.0, 0.1);
            self.step_accum += dt * self.steps_per_sec as f64;
            // 1 フレームあたりのステップ数に上限を設け、暴走を防ぐ。
            let mut budget = 16;
            while self.step_accum >= 1.0 && budget > 0 {
                self.sim.step();
                self.step_accum -= 1.0;
                budget -= 1;
            }
            let period = (1.0 / self.steps_per_sec as f64).clamp(0.001, 1.0);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(period));
        }
        self.last_time = now;
    }
}

impl CmosApp {
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("toolbar")
            .resizable(true)
            .default_size(230.0)
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("cmosworld");
                ui.separator();

                ui.label("Simulation");
                ui.horizontal(|ui| {
                    let run_label = if self.running { "⏸ Stop" } else { "▶ Run" };
                    if ui.button(run_label).clicked() {
                        self.running = !self.running;
                    }
                    if ui.button("⏭ Step").clicked() {
                        self.sim.step();
                    }
                });
                ui.add(
                    egui::Slider::new(&mut self.steps_per_sec, 1.0..=120.0)
                        .text("steps/s")
                        .logarithmic(true),
                );
                ui.label(format!(
                    "Cells: {}  Chunks: {}",
                    self.sim.world().occupied_count(),
                    self.sim.world().chunk_count()
                ));
                ui.separator();

                ui.label("File");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.save_name).desired_width(110.0));
                    if ui.button("Save").clicked() {
                        self.save_world();
                    }
                });
                ui.small("Load: drag & drop a .json");
                if !self.status.is_empty() {
                    ui.small(&self.status);
                }
                ui.separator();

                ui.label("View");
                ui.add(egui::Slider::new(&mut self.cell_px, 2.0..=48.0).text("px/cell"));
                ui.horizontal(|ui| {
                    ui.label("Z:");
                    if ui.button("-").clicked() {
                        self.z -= 1;
                    }
                    ui.monospace(self.z.to_string());
                    if ui.button("+").clicked() {
                        self.z += 1;
                    }
                });
                ui.horizontal(|ui| {
                    let mut on = self.ghost.is_some();
                    if ui.checkbox(&mut on, "Ghost").changed() {
                        // 有効化時は 1 つ下の層を既定にする。
                        self.ghost = on.then(|| self.z - 1);
                    }
                    if let Some(gz) = &mut self.ghost {
                        ui.add(egui::DragValue::new(gz).prefix("z "));
                    }
                });
                ui.separator();

                ui.label("Move");
                if ui.button("Recenter").clicked() {
                    self.view_center = [0.0, 0.0];
                }
                ui.horizontal(|ui| {
                    ui.label("warp:");
                    ui.add(egui::DragValue::new(&mut self.warp[0]).prefix("x "));
                    ui.add(egui::DragValue::new(&mut self.warp[1]).prefix("y "));
                    ui.add(egui::DragValue::new(&mut self.warp[2]).prefix("z "));
                    if ui.button("Go").clicked() {
                        self.view_center = [self.warp[0] as f32 + 0.5, self.warp[1] as f32 + 0.5];
                        self.z = self.warp[2];
                    }
                });
                ui.small("RMB drag: pan / wheel: zoom / PgUp/PgDn: Z");
                ui.separator();

                ui.label("Edit");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tool, Tool::Select, "Select");
                    ui.selectable_value(&mut self.tool, Tool::Paint, "Paint");
                    ui.selectable_value(&mut self.tool, Tool::Wire, "Wire");
                });
                ui.horizontal(|ui| {
                    if ui.button("Undo").clicked() {
                        self.undo_action();
                    }
                    if ui.button("Redo").clicked() {
                        self.redo_action();
                    }
                });
                // クリップボード (copy / stamp 共通)。非空ならゴーストが出て、クリックや
                // Ctrl/Cmd+V で配置できる。
                if !self.clipboard.is_empty() {
                    ui.small(format!("clipboard: {} cells", self.clipboard.len()));
                    ui.small("click or Ctrl/Cmd+V to place");
                    ui.horizontal(|ui| {
                        if ui.button("Rotate (R)").clicked() {
                            self.clipboard = rotate_stamp_cw(&self.clipboard);
                        }
                        if ui.button("Clear (Esc)").clicked() {
                            self.clipboard.clear();
                        }
                    });
                }
                ui.separator();

                if self.tool == Tool::Wire {
                    ui.label("Wire");
                    ui.small("LMB: add node, Enter: finish, Esc: cancel.");
                    ui.small("Drag a node to move it.");
                    ui.add(egui::DragValue::new(&mut self.wire_bits).prefix("new bits ").range(1..=64));
                    ui.horizontal(|ui| {
                        let drafting = self.route_draft.is_some();
                        if ui
                            .add_enabled(drafting, egui::Button::new("Finish"))
                            .clicked()
                        {
                            self.finalize_draft();
                        }
                        if ui
                            .add_enabled(drafting, egui::Button::new("Cancel"))
                            .clicked()
                        {
                            self.route_draft = None;
                        }
                    });
                    if let Some(nodes) = &self.route_draft {
                        ui.small(format!("draft: {} nodes", nodes.len()));
                    }
                    let mut bits_change = None;
                    let mut del_route = None;
                    for (i, r) in self.routes.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("route {i}: {}n {}b", r.nodes.len(), r.bits));
                            if ui.small_button("-").clicked() {
                                bits_change = Some((i, r.bits.saturating_sub(1)));
                            }
                            if ui.small_button("+").clicked() {
                                bits_change = Some((i, r.bits + 1));
                            }
                            if ui.small_button("x").clicked() {
                                del_route = Some(i);
                            }
                        });
                    }
                    if let Some((i, b)) = bits_change {
                        self.set_route_bits(i, b);
                    }
                    if let Some(i) = del_route {
                        self.delete_route(i);
                    }
                } else if self.tool == Tool::Paint {
                    ui.label("Brush (LMB to place)");
                    for &(label, cell) in BRUSHES {
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            ui.painter().rect_filled(rect, 2.0, cell.color());
                            ui.selectable_value(&mut self.brush, cell, label);
                        });
                    }
                } else {
                    ui.label("Selection");
                    if self.selection.is_some() {
                        ui.horizontal(|ui| {
                            if ui.button("Set High").clicked() {
                                self.set_selection_voltage(VState::High);
                            }
                            if ui.button("Set Low").clicked() {
                                self.set_selection_voltage(VState::Low);
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.button("Delete").clicked() {
                                self.delete_selection();
                            }
                            if ui.button("Copy").clicked() {
                                self.copy_selection(ui.ctx());
                            }
                            if ui.button("Cut").clicked() {
                                self.cut_selection(ui.ctx());
                            }
                        });
                    } else {
                        ui.small("LMB drag to select; LMB click to cycle state");
                    }
                }
                ui.separator();

                ui.label("Stamps");
                ui.horizontal(|ui| {
                    ui.label("lib:");
                    ui.text_edit_singleline(&mut self.stamps_file);
                });
                if ui
                    .add_enabled(!self.stamps.is_empty(), egui::Button::new("Save library"))
                    .clicked()
                {
                    self.save_stamps();
                }
                ui.small("Load library: drag & drop its .json");
                ui.horizontal(|ui| {
                    ui.label("name:");
                    ui.text_edit_singleline(&mut self.stamp_name);
                });
                if ui
                    .add_enabled(self.selection.is_some(), egui::Button::new("Save selection"))
                    .clicked()
                {
                    self.save_selection_as_stamp();
                }
                if self.stamps.is_empty() {
                    ui.small("How to: Select a region, type a name, 'Save selection'. Then 'Place' it.");
                }
                let mut use_idx = None;
                let mut del_idx = None;
                for (i, s) in self.stamps.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} ({})", s.name, s.cells.len()));
                        if ui.small_button("Place").clicked() {
                            use_idx = Some(i);
                        }
                        if ui.small_button("x").clicked() {
                            del_idx = Some(i);
                        }
                    });
                }
                if let Some(i) = use_idx {
                    self.use_stamp(i);
                }
                if let Some(i) = del_idx {
                    self.stamps.remove(i);
                }
                ui.separator();

                egui::CollapsingHeader::new("GIF record")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut self.gif_region[0]).prefix("x0 "));
                            ui.add(egui::DragValue::new(&mut self.gif_region[1]).prefix("y0 "));
                        });
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut self.gif_region[2]).prefix("x1 "));
                            ui.add(egui::DragValue::new(&mut self.gif_region[3]).prefix("y1 "));
                        });
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut self.gif_z).prefix("z "));
                            if ui
                                .add_enabled(
                                    self.selection.is_some(),
                                    egui::Button::new("Use selection"),
                                )
                                .clicked()
                                && let Some(sel) = self.selection
                            {
                                self.gif_region =
                                    [sel.min[0], sel.min[1], sel.max[0], sel.max[1]];
                                self.gif_z = sel.z;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut self.gif_frames).prefix("frames "));
                            ui.add(egui::DragValue::new(&mut self.gif_scale).prefix("scale "));
                        });
                        ui.add(egui::DragValue::new(&mut self.gif_delay_ms).prefix("delay-ms "));
                        ui.horizontal(|ui| {
                            ui.label("file:");
                            ui.text_edit_singleline(&mut self.gif_file);
                        });
                        if ui.button("Record GIF").clicked() {
                            self.record_gif();
                        }
                    });
                });
            });
    }

    fn world_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show_inside(ui, |ui| {
            let size = ui.available_size();
            let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
            let viewport = response.rect;

            // キーボード (Z 移動・ショートカット)。
            let mut keys = Keys::default();
            let mut paste_text: Option<String> = None;
            ui.input(|i| {
                if i.key_pressed(Key::PageUp) {
                    self.z += 1;
                }
                if i.key_pressed(Key::PageDown) {
                    self.z -= 1;
                }
                let cmd = i.modifiers.command;
                keys.undo = cmd && i.key_pressed(Key::Z);
                keys.redo = cmd && i.key_pressed(Key::R);
                keys.delete = i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace);
                keys.cancel = i.key_pressed(Key::Escape);
                keys.rotate = !cmd && i.key_pressed(Key::R); // R 単体 (Cmd+R は redo)。
                keys.finish = i.key_pressed(Key::Enter);
                // Cmd/Ctrl+C/X/V は egui がクリップボードイベントに変換するため、
                // key_pressed では拾えない。イベントで判定する。
                for ev in &i.events {
                    match ev {
                        egui::Event::Copy => keys.copy = true,
                        egui::Event::Cut => keys.cut = true,
                        egui::Event::Paste(t) => paste_text = Some(t.clone()),
                        _ => {}
                    }
                }
            });

            // ズーム (ホバー中のホイール)。
            if response.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    self.cell_px = (self.cell_px * (1.0 + scroll * 0.001)).clamp(2.0, 48.0);
                }
            }

            self.hover_cell = response.hover_pos().map(|p| self.screen_to_cell(viewport, p));

            // 右ボタン: ドラッグ=パン。クリックは貼り付け待ち(クリップボード非空)なら解除、
            // そうでなければセル情報編集。
            if response.dragged_by(PointerButton::Secondary) {
                let d = response.drag_delta();
                self.view_center[0] -= d.x / self.cell_px;
                self.view_center[1] -= d.y / self.cell_px;
            }
            if response.clicked_by(PointerButton::Secondary) {
                if !self.clipboard.is_empty() {
                    self.clipboard.clear();
                } else if let Some(p) = response.interact_pointer_pos() {
                    self.edit_target = Some(self.screen_to_cell(viewport, p));
                }
            }

            // Esc で作成中の配線・クリップボード(ゴースト)を解除。
            if keys.cancel {
                self.route_draft = None;
                self.clipboard.clear();
            }
            // R でクリップボード(貼り付け対象)を回転。
            if keys.rotate && !self.clipboard.is_empty() {
                self.clipboard = rotate_stamp_cw(&self.clipboard);
            }
            // Enter で作成中の配線を確定。
            if keys.finish {
                self.finalize_draft();
            }

            // 貼り付け待ち(クリップボード非空)なら左クリックで配置 (ツール処理より優先)。
            if !self.clipboard.is_empty() {
                if response.clicked() {
                    self.paste();
                }
            } else {
                self.handle_tool_input(&response, viewport);
            }

            // ショートカット適用。
            if keys.undo {
                self.undo_action();
            }
            if keys.redo {
                self.redo_action();
            }
            if keys.copy {
                self.copy_selection(ui.ctx());
            }
            if keys.cut {
                self.cut_selection(ui.ctx());
            }
            if let Some(text) = paste_text {
                self.paste_text(&text);
            }
            if keys.delete {
                self.delete_selection();
            }

            // 描画。
            self.paint_world(&painter, viewport);
            self.paint_selection(&painter, viewport);
            self.paint_paste_preview(&painter, viewport);
            self.paint_routes(&painter, viewport);

            if let Some(c) = self.hover_cell {
                painter.text(
                    viewport.left_top() + vec2(6.0, 6.0),
                    egui::Align2::LEFT_TOP,
                    format!("({}, {}, {})", c[0], c[1], c[2]),
                    egui::FontId::monospace(13.0),
                    Color32::from_rgb(220, 220, 220),
                );
            }
        });
    }

    /// Select / Paint ツールでの左ボタン処理。
    fn handle_tool_input(&mut self, response: &egui::Response, viewport: Rect) {
        match self.tool {
            Tool::Select => {
                if response.drag_started_by(PointerButton::Primary)
                    && let Some(p) = response.interact_pointer_pos()
                {
                    self.sel_drag_start = Some(self.screen_to_cell(viewport, p));
                }
                if response.dragged_by(PointerButton::Primary)
                    && let (Some(start), Some(p)) =
                        (self.sel_drag_start, response.interact_pointer_pos())
                {
                    let cur = self.screen_to_cell(viewport, p);
                    self.selection = Some(Selection {
                        min: [start[0].min(cur[0]), start[1].min(cur[1])],
                        max: [start[0].max(cur[0]), start[1].max(cur[1])],
                        z: self.z,
                    });
                }
                if response.drag_stopped_by(PointerButton::Primary) {
                    self.sel_drag_start = None;
                }
                if response.clicked()
                    && let Some(p) = response.interact_pointer_pos()
                {
                    let pos = self.screen_to_cell(viewport, p);
                    self.cycle_at(pos);
                    self.selection = None;
                }
            }
            Tool::Paint => {
                if response.clicked()
                    && let Some(p) = response.interact_pointer_pos()
                {
                    let pos = self.screen_to_cell(viewport, p);
                    self.apply_edit(vec![(pos, self.brush)]);
                }
                if response.dragged_by(PointerButton::Primary)
                    && let Some(p) = response.interact_pointer_pos()
                {
                    let pos = self.screen_to_cell(viewport, p);
                    self.paint_into_stroke(pos);
                }
                if response.drag_stopped_by(PointerButton::Primary) {
                    self.commit_stroke();
                }
            }
            Tool::Wire => {
                // 作成中でないときだけ既存ノードをドラッグで掴む。掴んだ時点で undo 用に
                // routes をスナップショットしておく。
                if self.route_draft.is_none()
                    && response.drag_started_by(PointerButton::Primary)
                    && let Some(p) = response.interact_pointer_pos()
                {
                    let cell = self.screen_to_cell(viewport, p);
                    if let Some(hit) = self.find_node_at(cell) {
                        self.dragging_node = Some(hit);
                        self.route_drag_before = Some(self.routes.clone());
                    }
                }
                // ドラッグ中はノード座標だけ更新 (オーバーレイが追従)。world への反映は離した時。
                // 隣接セグメントが軸並行 (90°) に保たれるようスナップする。
                if response.dragged_by(PointerButton::Primary)
                    && let Some((ri, ni)) = self.dragging_node
                    && let Some(p) = response.interact_pointer_pos()
                {
                    let cursor = self.screen_to_cell(viewport, p);
                    let nodes = &self.routes[ri].nodes;
                    let prev = (ni > 0).then(|| nodes[ni - 1]);
                    let next = (ni + 1 < nodes.len()).then(|| nodes[ni + 1]);
                    let snapped = match (prev, next) {
                        (Some(a), Some(b)) => snap_corner(a, b, cursor),
                        (Some(a), None) | (None, Some(a)) => snap_axis(a, cursor),
                        (None, None) => cursor,
                    };
                    self.routes[ri].nodes[ni] = snapped;
                }
                // 離したら world に反映し、1 アクションとして undo に積む。
                if response.drag_stopped_by(PointerButton::Primary)
                    && let Some((ri, ni)) = self.dragging_node.take()
                    && let Some(before) = self.route_drag_before.take()
                {
                    let moved = before
                        .get(ri)
                        .map(|r| r.nodes[ni] != self.routes[ri].nodes[ni])
                        .unwrap_or(false);
                    if moved {
                        let mut rec = Vec::new();
                        self.apply_route_rec(ri, &mut rec);
                        let after = self.routes.clone();
                        self.push_route_action(rec, before, after);
                    }
                }
                // クリックでノードを追加 (作成開始 or 追加)。ドラッグでは発火しない。
                // 2 個目以降は直前ノードから軸並行 (90°) になるようスナップする。
                if response.clicked()
                    && let Some(p) = response.interact_pointer_pos()
                {
                    let cell = self.screen_to_cell(viewport, p);
                    match &mut self.route_draft {
                        Some(nodes) => {
                            let last = *nodes.last().expect("draft has at least one node");
                            nodes.push(snap_axis(last, cell));
                        }
                        None => self.route_draft = Some(vec![cell]),
                    }
                }
            }
        }
    }

    /// 相対セル群をカーソル位置 (anchor) に半透明ゴーストとして描く。
    fn paint_ghost_cells(
        &self,
        painter: &egui::Painter,
        viewport: Rect,
        cells: &[([i32; 2], Cell)],
        anchor: [i32; 3],
        alpha: u8,
    ) {
        let (px, vc, center) = (self.cell_px, self.view_center, viewport.center());
        for &([dx, dy], c) in cells {
            let min = pos2(
                center.x + ((anchor[0] + dx) as f32 - vc[0]) * px,
                center.y + ((anchor[1] + dy) as f32 - vc[1]) * px,
            );
            let col = c.color();
            let ghost = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), alpha);
            painter.rect_filled(Rect::from_min_size(min, vec2(px, px)), 0.0, ghost);
        }
    }

    /// 貼り付け待ちのゴースト: クリップボードが非空なら、カーソル位置に表示。
    fn paint_paste_preview(&self, painter: &egui::Painter, viewport: Rect) {
        if let Some(anchor) = self.hover_cell
            && !self.clipboard.is_empty()
        {
            self.paint_ghost_cells(painter, viewport, &self.clipboard, anchor, 120);
        }
    }

    fn paint_world(&self, painter: &egui::Painter, viewport: Rect) {
        painter.rect_filled(viewport, 0.0, Cell::SPACE.color());

        let (wx0, wy0) = self.screen_to_world(viewport, viewport.min.x, viewport.min.y);
        let (wx1, wy1) = self.screen_to_world(viewport, viewport.max.x, viewport.max.y);
        let x0 = wx0.floor() as i32;
        let y0 = wy0.floor() as i32;
        let x1 = wx1.ceil() as i32;
        let y1 = wy1.ceil() as i32;

        let (z, px, vc, center) = (self.z, self.cell_px, self.view_center, viewport.center());
        let screen_min = |p: [i32; 3]| {
            pos2(
                center.x + (p[0] as f32 - vc[0]) * px,
                center.y + (p[1] as f32 - vc[1]) * px,
            )
        };
        let in_view = |p: [i32; 3]| p[0] >= x0 && p[0] <= x1 && p[1] >= y0 && p[1] <= y1;

        // ゴースト層 (別 Z) を半透明で先に描く。現在層がこの上に重なる。
        if let Some(gz) = self.ghost
            && gz != z
        {
            self.sim.world().for_each_occupied(|p, cell| {
                if p[2] != gz || !in_view(p) {
                    return;
                }
                let c = cell.color();
                let ghost = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 70);
                painter.rect_filled(Rect::from_min_size(screen_min(p), vec2(px, px)), 0.0, ghost);
            });
        }

        // 現在の Z スライス。
        self.sim.world().for_each_occupied(|p, cell| {
            if p[2] != z || !in_view(p) {
                return;
            }
            painter.rect_filled(
                Rect::from_min_size(screen_min(p), vec2(px, px)),
                0.0,
                cell.color(),
            );
        });

        if px >= GRID_MIN_PX {
            let stroke = Stroke::new(1.0, Color32::from_gray(60));
            for x in x0..=x1 {
                let sx = self.world_to_screen(viewport, x as f32, 0.0).x;
                painter.line_segment([pos2(sx, viewport.min.y), pos2(sx, viewport.max.y)], stroke);
            }
            for y in y0..=y1 {
                let sy = self.world_to_screen(viewport, 0.0, y as f32).y;
                painter.line_segment([pos2(viewport.min.x, sy), pos2(viewport.max.x, sy)], stroke);
            }
        }
    }

    fn paint_selection(&self, painter: &egui::Painter, viewport: Rect) {
        let Some(sel) = self.selection else { return };
        if sel.z != self.z {
            return;
        }
        let min = self.world_to_screen(viewport, sel.min[0] as f32, sel.min[1] as f32);
        let max =
            self.world_to_screen(viewport, (sel.max[0] + 1) as f32, (sel.max[1] + 1) as f32);
        let rect = Rect::from_min_max(min, max);
        painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(120, 170, 255, 40));
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.5, Color32::from_rgb(120, 170, 255)),
            egui::StrokeKind::Inside,
        );
    }

    /// 配線ノードと折れ線、作成中ドラフトを描く。
    fn paint_routes(&self, painter: &egui::Painter, viewport: Rect) {
        let center = |p: [i32; 3]| self.world_to_screen(viewport, p[0] as f32 + 0.5, p[1] as f32 + 0.5);
        let r = (self.cell_px * 0.22).max(3.0);
        let seg_color = Color32::from_rgb(0, 210, 210);
        let node_fill = Color32::from_rgb(240, 240, 240);

        for route in &self.routes {
            for seg in route.nodes.windows(2) {
                painter.line_segment([center(seg[0]), center(seg[1])], Stroke::new(2.0, seg_color));
            }
            for &n in &route.nodes {
                let fill = if n[2] == self.z {
                    node_fill
                } else {
                    Color32::from_gray(120)
                };
                painter.circle_filled(center(n), r, fill);
                painter.circle_stroke(center(n), r, Stroke::new(1.0, seg_color));
            }
        }

        if let Some(nodes) = &self.route_draft {
            let draft = Color32::from_rgb(240, 220, 0);
            for seg in nodes.windows(2) {
                painter.line_segment([center(seg[0]), center(seg[1])], Stroke::new(2.0, draft));
            }
            // ラバーバンドは配置先 (軸並行スナップ後) を示す。
            if let (Some(&last), Some(hover)) = (nodes.last(), self.hover_cell) {
                painter.line_segment([center(last), center(snap_axis(last, hover))], Stroke::new(1.0, draft));
            }
            for &n in nodes {
                painter.circle_filled(center(n), r, draft);
            }
        }
    }

    fn cell_editor(&mut self, ctx: &egui::Context) {
        let Some(pos) = self.edit_target else { return };
        let mut open = true;
        let mut chosen: Option<Cell> = None;

        egui::Window::new("Cell editor")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                let cur = self.sim.world().get(pos);
                ui.label(format!("pos: ({}, {}, {})", pos[0], pos[1], pos[2]));
                ui.label(format!("current: {}", cur.name()));
                ui.separator();
                ui.label("Set to:");
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for &cell in Cell::ALL.iter() {
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            ui.painter().rect_filled(rect, 2.0, cell.color());
                            if ui
                                .selectable_label(cur == cell, cell.name())
                                .clicked()
                            {
                                chosen = Some(cell);
                            }
                        });
                    }
                });
            });

        if let Some(cell) = chosen {
            self.apply_edit(vec![(pos, cell)]);
        }
        if !open {
            self.edit_target = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut v: Vec<([i32; 2], Cell)>) -> Vec<([i32; 2], Cell)> {
        v.sort_by_key(|e| (e.0[0], e.0[1], e.1.raw()));
        v
    }

    #[test]
    fn rotate_horizontal_line_becomes_vertical() {
        let line = vec![
            ([0, 0], Cell::WIRE_LOW),
            ([1, 0], Cell::WIRE_LOW),
            ([2, 0], Cell::WIRE_LOW),
        ];
        let rotated = rotate_stamp_cw(&line);
        let expected = vec![
            ([0, 0], Cell::WIRE_LOW),
            ([0, 1], Cell::WIRE_LOW),
            ([0, 2], Cell::WIRE_LOW),
        ];
        assert_eq!(sorted(rotated), sorted(expected));
    }

    #[test]
    fn default_stamps_loads_stdcell() {
        // 埋め込んだ stdcell.json が正しくパースされ、起動時のスタンプになる。
        assert!(!default_stamps().is_empty(), "stdcell.json should load");
    }

    #[test]
    fn four_rotations_restore_shape() {
        let shape = vec![
            ([0, 0], Cell::VDD),
            ([0, 1], Cell::WIRE_HIGH),
            ([1, 1], Cell::NMOS_LOW),
        ];
        let mut r = shape.clone();
        for _ in 0..4 {
            r = rotate_stamp_cw(&r);
        }
        assert_eq!(sorted(r), sorted(shape));
    }
}

/// 1 フレームで押されたショートカットキー。
#[derive(Default)]
struct Keys {
    undo: bool,
    redo: bool,
    copy: bool,
    cut: bool,
    delete: bool,
    cancel: bool,
    rotate: bool,
    finish: bool,
}
