fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = match std::env::var("OUT_DIR") {
            Ok(d) => d,
            Err(_) => return,
        };
        let ico_path = std::path::Path::new(&out_dir).join("kokodisplay.ico");
        if std::fs::write(&ico_path, generate_kd_ico_32()).is_ok() {
            if let Some(p) = ico_path.to_str() {
                let mut res = winresource::WindowsResource::new();
                res.set_icon(p);
                let _ = res.compile();
            }
        }
    }
}

fn kd_pixel_at(x: usize, y: usize) -> [u8; 4] {
    let in_bounds = (1..=30).contains(&x) && (1..=30).contains(&y);
    let corner_cut = ((x == 1 || x == 30) && (y <= 2 || y >= 29))
        || ((y == 1 || y == 30) && (x <= 2 || x >= 29));
    if !in_bounds || corner_cut {
        return [0, 0, 0, 0];
    }

    let on_border = x == 1 || x == 30 || y == 1 || y == 30
        || ((x == 2 || x == 29) && (y == 2 || y == 29));

    // Letra K (x: 5..=14, y: 8..=23)
    let k_stem = (5..=7).contains(&x) && (8..=23).contains(&y);
    let k_up = (8..=15).contains(&y) && {
        let cx = 8 + ((15 - y) * 5) / 7;
        (cx..=(cx + 2).min(14)).contains(&x)
    };
    let k_dn = (16..=23).contains(&y) && {
        let cx = 8 + ((y - 16) * 5) / 7;
        (cx..=(cx + 2).min(14)).contains(&x)
    };

    // Letra D (x: 17..=26, y: 8..=23)
    let d_stem = (17..=19).contains(&x) && (8..=23).contains(&y);
    let d_top = (8..=10).contains(&y) && (19..=(if y == 8 { 23 } else { 24 })).contains(&x);
    let d_bot = (21..=23).contains(&y) && (19..=(if y == 23 { 23 } else { 24 })).contains(&x);
    let d_curve = ((y == 10 || y == 21) && (22..=25).contains(&x))
        || ((y == 11 || y == 20) && (23..=26).contains(&x))
        || ((12..=19).contains(&y) && (24..=26).contains(&x));

    if k_stem || k_up || k_dn || d_stem || d_top || d_bot || d_curve {
        [231, 254, 247, 255] // Blanco cálido #F7FEE7
    } else if on_border {
        [96, 140, 101, 255] // Borde musgo claro #658C60
    } else {
        // Fondo verde musgo con sutil degradado vertical (#4B6F48 -> #355034)
        let r = (75 - (y * 22) / 31) as u8;
        let g = (111 - (y * 31) / 31) as u8;
        let b = (72 - (y * 20) / 31) as u8;
        [b, g, r, 255]
    }
}

fn generate_kd_ico_32() -> Vec<u8> {
    let xor_size = 32 * 32 * 4;
    let and_size = 32 * 4;
    let img_size = (40 + xor_size + and_size) as u32;

    let mut out = Vec::with_capacity(22 + img_size as usize);
    // ICONDIR
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    // ICONDIRENTRY
    out.push(32);
    out.push(32);
    out.push(0);
    out.push(0);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&img_size.to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes());
    // BITMAPINFOHEADER
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&32i32.to_le_bytes());
    out.extend_from_slice(&64i32.to_le_bytes()); // 2 * height para XOR + AND
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(xor_size as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);

    // XOR bitmap (bottom-up)
    for y in (0..32).rev() {
        for x in 0..32 {
            out.extend_from_slice(&kd_pixel_at(x, y));
        }
    }
    // AND mask
    out.resize(out.len() + and_size, 0);
    out
}
