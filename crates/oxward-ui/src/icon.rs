//! Oxward's icon, drawn in code: a ring that fades from light blue at the
//! top left to deep blue at the bottom right, on a dark rounded square. A
//! placeholder until there is a real one, and it needs no image decoder.

use eframe::egui::IconData;

const BACKGROUND: [f32; 3] = [0x1c as f32, 0x26 as f32, 0x2e as f32];
const RING_LIGHT: [f32; 3] = [0x5a as f32, 0xb4 as f32, 0xd6 as f32];
const RING_DARK: [f32; 3] = [0x1e as f32, 0x5f as f32, 0x9e as f32];

/// The icon for the window's title bar and taskbar button.
pub fn window_icon() -> IconData {
    let size = 64;
    IconData {
        rgba: rgba(size),
        width: size,
        height: size,
    }
}

/// `size` × `size` pixels, RGBA with straight alpha.
pub fn rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let half = s / 2.0;
    let corner = s * 0.22;
    let ring_radius = s * 0.27;
    let ring_width = s * 0.1;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5 - half, y as f32 + 0.5 - half);
            // Signed distance to the rounded square's edge (negative inside).
            let qx = px.abs() - (half - corner);
            let qy = py.abs() - (half - corner);
            let square = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner;
            let alpha = (0.5 - square).clamp(0.0, 1.0);
            let ring =
                (ring_width / 2.0 + 0.5 - (px.hypot(py) - ring_radius).abs()).clamp(0.0, 1.0);
            // 0 at the ring's top-left edge, 1 at its bottom-right edge,
            // smoothed so the two blues blend without a visible band.
            let along = (px + py) / std::f32::consts::SQRT_2;
            let t = ((along / (ring_radius + ring_width / 2.0) + 1.0) / 2.0).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            for channel in 0..3 {
                let color = RING_LIGHT[channel] + (RING_DARK[channel] - RING_LIGHT[channel]) * t;
                let value = BACKGROUND[channel] + (color - BACKGROUND[channel]) * ring;
                out.push(value.round() as u8);
            }
            out.push((alpha * 255.0).round() as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_a_pixel_for_every_position_and_clear_corners() {
        let icon = rgba(32);
        assert_eq!(icon.len(), 32 * 32 * 4);
        // The top-left corner is outside the rounded square.
        assert_eq!(icon[3], 0);
        // The middle of the left edge is inside it.
        let row = 16 * 32 * 4;
        assert_eq!(icon[row + 3], 255);
    }
}
