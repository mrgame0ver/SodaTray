use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn render_soda_icon_bgra(size: usize) -> Vec<u8> {
    let mut pixels = vec![0u32; size * size];
    let s = size as f32;
    let scale = s / 32.0;
    let center = (s - 1.0) * 0.5;
    let half = 13.6 * scale;
    let radius = 6.8 * scale;

    // 1. Dark glass squircle background with Soda-mint subtle rim
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            let dx = (fx - center).abs() - (half - radius);
            let dy = (fy - center).abs() - (half - radius);
            let dist = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt()
                + dx.min(0.0).max(dy.min(0.0))
                - radius;

            let alpha = (0.55 - dist).clamp(0.0, 1.0);
            if alpha > 0.0 {
                // Diagonal gradient (deep charcoal -> subtle teal tint)
                let grad = ((fx + fy) / (2.0 * s)).clamp(0.0, 1.0);
                let mut r = 20.0 + 10.0 * (1.0 - grad);
                let mut g = 24.0 + 36.0 * (1.0 - grad);
                let mut b = 30.0 + 34.0 * (1.0 - grad);

                // Crisp rim highlight
                let rim = (1.25 * scale - dist.abs()).clamp(0.0, 1.0) * 0.38;
                r = (r + 30.0 * rim).min(255.0);
                g = (g + 215.0 * rim).min(255.0);
                b = (b + 165.0 * rim).min(255.0);

                let a = (alpha * 255.0) as u32;
                pixels[y * size + x] =
                    (a << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
            }
        }
    }

    // Helper: blend anti-aliased colored pixel
    let blend_px = |pixels: &mut [u32], px: usize, py: usize, sr: f32, sg: f32, sb: f32, cov: f32| {
        if cov <= 0.0 {
            return;
        }
        let dst = pixels[py * size + px];
        let da = ((dst >> 24) & 0xFF) as f32 / 255.0;
        let dr = ((dst >> 16) & 0xFF) as f32;
        let dg = ((dst >> 8) & 0xFF) as f32;
        let db = (dst & 0xFF) as f32;

        let nr = (sr * cov + dr * (1.0 - cov)).clamp(0.0, 255.0) as u32;
        let ng = (sg * cov + dg * (1.0 - cov)).clamp(0.0, 255.0) as u32;
        let nb = (sb * cov + db * (1.0 - cov)).clamp(0.0, 255.0) as u32;
        let na = ((cov + da * (1.0 - cov)).clamp(0.0, 1.0) * 255.0) as u32;
        pixels[py * size + px] = (na << 24) | (nr << 16) | (ng << 8) | nb;
    };

    // 2. Glowing Soda-Mint Vinyl Ring
    let ring_r = 9.3 * scale;
    let ring_th = 1.45 * scale;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 - center;
            let fy = y as f32 - center;
            let d = (fx * fx + fy * fy).sqrt();
            let ring_dist = (d - ring_r).abs();
            let cov = (ring_th + 0.5 - ring_dist).clamp(0.0, 1.0) * 0.92;
            if cov > 0.0 {
                let t = ((x as f32) / s).clamp(0.0, 1.0);
                // Mint green (#00E599) -> Electric cyan (#00C6FF)
                let sr = 0.0 + 18.0 * t;
                let sg = 232.0 - 30.0 * t;
                let sb = 152.0 + 103.0 * t;
                blend_px(&mut pixels, x, y, sr, sg, sb, cov);
            }
        }
    }

    // 3. Crisp Musical Note / Play Symbol inside the vinyl
    // Draw sleek rounded play triangle in center (slightly offset right for optical balance)
    let cx = center + 0.8 * scale;
    let cy = center;
    let tri_r = 4.4 * scale;
    let p0 = (cx - 0.65 * tri_r, cy - 0.85 * tri_r);
    let p1 = (cx - 0.65 * tri_r, cy + 0.85 * tri_r);
    let p2 = (cx + 0.95 * tri_r, cy);

    let edge_dist = |px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32| -> (f32, f32) {
        let vx = bx - ax;
        let vy = by - ay;
        let wx = px - ax;
        let wy = py - ay;
        let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy).max(0.0001)).clamp(0.0, 1.0);
        let dx = px - (ax + t * vx);
        let dy = py - (ay + t * vy);
        let cross = vx * wy - vy * wx;
        ((dx * dx + dy * dy).sqrt(), cross)
    };

    for y in 0..size {
        for x in 0..size {
            let px = x as f32;
            let py = y as f32;
            let (d0, c0) = edge_dist(px, py, p0.0, p0.1, p1.0, p1.1);
            let (d1, c1) = edge_dist(px, py, p1.0, p1.1, p2.0, p2.1);
            let (d2, c2) = edge_dist(px, py, p2.0, p2.1, p0.0, p0.1);
            let inside = (c0 <= 0.0 && c1 <= 0.0 && c2 <= 0.0) || (c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0);
            let min_d = d0.min(d1).min(d2);
            let signed = if inside { -min_d } else { min_d } - 0.45 * scale;
            let cov = (0.5 - signed).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(&mut pixels, x, y, 245.0, 255.0, 250.0, cov);
            }
        }
    }

    // Build bottom-up DIB for ICO
    let mut dib = Vec::new();
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(size as i32).to_le_bytes());
    dib.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    let xor_bytes = (size * size * 4) as u32;
    let mask_row_bytes = ((size + 31) / 32) * 4;
    let and_bytes = (mask_row_bytes * size) as u32;
    dib.extend_from_slice(&(xor_bytes + and_bytes).to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());

    for y in (0..size).rev() {
        for x in 0..size {
            let p = pixels[y * size + x];
            let b = (p & 0xFF) as u8;
            let g = ((p >> 8) & 0xFF) as u8;
            let r = ((p >> 16) & 0xFF) as u8;
            let a = ((p >> 24) & 0xFF) as u8;
            dib.extend_from_slice(&[b, g, r, a]);
        }
    }
    dib.resize(dib.len() + and_bytes as usize, 0u8);
    dib
}

