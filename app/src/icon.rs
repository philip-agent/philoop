pub const SIZE: u32 = 64;

pub fn pixels() -> Vec<u8> {
    let mut pixels = Vec::new();
    for y in 0..SIZE as i32 {
        for x in 0..SIZE as i32 {
            let corner = (x - x.clamp(13, 50)).pow(2) + (y - y.clamp(13, 50)).pow(2);
            let mut color = if corner > 169 {
                [0; 4]
            } else {
                [32, 33, 37, 255]
            };
            for (i, (top, bottom)) in [(24, 40), (15, 47), (8, 56), (24, 49), (11, 47)]
                .into_iter()
                .enumerate()
            {
                let dx = x - (12 + i as i32 * 10);
                let dy = y - y.clamp(top + 3, bottom - 3);
                if dx * dx + dy * dy <= 10 {
                    color = [255, 121, 82, 255];
                }
            }
            pixels.extend_from_slice(&color);
        }
    }
    pixels
}
