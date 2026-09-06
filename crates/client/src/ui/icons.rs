//! Block icons for the interface.
//!
//! The 64x64 atlas (4x4 tiles of 16 pixels) is uploaded to egui once as a single
//! texture; every icon is that same texture cropped by UV. An icon costs no
//! extra memory.

use egui::load::SizedTexture;
use lympha_mesh::ATLAS_TILES;
use lympha_world::block::{BlockId, BlockRegistry, Face};

/// The atlas texture, uploaded to egui.
pub struct BlockIcons {
    texture: egui::TextureHandle,
}

impl BlockIcons {
    /// Uploads the atlas to egui. `atlas_rgba` is the same buffer the renderer gets.
    ///
    /// Filtering is off (`NEAREST`); otherwise the 16-pixel tiles would smear into
    /// mush when scaled up to slot size.
    pub fn new(ctx: &egui::Context, atlas_rgba: &[u8]) -> Option<Self> {
        let side = lympha_render::atlas::ATLAS_PX as usize;
        if atlas_rgba.len() != side * side * 4 {
            tracing::warn!(
                len = atlas_rgba.len(),
                expected = side * side * 4,
                "atlas has unexpected size, block icons disabled"
            );
            return None;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied([side, side], atlas_rgba);
        let texture = ctx.load_texture("lympha-atlas", image, egui::TextureOptions::NEAREST);
        Some(Self { texture })
    }

    /// One block's image: the side-face tile, which reads better than the top.
    pub fn block(&self, registry: &BlockRegistry, block: u16) -> Option<egui::Image<'static>> {
        if block == 0 || block as usize >= registry.len() {
            return None;
        }
        let tile = registry.texture(BlockId(block), Face::PosX) as u32;
        Some(self.tile(tile))
    }

    /// Image of an arbitrary atlas tile by index.
    pub fn tile(&self, tile: u32) -> egui::Image<'static> {
        let per_side = ATLAS_TILES as f32;
        let step = 1.0 / per_side;
        let column = (tile % ATLAS_TILES) as f32;
        let row = (tile / ATLAS_TILES) as f32;
        let uv = egui::Rect::from_min_size(
            egui::pos2(column * step, row * step),
            egui::vec2(step, step),
        );
        egui::Image::new(SizedTexture::from_handle(&self.texture))
            .uv(uv)
            .texture_options(egui::TextureOptions::NEAREST)
    }
}
