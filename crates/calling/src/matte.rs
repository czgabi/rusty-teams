use libwebrtc::video_frame::{I420Buffer, VideoBuffer as _};
use rayon::prelude::*;

use crate::camera::i420_from_rgba;
use crate::mask::{BAND_ROWS, Mask, Upscale, column_sums};

const GUIDE_WIDTH: usize = 160;
const FILTER_RADIUS: usize = 3;
const FILTER_EPSILON: f32 = 3e-3;
pub(crate) const CHROMA_WEIGHT: f32 = 2.;
const MATTE_LOW: f32 = 0.2;
const MATTE_HIGH: f32 = 0.8;
const SURE_PERSON: f32 = 0.95;
const SURE_BACKGROUND: f32 = 0.05;
pub(crate) const CERTAINTY_RAMP: f32 = 0.05;
const CHANNELS: usize = 3;

/// How the low-resolution mask becomes the full-resolution matte.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RefineSettings {
    pub guide_width: usize,
    pub edge_low: f32,
    pub edge_high: f32,
    pub sure_person: f32,
    pub sure_background: f32,
}

impl Default for RefineSettings {
    fn default() -> Self {
        RefineSettings {
            guide_width: GUIDE_WIDTH,
            edge_low: MATTE_LOW,
            edge_high: MATTE_HIGH,
            sure_person: SURE_PERSON,
            sure_background: SURE_BACKGROUND,
        }
    }
}

/// Person alpha (0..255) per pixel of a `width` x `height` frame.
pub struct Matte {
    pub width: usize,
    pub height: usize,
    pub alpha: Vec<u8>,
}

impl Matte {
    /// Same matte at half resolution, for 4:2:0 chroma planes.
    pub fn halved(&self) -> Matte {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut alpha = vec![0u8; width * height];
        for (row, line) in alpha.chunks_exact_mut(width).enumerate() {
            let line_of = |row: usize| &self.alpha[row * self.width..][..self.width];
            let (top, bottom) = (
                line_of(row * 2),
                line_of((row * 2 + 1).min(self.height - 1)),
            );
            for ((slot, top), bottom) in line.iter_mut().zip(top.chunks(2)).zip(bottom.chunks(2)) {
                let pair = |cells: &[u8]| u32::from(cells[0]) + u32::from(cells[cells.len() - 1]);
                *slot = ((pair(top) + pair(bottom) + 2) / 4) as u8;
            }
        }
        Matte {
            width,
            height,
            alpha,
        }
    }
}

/// The 4:2:0 planes of the frame the matte follows.
#[derive(Clone, Copy)]
pub struct Planes<'a> {
    pub luma: &'a [u8],
    pub luma_stride: usize,
    pub blue: &'a [u8],
    pub blue_stride: usize,
    pub red: &'a [u8],
    pub red_stride: usize,
    pub width: usize,
    pub height: usize,
}

