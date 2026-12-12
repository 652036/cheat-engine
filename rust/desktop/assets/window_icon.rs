//! Original focus-bracket mark shared by the running desktop window and the
//! Windows resource compiler. Generated in memory, with no image dependencies.
const BLUE: [u8; 3] = [16, 86, 165];
const CYAN: [u8; 3] = [133, 235, 242];

pub fn rgba(side: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0u32; 3];
            let mut samples = 0u32;
            // Supersample the corners and the three vertical bars so small
            // taskbar sizes stay crisp at intermediate display scales.
            for dy in 0..4 {
                for dx in 0..4 {
                    let coord = |n: u32, k: u32| {
                        (((n * 4 + k) as f32 + 0.5) * 8. / side as f32 - 16.).abs()
                    };
                    let u = coord(x, dx);
                    let v = coord(y, dy);
                    if (u - 10.).max(0.).powi(2) + (v - 10.).max(0.).powi(2) > 36. {
                        continue;
                    }
                    let color = if ((10.0..13.).contains(&u) && (5.0..13.).contains(&v))
                        || ((10.0..13.).contains(&v) && (5.0..13.).contains(&u))
                    {
                        [255; 3]
                    } else if (u < 2. && v < 7.) || ((4.0..7.).contains(&u) && v < 3.) {
                        CYAN
                    } else {
                        BLUE
                    };
                    for (dst, src) in sum.iter_mut().zip(color) {
                        *dst += u32::from(src);
                    }
                    samples += 1;
                }
            }
            pixels.extend(sum.map(|n| (n / samples.max(1)) as u8));
            pixels.push(((255 * samples + 8) / 16) as u8);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn icon_has_transparency_and_an_opaque_center_at_all_sizes() {
        for side in [16, 24, 32, 48, 64, 128, 256] {
            let pixels = rgba(side);
            assert_eq!(pixels.len(), (4 * side * side) as usize);
            assert_eq!(pixels[3], 0);
            let center = (side * side * 2 + side * 2) as usize;
            assert_eq!(&pixels[center..center + 3], CYAN);
            assert_eq!(pixels[center + 3], 255);
        }
    }
}
