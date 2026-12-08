// Image "fingerprints" for each card, and how to compare two of them.
//
// No outside API is used: everything is worked out from the image pixels.
// Each card image gets four kinds of fingerprint:
//
//   colour  -> which colours the card uses, and how much of each
//   size    -> the card's shape (width / height), after cutting away
//              the plain background around it
//   design  -> where the lines and edges are and which way they run,
//              in grey only, so the same design in another colour still matches
//   image   -> overall look: a "perceptual hash" plus a 4x4 grid of average
//              colours, so near-copies and variants of a card score highest
//
// Every comparison returns a number from 0.0 (nothing alike) to 1.0 (the same).

use image::{imageops, imageops::FilterType, DynamicImage, GrayImage, RgbImage};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

// Raise this if the fingerprint recipe changes, so old ones can be rebuilt.
pub const FEATURE_VERSION: u32 = 2;

const GRAY_BINS: usize = 4; // black, dark grey, light grey, white
const HUE_BINS: usize = 12; // one per 30 degrees of the colour wheel
const COLOR_BINS: usize = GRAY_BINS + HUE_BINS * 4; // x2 saturation x2 brightness

const GRID: usize = 4; // design and layout look at a 4 x 4 grid of the card
const ORIENT_BINS: usize = 8; // edge directions, 22.5 degrees each
const DESIGN_CELLS_LEN: usize = GRID * GRID * ORIENT_BINS; // 128

#[derive(Clone, Serialize, Deserialize)]
pub struct Features {
    pub version: u32,
    pub width: u32,  // card area in the original image, in pixels
    pub height: u32,
    pub aspect: f32, // width / height of the card area
    pub colors: Vec<f32>,    // colour histogram, adds up to 1
    pub palette: Vec<String>, // up to 4 main colours as "#rrggbb", biggest first
    pub design: Vec<f32>,    // 128 grid values + 8 whole-card values
    pub edge_density: f32,   // how busy the design is, 0..1
    pub phash: u64,
    pub layout: Vec<f32>,    // 4x4 grid of average colours (48 values, 0..1)
}

// ---------- Making a fingerprint ----------

pub fn extract(bytes: &[u8]) -> Result<Features, String> {
    let img = image::load_from_memory(bytes)
        .map_err(|_| "This file isn't an image we can read. Use JPG, PNG, WEBP or GIF.".to_string())?;

    let (orig_w, orig_h) = (img.width(), img.height());
    if orig_w < 32 || orig_h < 32 {
        return Err("The image is too small. Use one at least 32 x 32 pixels.".to_string());
    }

    // Work on a smaller copy: faster, and enough detail for matching
    let rgb = img.thumbnail(512, 512).to_rgb8();
    let card = trim_background(&rgb);
    let card_img = DynamicImage::ImageRgb8(card.clone());

    let scale = orig_w as f32 / rgb.width() as f32;
    let aspect = card.width() as f32 / card.height() as f32;

    let small = card_img.thumbnail(128, 128).to_rgb8();
    let (colors, palette) = color_histogram(&small);

    // 64 x 64 is enough for layout and pattern, and small blur or tilt in a
    // phone photo matters less at this size
    let gray = imageops::resize(&card_img.to_luma8(), 64, 64, FilterType::Triangle);
    let (design, edge_density) = design_descriptor(&gray);

    Ok(Features {
        version: FEATURE_VERSION,
        width: (card.width() as f32 * scale).round() as u32,
        height: (card.height() as f32 * scale).round() as u32,
        aspect,
        colors,
        palette,
        design,
        edge_density,
        phash: perceptual_hash(&card_img),
        layout: color_layout(&card),
    })
}

