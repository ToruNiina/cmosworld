//! cmosworld: cmos の動作を模した cellular automaton シミュレーター。
//!
//! クレートは native / web の両ターゲットでビルドできる。プラットフォーム非依存の
//! コアロジック (cell / world / sim) と、egui ベースの GUI (app) からなる。

pub mod app;
pub mod cell;
pub mod fileio;
pub mod gifenc;
pub mod io;
pub mod routing;
pub mod sim;
pub mod world;

pub use app::CmosApp;
pub use cell::{Cell, Material, VState};
pub use io::SaveData;
pub use sim::Simulator;
pub use world::{World, Pos};
