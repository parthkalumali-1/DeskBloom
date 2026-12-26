use std::{env, fs, path::PathBuf};

/// Sizes Windows asks for between 100% and 400% scaling, as supplied exports.
const ICON_SIZES: [u32; 14] = [16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256];

/// Pack the supplied icon exports into the .ico used by both programs and Setup.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let brand = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../../assets/brand");
    let mut directory = ico::IconDir::new(ico::ResourceType::Icon);
    for size in ICON_SIZES {
        let source = brand.join(format!("icons/{size}.png"));
        println!("cargo:rerun-if-changed={}", source.display());
        let image = ico::IconImage::read_png(fs::File::open(&source)?)?;
        if (image.width(), image.height()) != (size, size) {
            return Err(format!("{} is not {size} pixels wide and high", source.display()).into());
        }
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