// Product photos often have a plain white (or other plain) background around
// the card. If the four corners are the same plain colour, cut down to the part
// of the image that differs from it, so the shape and colours are the card's own.
fn trim_background(img: &RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    let corner = |x: u32, y: u32| {
        // average of a 4x4 patch in each corner, to ignore single noisy pixels
        let mut sum = [0u32; 3];
        for dy in 0..4 {
            for dx in 0..4 {
                let p = img.get_pixel((x + dx).min(w - 1), (y + dy).min(h - 1)).0;
                for c in 0..3 {
                    sum[c] += p[c] as u32;
                }
            }
        }
        [sum[0] as i32 / 16, sum[1] as i32 / 16, sum[2] as i32 / 16]
    };
    let corners = [corner(0, 0), corner(w - 4, 0), corner(0, h - 4), corner(w - 4, h - 4)];
    let bg = [
        corners.iter().map(|c| c[0]).sum::<i32>() / 4,
        corners.iter().map(|c| c[1]).sum::<i32>() / 4,
        corners.iter().map(|c| c[2]).sum::<i32>() / 4,
    ];
    let diff = |p: [i32; 3]| (p[0] - bg[0]).abs() + (p[1] - bg[1]).abs() + (p[2] - bg[2]).abs();

    // Corners disagree: the card fills the photo, or the background isn't plain
    if corners.iter().any(|c| diff(*c) > 40) {
        return img.clone();
    }

    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    for (x, y, p) in img.enumerate_pixels() {
        if diff([p[0] as i32, p[1] as i32, p[2] as i32]) > 45 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return img.clone(); // nothing but background
    }
    let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
    // A tiny leftover area is more likely a smudge than the card
    if (bw as u64 * bh as u64) < (w as u64 * h as u64) / 20 || bw < 16 || bh < 16 {
        return img.clone();
    }
    imageops::crop_imm(img, x0, y0, bw, bh).to_image()
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { delta / max };
    (h, s, max)
}

// Counts how much of the card is each colour. Greys/black/white get their own
// bins; real colours are split by hue, strength and brightness. A hue between
// two bins is shared between them, so "orange-red" and "red-orange" still match.
fn color_histogram(img: &RgbImage) -> (Vec<f32>, Vec<String>) {
    let mut hist = vec![0f32; COLOR_BINS];
    // for the palette: total colour and pixel count per (hard) bin
    let mut sums = vec![[0f64; 3]; COLOR_BINS];
    let mut counts = vec![0u32; COLOR_BINS];

    for p in img.pixels() {
        let (h, s, v) = rgb_to_hsv(p[0], p[1], p[2]);
        let hard_bin;
        if s < 0.2 || v < 0.15 {
            let bin = ((v * GRAY_BINS as f32) as usize).min(GRAY_BINS - 1);
            hist[bin] += 1.0;
            hard_bin = bin;
        } else {
            let sb = (s >= 0.55) as usize;
            let vb = (v >= 0.65) as usize;
            let pos = h / (360.0 / HUE_BINS as f32);
            let b0 = pos.floor() as usize % HUE_BINS;
            let b1 = (b0 + 1) % HUE_BINS;
            let t = pos - pos.floor();
            hist[GRAY_BINS + b0 * 4 + sb * 2 + vb] += 1.0 - t;
            hist[GRAY_BINS + b1 * 4 + sb * 2 + vb] += t;
            let nearest = pos.round() as usize % HUE_BINS;
            hard_bin = GRAY_BINS + nearest * 4 + sb * 2 + vb;
        }
        counts[hard_bin] += 1;
        for c in 0..3 {
            sums[hard_bin][c] += p[c] as f64;
        }
    }

    let total: f32 = hist.iter().sum::<f32>().max(1.0);
    hist.iter_mut().for_each(|x| *x /= total);

    let pixels = img.pixels().len().max(1) as f64;
    let mut order: Vec<usize> = (0..COLOR_BINS).filter(|&i| counts[i] > 0).collect();
    order.sort_by(|a, b| counts[*b].cmp(&counts[*a]));
    let palette = order
        .into_iter()
        .filter(|&i| counts[i] as f64 / pixels >= 0.04)
        .take(4)
        .map(|i| {
            let n = counts[i] as f64;
            format!(
                "#{:02x}{:02x}{:02x}",
                (sums[i][0] / n).round() as u8,
                (sums[i][1] / n).round() as u8,
                (sums[i][2] / n).round() as u8
            )
        })
        .collect();

    (hist, palette)
}

