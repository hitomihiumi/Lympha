//! Dump the procedural placeholder atlas to a PNG file so it can be edited by
//! hand and shipped as `assets/textures/atlas.png`.
//!
//! Usage: cargo run -p lympha-render --example dump_atlas -- <output.png>

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "assets/textures/atlas.png".to_string());
    let atlas = lympha_render::atlas::placeholder_atlas();
    let image = image::RgbaImage::from_raw(
        lympha_render::atlas::ATLAS_PX,
        lympha_render::atlas::ATLAS_PX,
        atlas,
    )
    .ok_or("atlas buffer has the wrong size")?;
    if let Some(parent) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(parent)?;
    }
    image.save(&path)?;
    println!("atlas written to {path}");
    Ok(())
}
