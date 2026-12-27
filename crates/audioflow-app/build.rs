//! Embeds the AudioFlow icon and version info into the Windows executable.
//! The icon is generated here (same design as the tray icon) so no binary
//! assets need to be checked in.

use std::io::Write;

/// RGBA pixels (top-down) of the ◉ logo at `n`×`n`.
fn logo(n: u32) -> Vec<u8> {
    let accent = [94u8, 129, 255];
    let mut px = Vec::with_capacity((n * n * 4) as usize);
    let c = (n as f32 - 1.0) / 2.0;
    let s = n as f32 / 32.0;
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt() / s;
            let outer = (15.5 - d).clamp(0.0, 1.0);
            let inner = (6.0 - d).clamp(0.0, 1.0);
            let ring = (d - 10.0).clamp(0.0, 1.0) * outer;
            let (r, g, b) = if inner > 0.0 {
                (255, 255, 255)
            } else {
                (accent[0], accent[1], accent[2])
            };
            px.extend_from_slice(&[r, g, b, (inner.max(ring) * 255.0) as u8]);
        }
    }
    px
}

/// Classic BMP-based multi-size .ico (32 bpp with alpha).
fn ico(sizes: &[u32]) -> Vec<u8> {
    let mut images = Vec::new();
    for &n in sizes {
        let rgba = logo(n);
        let mut img = Vec::new();
        // BITMAPINFOHEADER: height is doubled (XOR + AND masks).
        img.extend_from_slice(&40u32.to_le_bytes());
        img.extend_from_slice(&(n as i32).to_le_bytes());
        img.extend_from_slice(&((n * 2) as i32).to_le_bytes());
        img.extend_from_slice(&1u16.to_le_bytes());
        img.extend_from_slice(&32u16.to_le_bytes());
        img.extend_from_slice(&[0u8; 24]);
        for y in (0..n).rev() {
            for x in 0..n {
                let i = ((y * n + x) * 4) as usize;
                img.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        let mask_row = n.div_ceil(32) * 4;
        img.extend(std::iter::repeat_n(0u8, (mask_row * n) as usize));
        images.push((n, img));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (n, img) in &images {
        let dim = if *n >= 256 { 0 } else { *n as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for (_, img) in images {
        out.extend_from_slice(&img);
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let ico_path = out.join("audioflow.ico");
    std::fs::write(&ico_path, ico(&[16, 24, 32, 48, 64, 128, 256])).expect("write ico");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let parts: Vec<u32> = version.split('.').filter_map(|p| p.parse().ok()).collect();
    let v = |i: usize| parts.get(i).copied().unwrap_or(0);
    let rc_path = out.join("audioflow.rc");
    let mut rc = std::fs::File::create(&rc_path).expect("rc");
    writeln!(
        rc,
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040A04B0"
    BEGIN
      VALUE "CompanyName", "AudioFlow"
      VALUE "FileDescription", "AudioFlow - mezclador de audio"
      VALUE "FileVersion", "{version}"
      VALUE "ProductName", "AudioFlow"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "audioflow.exe"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x040A, 1200
  END
END"#,
        ico = ico_path.display().to_string().replace('\\', "\\\\"),
        a = v(0),
        b = v(1),
        c = v(2),
    )
    .expect("write rc");
    drop(rc);
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .expect("embed resources");
}