// The design fingerprint: for each cell of a 4x4 grid, how strong the edges are
// in each of 8 directions (like a rough sketch of the layout), plus the same
// for the whole card (the overall pattern style). Grey only, so colour doesn't count.
fn design_descriptor(g: &GrayImage) -> (Vec<f32>, f32) {
    let n = g.width() as i32; // 64
    let cell = (n as usize) / GRID;
    let px = |x: i32, y: i32| g.get_pixel(x as u32, y as u32)[0] as f32 / 255.0;

    // First pass: edge strength and direction at every pixel
    let mut edges = Vec::with_capacity((n * n) as usize);
    let mut max_mag = 0f32;
    for y in 1..n - 1 {
        for x in 1..n - 1 {
            let gx = (px(x + 1, y - 1) + 2.0 * px(x + 1, y) + px(x + 1, y + 1))
                - (px(x - 1, y - 1) + 2.0 * px(x - 1, y) + px(x - 1, y + 1));
            let gy = (px(x - 1, y + 1) + 2.0 * px(x, y + 1) + px(x + 1, y + 1))
                - (px(x - 1, y - 1) + 2.0 * px(x, y - 1) + px(x + 1, y - 1));
            let mag = (gx * gx + gy * gy).sqrt() / 4.0;
            max_mag = max_mag.max(mag);
            edges.push((x, y, mag, gy.atan2(gx)));
        }
    }

    // Second pass: add each edge to its grid cell. Edges are measured against
    // the card's own strongest edge, so a slightly blurry photo still matches.
    // A direction between two bins is shared between them, so a small tilt
    // doesn't move it into a different bin.
    let mut cells = vec![0f32; DESIGN_CELLS_LEN];
    let mut global = vec![0f32; ORIENT_BINS];
    let mut strong = 0u32;
    let floor = (max_mag * 0.08).max(0.01);
    for &(x, y, mag, angle) in &edges {
        if mag < floor {
            continue; // flat area
        }
        if mag > max_mag * 0.3 {
            strong += 1;
        }
        let mut angle = angle;
        if angle < 0.0 {
            angle += PI;
        }
        let pos = angle / PI * ORIENT_BINS as f32 - 0.5;
        let b0 = pos.floor().rem_euclid(ORIENT_BINS as f32) as usize;
        let b1 = (b0 + 1) % ORIENT_BINS;
        let t = pos - pos.floor();
        let c = (y as usize / cell).min(GRID - 1) * GRID + (x as usize / cell).min(GRID - 1);
        cells[c * ORIENT_BINS + b0] += mag * (1.0 - t);
        cells[c * ORIENT_BINS + b1] += mag * t;
        global[b0] += mag * (1.0 - t);
        global[b1] += mag * t;
    }
    let count = edges.len();

    // Square roots soften very strong edges so one bold border doesn't dominate
    for v in cells.iter_mut().chain(global.iter_mut()) {
        *v = v.sqrt();
    }
    normalize(&mut cells);
    normalize(&mut global);
    cells.extend(global);

    (cells, strong as f32 / count.max(1) as f32)
}

fn normalize(v: &mut [f32]) {
    let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if len > 0.0 {
        v.iter_mut().for_each(|x| *x /= len);
    }
}

// A 64-bit "perceptual hash": the same picture resized, recompressed or lightly
// edited gives nearly the same bits. Built from the low-frequency parts of the image.
fn perceptual_hash(img: &DynamicImage) -> u64 {
    let g = imageops::resize(&img.to_luma8(), 32, 32, FilterType::Triangle);
    let mut cos = [[0f32; 32]; 8];
    for (k, row) in cos.iter_mut().enumerate() {
        for (x, v) in row.iter_mut().enumerate() {
            *v = (((2 * x + 1) as f32) * k as f32 * PI / 64.0).cos();
        }
    }
    let mut coeffs = [0f32; 64];
    for u in 0..8 {
        for v in 0..8 {
            let mut sum = 0.0;
            for y in 0..32 {
                for x in 0..32 {
                    sum += g.get_pixel(x as u32, y as u32)[0] as f32 * cos[u][x] * cos[v][y];
                }
            }
            coeffs[v * 8 + u] = sum;
        }
    }
    let mut sorted: Vec<f32> = coeffs[1..].to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[sorted.len() / 2];
    coeffs
        .iter()
        .enumerate()
        .fold(0u64, |hash, (i, c)| if *c > median { hash | (1 << i) } else { hash })
}

