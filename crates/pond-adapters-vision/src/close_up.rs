//! The close-up a parcel candidate is judged from.
//!
//! On the Jetson the picture model was shown the whole 640×360 frame with "look at x 0.42 to
//! 0.52" and answered "no visible parcel in specified area" about a cardboard box that was
//! there. A small model reads a crop far better than coordinates, so the candidate's box, with a
//! margin round it and scaled up, is what it is shown.

use anyhow::{Context, Result};
use chrono::Utc;
use image::imageops::FilterType;
use pond_core::user_data::domain::vision::{FractionBox, Frame};

use crate::jpeg_decode::decode_rgb;
use crate::snapshot::frame_to_jpeg_bytes;

/// Margin added on each side, as a share of the box's own width or height.
const MARGIN: f32 = 0.5;
/// The close-up's short side is scaled up to at least this many pixels.
const MIN_SIDE: u32 = 256;

/// The close-up of `bbox` in `jpeg`, and where the candidate sits inside it.
pub fn close_up(jpeg: &[u8], bbox: FractionBox) -> Result<(Vec<u8>, FractionBox)> {
    let frame = decode_rgb(jpeg, Utc::now())?;
    let (fw, fh) = (frame.width as f32, frame.height as f32);
    let image = image::RgbImage::from_raw(frame.width, frame.height, frame.rgb)
        .context("the frame's pixels do not fill it")?;
    let px = |v: f32, size: f32| (v.clamp(0.0, 1.0) * size).round() as u32;
    let x0 = px(bbox.x - bbox.w * MARGIN, fw);
    let y0 = px(bbox.y - bbox.h * MARGIN, fh);
    let x1 = px(bbox.x + bbox.w * (1.0 + MARGIN), fw).max(x0 + 1);
    let y1 = px(bbox.y + bbox.h * (1.0 + MARGIN), fh).max(y0 + 1);
    let (w, h) = (x1 - x0, y1 - y0);
    let crop = image::imageops::crop_imm(&image, x0, y0, w, h).to_image();
    let scale = (MIN_SIDE as f32 / w.min(h) as f32).max(1.0);
    let crop = if scale > 1.0 {
        let (sw, sh) = (
            (w as f32 * scale).round() as u32,
            (h as f32 * scale).round() as u32,
        );
        image::imageops::resize(&crop, sw, sh, FilterType::Triangle)
    } else {
        crop
    };
    let (cw, ch) = crop.dimensions();
    let bytes = frame_to_jpeg_bytes(&Frame {
        width: cw,
        height: ch,
        rgb: crop.into_raw(),
        captured_at: frame.captured_at,
    })?;
    let inside = FractionBox {
        x: (bbox.x * fw - x0 as f32) / w as f32,
        y: (bbox.y * fh - y0 as f32) / h as f32,
        w: bbox.w * fw / w as f32,
        h: bbox.h * fh / h as f32,
    };
    Ok((bytes, inside))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey 640×360 frame with a red block over `bbox`, as a JPEG.
    fn frame_with_block(bbox: FractionBox) -> Vec<u8> {
        let (w, h) = (640u32, 360u32);
        let mut rgb = vec![128u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                if fx >= bbox.x && fx < bbox.x + bbox.w && fy >= bbox.y && fy < bbox.y + bbox.h {
                    let i = ((y * w + x) * 3) as usize;
                    rgb[i..i + 3].copy_from_slice(&[220, 30, 30]);
                }
            }
        }
        frame_to_jpeg_bytes(&Frame {
            width: w,
            height: h,
            rgb,
            captured_at: Utc::now(),
        })
        .unwrap()
    }

    #[test]
    fn a_small_candidate_is_shown_close_up_with_itself_in_the_middle() {
        let bbox = FractionBox {
            x: 0.42,
            y: 0.73,
            w: 0.08,
            h: 0.1,
        };
        let (bytes, inside) = close_up(&frame_with_block(bbox), bbox).unwrap();
        let shown = decode_rgb(&bytes, Utc::now()).unwrap();
        assert!(
            shown.width.min(shown.height) >= MIN_SIDE,
            "{}x{}",
            shown.width,
            shown.height
        );
        let (cx, cy) = (inside.x + inside.w / 2.0, inside.y + inside.h / 2.0);
        assert!(
            (cx - 0.5).abs() < 0.05 && (cy - 0.5).abs() < 0.05,
            "{inside:?}"
        );
        let mid = ((shown.height / 2 * shown.width + shown.width / 2) * 3) as usize;
        assert!(
            shown.rgb[mid] > 180 && shown.rgb[mid + 1] < 90,
            "the block is in the middle"
        );
    }

    #[test]
    fn a_candidate_at_the_edge_is_cropped_inside_the_frame() {
        let bbox = FractionBox {
            x: 0.9,
            y: 0.85,
            w: 0.1,
            h: 0.15,
        };
        let (bytes, inside) = close_up(&frame_with_block(bbox), bbox).unwrap();
        assert!(decode_rgb(&bytes, Utc::now()).is_ok());
        assert!(
            inside.x + inside.w <= 1.0 + 1e-4 && inside.y + inside.h <= 1.0 + 1e-4,
            "{inside:?}"
        );
    }
}
