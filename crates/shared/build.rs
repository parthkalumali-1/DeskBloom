use std::{env, fs, io::Cursor, path::PathBuf};

const PLATINUM: &str = r##"<defs>
  <linearGradient id="platinum" x1="0" y1="0" x2="1" y2="1">
    <stop stop-color="#F8FAFC"/>
    <stop offset="1" stop-color="#B9C2D0"/>
  </linearGradient>
</defs>"##;
const ACCENT: &str = r##"<circle cx="16.7" cy="8.1" r="1.25" fill="#4DE1C1"/>"##;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let brand = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../../assets/brand");
    let source = brand.join("deskbloom_mark.svg");
    println!("cargo:rerun-if-changed={}", source.display());
    let mark = fs::read_to_string(source)?;
    let start = mark.find('>').ok_or("Missing SVG root")? + 1;
    let end = mark.rfind("</svg>").ok_or("Missing SVG end tag")?;
    let source_paths = mark[start..end].trim();
    let platinum_paths = source_paths.replace("#F8FAFC", "url(#platinum)");
    let badge = r##"<rect x=".55" y=".55" width="22.9" height="22.9" rx="5.25" fill="#0B0B11" stroke="#484451" stroke-width=".7"/>
<rect x="1.2" y="1.2" width="21.6" height="21.6" rx="4.65" fill="none" stroke="#26242E" stroke-width=".5"/>"##;
    let app_svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
{PLATINUM}{badge}<g>{platinum_paths}{ACCENT}</g></svg>"#
    );
    let app_tree = resvg::usvg::Tree::from_str(&app_svg, &resvg::usvg::Options::default())?;
    let tray_outline = source_paths
        .replace("#F8FAFC", "#111019")
        .replace("stroke-width=\"1.85\"", "stroke-width=\"3.3\"");
    let tray_svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
{PLATINUM}<g>{tray_outline}{platinum_paths}{ACCENT}</g></svg>"#
    );
    let tray_tree = resvg::usvg::Tree::from_str(&tray_svg, &resvg::usvg::Options::default())?;

    let render = |tree: &resvg::usvg::Tree, size| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).ok_or("Invalid icon size")?;
        let scale = size as f32 / 24.0;
        resvg::render(
            tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        Ok(pixmap.encode_png()?)
    };
    write_if_changed(
        brand.join("deskbloom_logo_512.png"),
        &render(&app_tree, 512)?,
    )?;
    write_if_changed(brand.join("deskbloom_tray.png"), &render(&tray_tree, 32)?)?;
    let mut directory = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16, 24, 32, 48, 64, 256] {
        let image = ico::IconImage::read_png(Cursor::new(render(&app_tree, size)?))?;
        directory.add_entry(ico::IconDirEntry::encode(&image)?);
    }
    let mut icon = Vec::new();
    directory.write(&mut icon)?;
    write_if_changed(brand.join("deskbloom_app.ico"), &icon)?;
    Ok(())
}

fn write_if_changed(path: PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    if fs::read(&path).ok().as_deref() != Some(bytes) {
        fs::write(path, bytes)?;
    }
    Ok(())
}
