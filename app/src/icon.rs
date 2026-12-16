pub const SIZE: u32 = 64;

pub fn pixels(size: u32) -> Vec<u8> {
    // Sample the same mark at window, Finder and Retina resolutions.
    let coordinate = |i: u32| (i as f32 + 0.5) * SIZE as f32 / size as f32 - 0.5;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        let y = coordinate(y);
        for x in 0..size {
            let x = coordinate(x);
            let corner = (x - x.clamp(13., 50.)).powi(2) + (y - y.clamp(13., 50.)).powi(2);
            let mut color = if corner > 169. {
                [0; 4]
            } else {
                [32, 33, 37, 255]
            };
            for (i, (top, bottom)) in [(24, 40), (15, 47), (8, 56), (24, 49), (11, 47)]
                .into_iter()
                .enumerate()
            {
                let dx = x - (12 + i * 10) as f32;
                let dy = y - y.clamp((top + 3) as f32, (bottom - 3) as f32);
                if dx * dx + dy * dy <= 10. {
                    color = [255, 121, 82, 255];
                }
            }
            pixels.extend_from_slice(&color);
        }
    }
    pixels
}