// Average colour of each square in a 4x4 grid over the card
fn color_layout(card: &RgbImage) -> Vec<f32> {
    let small = imageops::resize(card, 64, 64, FilterType::Triangle);
    let mut out = vec![0f32; GRID * GRID * 3];
    let cell = 64 / GRID;
    for (x, y, p) in small.enumerate_pixels() {
        let c = (y as usize / cell) * GRID + x as usize / cell;
        for k in 0..3 {
            out[c * 3 + k] += p[k] as f32 / 255.0;
        }
    }
    let per_cell = (cell * cell) as f32;
    out.iter_mut().for_each(|v| *v /= per_cell);
    out
}

// ---------- Comparing two fingerprints (0.0 .. 1.0) ----------

pub fn color_similarity(a: &Features, b: &Features) -> f32 {
    a.colors.iter().zip(&b.colors).map(|(x, y)| x.min(*y)).sum::<f32>().clamp(0.0, 1.0)
}

// 1.0 for the same shape. A 5x7 card vs a 5x7.5 card is about 0.66;
// a square card vs a 5x7 card is about 0.13.
pub fn shape_similarity(a: &Features, b: &Features) -> f32 {
    (-(a.aspect / b.aspect).ln().abs() * 6.0).exp()
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>().clamp(0.0, 1.0)
}

pub fn design_similarity(a: &Features, b: &Features) -> f32 {
    let layout = cosine(&a.design[..DESIGN_CELLS_LEN], &b.design[..DESIGN_CELLS_LEN]);
    let style = cosine(&a.design[DESIGN_CELLS_LEN..], &b.design[DESIGN_CELLS_LEN..]);
    let busy = 1.0 - ((a.edge_density - b.edge_density).abs() * 3.0).min(1.0);
    let raw = 0.6 * layout + 0.25 * style + 0.15 * busy;
    // Any two cards share some edges, so raw scores start around 0.5.
    // Stretch the useful range so the percentages read sensibly.
    ((raw - 0.5) / 0.5).clamp(0.0, 1.0)
}

fn hash_similarity(a: &Features, b: &Features) -> f32 {
    // Unrelated images differ in about 32 of 64 bits, so count that as 0
    let differing = (a.phash ^ b.phash).count_ones() as f32;
    (1.0 - differing / 32.0).max(0.0)
}

fn layout_similarity(a: &Features, b: &Features) -> f32 {
    let cells = GRID * GRID;
    let mut total = 0.0;
    for c in 0..cells {
        let d: f32 = (0..3).map(|k| (a.layout[c * 3 + k] - b.layout[c * 3 + k]).powi(2)).sum();
        total += d.sqrt() / 3f32.sqrt();
    }
    1.0 - total / cells as f32
}

// How sure we are that a photo shows this exact catalogue card.
// Like image_similarity, but a different shape (another size of the same
// design) counts against it, so size variants aren't mistaken for each other.
pub fn same_card_score(photo: &Features, card: &Features) -> f32 {
    let shape = shape_similarity(photo, card);
    image_similarity(photo, card) * (0.6 + 0.4 * shape)
}

// Overall look: the mix used for "related by image" and for spotting
// which catalogue card a customer's photo shows.
pub fn image_similarity(a: &Features, b: &Features) -> f32 {
    0.30 * hash_similarity(a, b)
        + 0.25 * layout_similarity(a, b)
        + 0.25 * design_similarity(a, b)
        + 0.20 * color_similarity(a, b)
}