impl<'a> Planes<'a> {
    pub fn of(buffer: &'a I420Buffer) -> Planes<'a> {
        let (luma_stride, blue_stride, red_stride) = buffer.strides();
        let (luma, blue, red) = buffer.data();
        Planes {
            luma,
            luma_stride: luma_stride as usize,
            blue,
            blue_stride: blue_stride as usize,
            red,
            red_stride: red_stride as usize,
            width: buffer.width() as usize,
            height: buffer.height() as usize,
        }
    }

    /// The colours of one row, scaled like the small guide.
    fn guide_row(&self, row: usize, guide: &mut [Vec<f32>; CHANNELS]) {
        let [luma, blue, red] = guide;
        for (slot, &value) in luma.iter_mut().zip(&self.luma[row * self.luma_stride..]) {
            *slot = f32::from(value) / 255.;
        }
        for (line, plane, stride) in [
            (blue, self.blue, self.blue_stride),
            (red, self.red, self.red_stride),
        ] {
            for (pair, &value) in line.chunks_mut(2).zip(&plane[row / 2 * stride..]) {
                let value = (f32::from(value) - 128.) * CHROMA_WEIGHT / 255.;
                for slot in pair {
                    *slot = value;
                }
            }
        }
    }
}

fn ramp(value: f32, start: f32) -> f32 {
    ((value - start) / CERTAINTY_RAMP).clamp(0., 1.)
}

fn edge_curve(value: f32, settings: &RefineSettings) -> f32 {
    smooth_step(value, settings.edge_low, settings.edge_high)
}

fn smooth_step(value: f32, low: f32, high: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Cap the outline by how much of the surrounding area belongs to the person.
/// A straight edge moves inward by about one cell at 320px, while narrow spikes
/// lose support on both sides. A cap cannot grow the mask into the room.
pub fn tighten_edges(mask: &mut Mask) {
    if mask.is_empty() {
        return;
    }
    let radius = mask.width.div_ceil(160);
    let support = box_filter(&mask.values, mask.width, mask.height, radius);
    for (alpha, nearby) in mask.values.iter_mut().zip(support) {
        *alpha = alpha.min(smooth_step(nearby, 0.45, 0.95));
    }
}

pub(crate) fn box_filter(input: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
    let mut across = vec![0f32; input.len()];
    let window = 2 * radius + 1;
    for (line, output) in input
        .chunks_exact(width)
        .zip(across.chunks_exact_mut(width))
    {
        let inner = width.saturating_sub(2 * radius);
        if inner > 0 {
            let slots = &mut output[radius..][..inner];
            for shift in 0..window {
                slots
                    .iter_mut()
                    .zip(&line[shift..][..inner])
                    .for_each(|(slot, value)| *slot += value);
            }
            slots.iter_mut().for_each(|slot| *slot /= window as f32);
        }
        for index in (0..width).filter(|index| *index < radius || *index >= radius + inner) {
            let near = &line[index.saturating_sub(radius)..(index + radius + 1).min(width)];
            output[index] = near.iter().sum::<f32>() / near.len() as f32;
        }
    }
    let mut output = vec![0f32; input.len()];
    let mut sums = vec![0f32; width];
    for line in across.chunks_exact(width).take(radius.min(height)) {
        sums.iter_mut()
            .zip(line)
            .for_each(|(sum, value)| *sum += value);
    }
    for row in 0..height {
        if row + radius < height {
            sums.iter_mut()
                .zip(&across[(row + radius) * width..][..width])
                .for_each(|(sum, value)| *sum += value);
        }
        if row > radius {
            sums.iter_mut()
                .zip(&across[(row - radius - 1) * width..][..width])
                .for_each(|(sum, value)| *sum -= value);
        }
        let count = ((row + radius + 1).min(height) - row.saturating_sub(radius)) as f32;
        output[row * width..][..width]
            .iter_mut()
            .zip(&sums)
            .for_each(|(slot, sum)| *slot = sum / count);
    }
    output
}

fn cell_means(
    plane: &[u8],
    stride: usize,
    subsampling: usize,
    (plane_width, plane_height): (usize, usize),
    factor: usize,
    (small_width, small_height): (usize, usize),
) -> Vec<f32> {
    let span = |cell: usize, limit: usize| {
        let first = (cell * factor / subsampling).min(limit - 1);
        first
            ..((cell + 1) * factor)
                .div_ceil(subsampling)
                .clamp(first + 1, limit)
    };
    let columns: Vec<_> = (0..small_width)
        .map(|column| span(column, plane_width))
        .collect();
    let mut means = Vec::with_capacity(small_width * small_height);
    let mut sums = vec![0u16; plane_width];
    for row in 0..small_height {
        let rows = span(row, plane_height);
        column_sums(plane, stride, rows.clone(), &mut sums);
        for range in &columns {
            means.push(
                sums[range.clone()]
                    .iter()
                    .map(|&sum| u32::from(sum))
                    .sum::<u32>() as f32
                    / (rows.len() * range.len()) as f32,
            );
        }
    }
    means
}

pub(crate) fn small_guide(planes: &Planes, factor: usize) -> ([Vec<f32>; CHANNELS], usize, usize) {
    let small = (
        planes.width.div_ceil(factor),
        planes.height.div_ceil(factor),
    );
    let chroma = (planes.width.div_ceil(2), planes.height.div_ceil(2));
    let luma = cell_means(
        planes.luma,
        planes.luma_stride,
        1,
        (planes.width, planes.height),
        factor,
        small,
    )
    .into_iter()
    .map(|value| value / 255.)
    .collect();
    let colour = |plane: &[u8], stride: usize| {
        cell_means(plane, stride, 2, chroma, factor, small)
            .into_iter()
            .map(|value| (value - 128.) * CHROMA_WEIGHT / 255.)
            .collect()
    };
    (
        [
            luma,
            colour(planes.blue, planes.blue_stride),
            colour(planes.red, planes.red_stride),
        ],
        small.0,
        small.1,
    )
}

pub(crate) struct Coefficients {
    pub(crate) slope: [Vec<f32>; CHANNELS],
    pub(crate) offset: Vec<f32>,
}

fn solve(covariance: [[f32; CHANNELS]; CHANNELS], target: [f32; CHANNELS]) -> [f32; CHANNELS] {
    let [[a, b, c], [_, d, e], [_, _, f]] = covariance;
    let cofactors = [
        [d * f - e * e, c * e - b * f, b * e - c * d],
        [c * e - b * f, a * f - c * c, b * c - a * e],
        [b * e - c * d, b * c - a * e, a * d - b * b],
    ];
    let determinant = a * cofactors[0][0] + b * cofactors[0][1] + c * cofactors[0][2];
    std::array::from_fn(|row| {
        (0..CHANNELS)
            .map(|column| cofactors[row][column] * target[column])
            .sum::<f32>()
            / determinant
    })
}

pub(crate) fn coefficients(
    guide: &[Vec<f32>; CHANNELS],
    person: &[f32],
    width: usize,
    height: usize,
) -> Coefficients {
    let mean = |values: Vec<f32>| box_filter(&values, width, height, FILTER_RADIUS);
    let mean_guide: [Vec<f32>; CHANNELS] =
        std::array::from_fn(|channel| mean(guide[channel].clone()));
    let mean_person = mean(person.to_vec());
    let mean_product: [Vec<f32>; CHANNELS] = std::array::from_fn(|channel| {
        mean(
            guide[channel]
                .iter()
                .zip(person)
                .map(|(guide, person)| guide * person)
                .collect(),
        )
    });
    let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
    let mean_pair: Vec<Vec<f32>> = pairs
        .par_iter()
        .map(|&(first, second)| {
            mean(
                guide[first]
                    .iter()
                    .zip(&guide[second])
                    .map(|(first, second)| first * second)
                    .collect(),
            )
        })
        .collect();
    let mut slope: [Vec<f32>; CHANNELS] = std::array::from_fn(|_| vec![0f32; person.len()]);
    let mut offset = vec![0f32; person.len()];
    for index in 0..person.len() {
        let mut covariance = [[0f32; CHANNELS]; CHANNELS];
        for (&(first, second), pair) in pairs.iter().zip(&mean_pair) {
            let value = pair[index] - mean_guide[first][index] * mean_guide[second][index]
                + if first == second { FILTER_EPSILON } else { 0. };
            covariance[first][second] = value;
            covariance[second][first] = value;
        }
        let target = std::array::from_fn(|channel| {
            mean_product[channel][index] - mean_guide[channel][index] * mean_person[index]
        });
        let solution = solve(covariance, target);
        offset[index] = mean_person[index]
            - (0..CHANNELS)
                .map(|channel| solution[channel] * mean_guide[channel][index])
                .sum::<f32>();
        for channel in 0..CHANNELS {
            slope[channel][index] = solution[channel];
        }
    }
    Coefficients {
        slope: slope.map(mean),
        offset: mean(offset),
    }
}

pub(crate) fn guide_factor(width: usize, settings: &RefineSettings) -> usize {
    (width / settings.guide_width).max(1)
}

/// Snaps the low-resolution `mask` to the colour edges of the full-resolution frame with a fast colour guided filter.
pub fn refine(mask: &Mask, planes: Planes) -> Matte {
    refine_with(mask, planes, RefineSettings::default())
}

pub fn refine_with(mask: &Mask, planes: Planes, settings: RefineSettings) -> Matte {
    let (width, height) = (planes.width, planes.height);
    if mask.matte {
        return upscaled(mask, width, height);
    }
    let (guide, small_width, small_height) = small_guide(&planes, guide_factor(width, &settings));
    let prior = mask.resampled(small_width, small_height);
    let coefficients = coefficients(&guide, &prior, small_width, small_height);
    let [slope_luma, slope_blue, slope_red] = &coefficients.slope;
    let grids = [
        slope_luma,
        slope_blue,
        slope_red,
        &coefficients.offset,
        &prior,
    ];
    let scale = Upscale::new((small_width, small_height), (width, height));
    let mut alpha = vec![0u8; width * height];
    let bands = alpha.par_chunks_mut(BAND_ROWS * width).enumerate();
    bands.for_each_with(scale, |scale, (band, alpha)| {
        let mut lines: [Vec<f32>; CHANNELS + 2] = std::array::from_fn(|_| vec![0f32; width]);
        let mut guide: [Vec<f32>; CHANNELS] = std::array::from_fn(|_| vec![0f32; width]);
        for (offset, output) in alpha.chunks_exact_mut(width).enumerate() {
            let row = band * BAND_ROWS + offset;
            for (grid, line) in grids.iter().zip(&mut lines) {
                scale.row(grid, row, line);
            }
            planes.guide_row(row, &mut guide);
            let [by_luma, by_blue, by_red, base, prior] =
                lines.each_ref().map(|line| &line[..width]);
            let [luma, blue, red] = guide.each_ref().map(|line| &line[..width]);
            for (column, slot) in output.iter_mut().enumerate() {
                let floor = ramp(prior[column], settings.sure_person);
                let ceiling = ramp(prior[column], settings.sure_background - CERTAINTY_RAMP);
                let person = by_luma[column] * luma[column]
                    + by_blue[column] * blue[column]
                    + by_red[column] * red[column]
                    + base[column];
                *slot = (edge_curve(person, &settings).max(floor).min(ceiling) * 255. + 0.5) as u8;
            }
        }
    });
    Matte {
        width,
        height,
        alpha,
    }
}

/// A matting model's alpha already follows hair and edges; bilinear scaling keeps it, a guided filter only costs time.
fn upscaled(mask: &Mask, width: usize, height: usize) -> Matte {
    let scale = Upscale::new((mask.width, mask.height), (width, height));
    let mut alpha = vec![0u8; width * height];
    let bands = alpha.par_chunks_mut(BAND_ROWS * width).enumerate();
    bands.for_each_with(
        (scale, vec![0f32; width]),
        |(scale, line), (band, alpha)| {
            for (offset, output) in alpha.chunks_exact_mut(width).enumerate() {
                scale.row(&mask.values, band * BAND_ROWS + offset, line);
                for (slot, value) in output.iter_mut().zip(&*line) {
                    *slot = (value * 255. + 0.5) as u8;
                }
            }
        },
    );
    Matte {
        width,
        height,
        alpha,
    }
}

pub fn refine_rgba(mask: &Mask, rgba: &[u8], width: usize, height: usize) -> Matte {
    refine(
        mask,
        Planes::of(&i420_from_rgba(rgba, width as u32, height as u32)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASK_WIDTH: usize = 256;
    const MASK_HEIGHT: usize = 144;
    const WIDTH: usize = 1280;
    const HEIGHT: usize = 720;
    const LEFT: usize = 403;
    const RIGHT: usize = 877;
    const TOP: usize = 161;
    const BOTTOM: usize = 598;
    const BLOCK: usize = 3;

    fn frame(width: usize, height: usize, luma: impl Fn(usize, usize) -> u8) -> I420Buffer {
        let mut buffer = I420Buffer::new(width as u32, height as u32);
        let stride = buffer.strides().0 as usize;
        let (plane_y, plane_u, plane_v) = buffer.data_mut();
        for row in 0..height {
            for column in 0..width {
                plane_y[row * stride + column] = luma(column, row);
            }
        }
        plane_u.fill(128);
        plane_v.fill(128);
        buffer
    }

    fn square_frame() -> I420Buffer {
        frame(WIDTH, HEIGHT, |column, row| {
            if (LEFT..RIGHT).contains(&column) && (TOP..BOTTOM).contains(&row) {
                200
            } else {
                50
            }
        })
    }

    fn blocky_mask() -> Mask {
        let values = (0..MASK_WIDTH * MASK_HEIGHT)
            .map(|index| {
                let (block_column, block_row) = (
                    (index % MASK_WIDTH) / BLOCK * BLOCK,
                    (index / MASK_WIDTH) / BLOCK * BLOCK,
                );
                let center_x =
                    (block_column as f32 + BLOCK as f32 / 2.) * WIDTH as f32 / MASK_WIDTH as f32;
                let center_y =
                    (block_row as f32 + BLOCK as f32 / 2.) * HEIGHT as f32 / MASK_HEIGHT as f32;
                let inside = (LEFT as f32..RIGHT as f32).contains(&center_x)
                    && (TOP as f32..BOTTOM as f32).contains(&center_y);
                if inside { 0.9 } else { 0.1 }
            })
            .collect();
        Mask::new(MASK_WIDTH, MASK_HEIGHT, values)
    }

    fn crossing(values: impl Iterator<Item = u8>) -> Vec<usize> {
        let values: Vec<u8> = values.collect();
        values
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| (pair[0] < 128) != (pair[1] < 128))
            .map(|(index, _)| index + 1)
            .collect()
    }

    #[test]
    fn a_blocky_mask_snaps_to_the_sharp_edge_of_the_frame() {
        let matte = refine(&blocky_mask(), Planes::of(&square_frame()));
        for row in [TOP + 40, HEIGHT / 2, BOTTOM - 40] {
            let edges = crossing(matte.alpha[row * WIDTH..][..WIDTH].iter().copied());
            assert_eq!(edges.len(), 2, "row {row}: {edges:?}");
            assert!(
                edges[0].abs_diff(LEFT) <= 2 && edges[1].abs_diff(RIGHT) <= 2,
                "row {row}: {edges:?}"
            );
        }
        for column in [LEFT + 40, WIDTH / 2, RIGHT - 40] {
            let edges = crossing((0..HEIGHT).map(|row| matte.alpha[row * WIDTH + column]));
            assert!(
                edges.len() == 2 && edges[0].abs_diff(TOP) <= 2 && edges[1].abs_diff(BOTTOM) <= 2,
                "column {column}: {edges:?}"
            );
        }
    }

    #[test]
    fn a_colour_edge_without_a_brightness_step_still_guides_the_matte() {
        let mut colour = frame(WIDTH, HEIGHT, |_, _| 120);
        let stride = colour.strides().1 as usize;
        let blue = colour.data_mut().1;
        for row in 0..HEIGHT / 2 {
            for column in 0..WIDTH / 2 {
                let inside =
                    (LEFT / 2..RIGHT / 2).contains(&column) && (TOP / 2..BOTTOM / 2).contains(&row);
                blue[row * stride + column] = if inside { 170 } else { 90 };
            }
        }
        let matte = refine(&blocky_mask(), Planes::of(&colour));
        let edges = crossing(matte.alpha[HEIGHT / 2 * WIDTH..][..WIDTH].iter().copied());
        assert!(
            edges.len() == 2 && edges[0].abs_diff(LEFT) <= 2 && edges[1].abs_diff(RIGHT) <= 2,
            "{edges:?}"
        );
    }

    #[test]
    fn no_background_shows_outside_the_true_edge() {
        let matte = refine(&blocky_mask(), Planes::of(&square_frame()));
        let line = &matte.alpha[HEIGHT / 2 * WIDTH..][..WIDTH];
        assert!(
            line[..LEFT - 1]
                .iter()
                .chain(&line[RIGHT + 1..])
                .all(|&alpha| alpha == 0),
            "{:?} {:?}",
            &line[LEFT - 8..LEFT + 2],
            &line[RIGHT - 2..RIGHT + 8]
        );
        assert!(
            line[LEFT + 1..RIGHT - 1].iter().all(|&alpha| alpha > 128),
            "{:?}",
            &line[RIGHT - 16..RIGHT]
        );
    }

    #[test]
    fn flat_regions_keep_the_mask_and_halving_averages() {
        let flat = frame(64, 36, |_, _| 120);
        let everyone = refine(
            &Mask::filled(MASK_WIDTH, MASK_HEIGHT, 1.),
            Planes::of(&flat),
        );
        assert!(everyone.alpha.iter().all(|&alpha| alpha == 255));
        let nobody = refine(
            &Mask::filled(MASK_WIDTH, MASK_HEIGHT, 0.),
            Planes::of(&flat),
        );
        assert!(nobody.alpha.iter().all(|&alpha| alpha == 0));
        let step = Mask::new(2, 1, vec![0., 1.]).into_matte();
        let upscaled = refine(&step, Planes::of(&frame(4, 2, |_, _| 120)));
        assert_eq!(&upscaled.alpha[..4], &[0, 64, 191, 255]);
        let halved = Matte {
            width: 3,
            height: 2,
            alpha: vec![0, 255, 255, 0, 255, 255],
        }
        .halved();
        assert_eq!(
            (halved.width, halved.height, halved.alpha),
            (2, 1, vec![128, 255])
        );
    }

    #[test]
    fn background_edges_reject_thin_spikes_but_keep_a_soft_shoulder() {
        let mut mask = Mask::from_fn(320, 192, |x, _| if x < 0.5 { 1. } else { 0. });
        for row in 95..97 {
            mask.values[row * 320 + 160..row * 320 + 168].fill(1.);
        }
        let original = mask.clone();
        tighten_edges(&mut mask);
        assert_eq!(mask.values[96 * 320 + 165], 0., "spike outside the sleeve");
        let edge = &mask.values[60 * 320..][..320];
        assert_eq!(edge[0], 1., "no border along the frame");
        assert_eq!(edge[157], 1.);
        assert!(edge[158] > 0.5 && edge[158] < 1.);
        assert!(edge[159] > 0. && edge[159] < 0.5);
        assert!(
            mask.values
                .iter()
                .zip(original.values)
                .all(|(&a, b)| a <= b)
        );
    }

    #[test]
    fn the_box_filter_averages_clamped_windows() {
        let filtered = box_filter(&[0., 3., 6., 9.], 4, 1, 1);
        assert_eq!(filtered, vec![1.5, 3., 6., 7.5]);
        let wide_window = box_filter(&[0., 3., 6., 9.], 4, 1, 2);
        assert_eq!(wide_window, vec![3., 4.5, 4.5, 6.]);
        let tall = box_filter(&[0., 3., 6., 9.], 1, 4, 1);
        assert_eq!(tall, vec![1.5, 3., 6., 7.5]);
    }
}
