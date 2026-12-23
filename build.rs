fn main() {
    #[cfg(feature = "desktop")]
    {
        use std::fs;
        fs::create_dir_all("icons").unwrap();
        let mut data = Vec::new();
        for y in 0..128i32 {
            for x in 0..128i32 {
                let h = [15, 32, 48, 23, 38, 14];
                let on = (19..109).contains(&x)
                    && (x - 19) % 15 < 9
                    && (y - 64).abs() < h[((x - 19) / 15) as usize];
                data.extend(if on {
                    [80u8, 234, 184, 255]
                } else {
                    [16, 33, 49, 255]
                });
            }
        }
        let mut bytes = vec![];
        {
            let mut encoder = png::Encoder::new(&mut bytes, 128, 128);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&data)
                .unwrap();
        }
        fs::write("icons/icon.png", &bytes).unwrap();
        let mut ico = vec![0, 0, 1, 0, 1, 0, 128, 128, 0, 0, 1, 0, 32, 0];
        ico.extend((bytes.len() as u32).to_le_bytes());
        ico.extend(22u32.to_le_bytes());
        ico.extend(bytes);
        fs::write("icons/icon.ico", ico).unwrap();
        tauri_build::build()
    }
}