fn ensure_ico_file(ico_path: &Path) {
    if ico_path.exists() {
        return;
    }
    if let Some(parent) = ico_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let sizes = [16usize, 32, 48, 64];
    let images: Vec<Vec<u8>> = sizes.iter().map(|&sz| render_soda_icon_bgra(sz)).collect();

    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(sizes.len() as u16).to_le_bytes());

    let mut offset = 6 + (sizes.len() * 16);
    for (i, &sz) in sizes.iter().enumerate() {
        let data_len = images[i].len();
        ico.push(if sz >= 256 { 0 } else { sz as u8 });
        ico.push(if sz >= 256 { 0 } else { sz as u8 });
        ico.push(0);
        ico.push(0);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(data_len as u32).to_le_bytes());
        ico.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data_len;
    }
    for img in &images {
        ico.extend_from_slice(img);
    }
    let _ = fs::write(ico_path, ico);
}

fn find_msvc_rc() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits_root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits_root) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        for ver in versions {
            let candidate = ver.join("x64").join("rc.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/SodaTray.ico");

    if env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let assets_dir = manifest_dir.join("assets");
    let ico_path = assets_dir.join("SodaTray.ico");
    ensure_ico_file(&ico_path);

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "msvc" {
        let res_out = out_dir.join("app.res");
        let compiled = if let Some(rc_bin) = find_msvc_rc() {
            Command::new(rc_bin)
                .current_dir(&assets_dir)
                .args(["/nologo", "/fo"])
                .arg(&res_out)
                .arg("app.rc")
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        } else {
            Command::new("llvm-rc")
                .current_dir(&assets_dir)
                .arg("/FO")
                .arg(&res_out)
                .arg("app.rc")
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };

        if compiled && res_out.exists() {
            println!("cargo:rustc-link-arg-bins={}", res_out.display());
        }
    } else {
        let obj_out = out_dir.join("app_res.o");
        let windres_ok = ["windres", "x86_64-w64-mingw32-windres"]
            .iter()
            .any(|tool| {
                Command::new(tool)
                    .current_dir(&assets_dir)
                    .arg("-i")
                    .arg("app.rc")
                    .arg("-O")
                    .arg("coff")
                    .arg("-o")
                    .arg(&obj_out)
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            });

        if windres_ok && obj_out.exists() {
            println!("cargo:rustc-link-arg-bins={}", obj_out.display());
        }
    }
}
