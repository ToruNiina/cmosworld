//! eframe アプリケーション本体。
//!
//! 左側に作業バー (シミュレーション操作・ブラシ・ズーム)、残りに world の Z スライスを
//! 2D 描画する。現フェーズは描画とナビゲーション (パン/ズーム/Z 移動) と最小限の
//! ブラシ配置まで。選択・undo/redo・save/load などは後続フェーズ。

use crate::cell::Cell;
use crate::sim::Simulator;
use eframe::egui;
use egui::{Color32, Key, PointerButton, Pos2, Rect, Sense, Stroke, pos2};

/// 左クリックで配置できるブラシの一覧。
const BRUSHES: &[(&str, Cell)] = &[
    ("Space (消去)", Cell::SPACE),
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

pub struct CmosApp {
    sim: Simulator,
    /// 表示中の Z スライス。
    z: i32,
    /// 1 セルあたりのピクセル数 (ズーム)。
    cell_px: f32,
    /// ビューポート中心に来る world 座標 (x, y)。
    view_center: [f32; 2],
    /// 自動ステップ実行中か。
    running: bool,
    /// 左クリックで置くセル。
    brush: Cell,
}

impl CmosApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            sim: Simulator::default(),
            z: 0,
            cell_px: 20.0,
            view_center: [0.0, 0.0],
            running: false,
            brush: Cell::WIRE_LOW,
        }
    }

    /// world 座標 → 画面座標。
    fn world_to_screen(&self, viewport: Rect, wx: f32, wy: f32) -> Pos2 {
        let c = viewport.center();
        pos2(
            c.x + (wx - self.view_center[0]) * self.cell_px,
            c.y + (wy - self.view_center[1]) * self.cell_px,
        )
    }

    /// 画面座標 → world 座標 (実数)。
    fn screen_to_world(&self, viewport: Rect, sx: f32, sy: f32) -> (f32, f32) {
        let c = viewport.center();
        (
            self.view_center[0] + (sx - c.x) / self.cell_px,
            self.view_center[1] + (sy - c.y) / self.cell_px,
        )
    }

    /// 画面座標 → セル整数座標 (現在の Z)。
    fn screen_to_cell(&self, viewport: Rect, p: Pos2) -> [i32; 3] {
        let (wx, wy) = self.screen_to_world(viewport, p.x, p.y);
        [wx.floor() as i32, wy.floor() as i32, self.z]
    }
}

impl eframe::App for CmosApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.toolbar(ui);
        self.world_view(ui);

        // 自動実行: 1 フレーム 1 ステップ進め、再描画を要求する。
        if self.running {
            self.sim.step();
            ui.ctx().request_repaint();
        }
    }
}

impl CmosApp {
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("toolbar")
            .resizable(true)
            .default_size(220.0)
            .show_inside(ui, |ui| {
                ui.heading("cmosworld");
                ui.separator();

                ui.label("シミュレーション");
                ui.horizontal(|ui| {
                    let run_label = if self.running { "⏸ 停止" } else { "▶ 実行" };
                    if ui.button(run_label).clicked() {
                        self.running = !self.running;
                    }
                    if ui.button("⏭ ステップ").clicked() {
                        self.sim.step();
                    }
                });
                ui.label(format!("世代: {}", self.sim.generation()));
                ui.label(format!("非Spaceセル: {}", self.sim.world().occupied_count()));
                ui.label(format!("チャンク: {}", self.sim.world().chunk_count()));
                ui.separator();

                ui.label("表示");
                ui.horizontal(|ui| {
                    ui.label("Z:");
                    if ui.button("−").clicked() {
                        self.z -= 1;
                    }
                    ui.monospace(self.z.to_string());
                    if ui.button("＋").clicked() {
                        self.z += 1;
                    }
                });
                ui.add(
                    egui::Slider::new(&mut self.cell_px, 2.0..=48.0)
                        .text("ズーム(px/cell)"),
                );
                if ui.button("原点へ").clicked() {
                    self.view_center = [0.0, 0.0];
                }
                ui.small("右ドラッグ: パン / ホイール: ズーム / PgUp・PgDn: Z");
                ui.separator();

                ui.label("ブラシ (左クリックで配置)");
                for &(label, cell) in BRUSHES {
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                        ui.painter().rect_filled(rect, 2.0, cell.color());
                        ui.selectable_value(&mut self.brush, cell, label);
                    });
                }
            });
    }

    fn world_view(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show_inside(ui, |ui| {
            let size = ui.available_size();
            let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
            let viewport = response.rect;

            // ---- 入力処理 ----
            // Z 移動 (PgUp/PgDn)。
            ui.input(|i| {
                if i.key_pressed(Key::PageUp) {
                    self.z += 1;
                }
                if i.key_pressed(Key::PageDown) {
                    self.z -= 1;
                }
            });

            // ズーム (ホバー中のホイール)。
            if response.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll != 0.0 {
                    self.cell_px = (self.cell_px * (1.0 + scroll * 0.001)).clamp(2.0, 48.0);
                }
            }

            // パン (右ドラッグ)。
            if response.dragged_by(PointerButton::Secondary) {
                let d = response.drag_delta();
                self.view_center[0] -= d.x / self.cell_px;
                self.view_center[1] -= d.y / self.cell_px;
            }

            // ブラシ配置 (左クリック)。
            if response.clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                let cell_pos = self.screen_to_cell(viewport, p);
                self.sim.world_mut().set(cell_pos, self.brush);
            }

            // ---- 描画 ----
            self.paint_world(&painter, viewport);

            // ホバー中セルの座標表示。
            if let Some(p) = response.hover_pos() {
                let c = self.screen_to_cell(viewport, p);
                painter.text(
                    viewport.left_top() + egui::vec2(6.0, 6.0),
                    egui::Align2::LEFT_TOP,
                    format!("({}, {}, {})", c[0], c[1], c[2]),
                    egui::FontId::monospace(13.0),
                    Color32::from_rgb(220, 220, 220),
                );
            }
        });
    }

    fn paint_world(&self, painter: &egui::Painter, viewport: Rect) {
        // 背景 = Space 色で塗りつぶし、非 Space セルだけ上に描く。
        painter.rect_filled(viewport, 0.0, Cell::SPACE.color());

        // 表示範囲のセル整数レンジ。
        let (wx0, wy0) = self.screen_to_world(viewport, viewport.min.x, viewport.min.y);
        let (wx1, wy1) = self.screen_to_world(viewport, viewport.max.x, viewport.max.y);
        let x0 = wx0.floor() as i32;
        let y0 = wy0.floor() as i32;
        let x1 = wx1.ceil() as i32;
        let y1 = wy1.ceil() as i32;

        // 非 Space セル。
        let (z, px, vc) = (self.z, self.cell_px, self.view_center);
        self.sim.world().for_each_occupied(|p, cell| {
            if p[2] != z || p[0] < x0 || p[0] > x1 || p[1] < y0 || p[1] > y1 {
                return;
            }
            let min = pos2(
                viewport.center().x + (p[0] as f32 - vc[0]) * px,
                viewport.center().y + (p[1] as f32 - vc[1]) * px,
            );
            let rect = Rect::from_min_size(min, egui::vec2(px, px));
            painter.rect_filled(rect, 0.0, cell.color());
        });

        // 枠線 (セルが十分大きいときだけ)。
        if px >= GRID_MIN_PX {
            let stroke = Stroke::new(1.0, Color32::from_gray(60));
            for x in x0..=x1 {
                let sx = self.world_to_screen(viewport, x as f32, 0.0).x;
                painter.line_segment(
                    [pos2(sx, viewport.min.y), pos2(sx, viewport.max.y)],
                    stroke,
                );
            }
            for y in y0..=y1 {
                let sy = self.world_to_screen(viewport, 0.0, y as f32).y;
                painter.line_segment(
                    [pos2(viewport.min.x, sy), pos2(viewport.max.x, sy)],
                    stroke,
                );
            }
        }
    }
}
