/// Person probability (0..1) on a grid of its own size, independent of the frame size.
/// `matte` marks a matting model's output: already a soft alpha with real edges, not a coarse probability.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mask {
    pub width: usize,
    pub height: usize,
    pub values: Vec<f32>,
    pub matte: bool,
}

impl Mask {
    pub fn new(width: usize, height: usize, values: Vec<f32>) -> Mask {
        assert_eq!(values.len(), width * height, "mask values match its size");
        Mask {
            width,
            height,
            values,
            matte: false,
        }
    }

    pub fn filled(width: usize, height: usize, value: f32) -> Mask {
        Mask::new(width, height, vec![value; width * height])
    }

    pub fn into_matte(self) -> Mask {
        Mask {
            matte: true,
            ..self
        }
    }

    pub fn from_fn(width: usize, height: usize, person: impl Fn(f32, f32) -> f32) -> Mask {
        let values = (0..width * height)
            .map(|index| {
                person(
                    ((index % width) as f32 + 0.5) / width as f32,
                    ((index / width) as f32 + 0.5) / height as f32,
                )
            })
            .collect();
        Mask::new(width, height, values)
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn resampled(&self, width: usize, height: usize) -> Vec<f32> {
        let (across, down) = (axis(width, self.width), axis(height, self.height));
        let mut output = Vec::with_capacity(width * height);
        for row in 0..height {
            let (top, bottom, vertical) = (
                down.first[row] * self.width,
                down.second[row] * self.width,
                down.weight[row],
            );
            for column in 0..width {
                let (left, right, horizontal) = (
                    across.first[column],
                    across.second[column],
                    across.weight[column],
                );
                let upper = self.values[top + left] * (1. - horizontal)
                    + self.values[top + right] * horizontal;
                let lower = self.values[bottom + left] * (1. - horizontal)
                    + self.values[bottom + right] * horizontal;
                output.push(upper * (1. - vertical) + lower * vertical);
            }
        }
        output
    }
}

#[derive(Clone)]
pub(crate) struct Axis {
    pub(crate) first: Vec<usize>,
    pub(crate) second: Vec<usize>,
    pub(crate) weight: Vec<f32>,
}

pub(crate) fn axis(output: usize, input: usize) -> Axis {
    let mut axis = Axis {
        first: Vec::with_capacity(output),
        second: Vec::with_capacity(output),
        weight: Vec::with_capacity(output),
    };
    for index in 0..output {
        let position = ((index as f32 + 0.5) * input as f32 / output as f32 - 0.5)
            .clamp(0., (input - 1) as f32);
        let first = position.floor() as usize;
        axis.first.push(first);
        axis.second.push((first + 1).min(input - 1));
        axis.weight.push(position - first as f32);
    }
    axis
}

/// Frame rows per piece of work shared with the pool of the effects thread. Pieces are small, so on a
/// busy CPU the effects thread does most of them itself instead of waiting for a helper.
pub(crate) const BAND_ROWS: usize = 32;

/// Scales a coarse grid up bilinearly, one output row at a time.
#[derive(Clone)]
pub(crate) struct Upscale {
    across: Axis,
    down: Axis,
    /// Output columns between the same two coarse columns: the first coarse one and the end.
    runs: Vec<(usize, usize)>,
    cells: Vec<f32>,
}

impl Upscale {
    pub(crate) fn new(
        (small_width, small_height): (usize, usize),
        (width, height): (usize, usize),
    ) -> Upscale {
        let across = axis(width, small_width);
        let mut runs: Vec<(usize, usize)> = Vec::with_capacity(small_width);
        for (column, &first) in across.first.iter().enumerate() {
            match runs.last_mut() {
                Some((same, end)) if *same == first => *end = column + 1,
                _ => runs.push((first, column + 1)),
            }
        }
        Upscale {
            across,
            down: axis(height, small_height),
            runs,
            cells: vec![0.; small_width],
        }
    }

    pub(crate) fn row(&mut self, grid: &[f32], row: usize, output: &mut [f32]) {
        let width = self.cells.len();
        let vertical = self.down.weight[row];
        let top = &grid[self.down.first[row] * width..][..width];
        let bottom = &grid[self.down.second[row] * width..][..width];
        for ((cell, top), bottom) in self.cells.iter_mut().zip(top).zip(bottom) {
            *cell = top + (bottom - top) * vertical;
        }
        let mut start = 0;
        for &(first, end) in &self.runs {
            let value = self.cells[first];
            let step = self.cells[(first + 1).min(width - 1)] - value;
            let (slots, weights) = (&mut output[start..end], &self.across.weight[start..end]);
            start = end;
            // The usual scales; a known length lets the compiler use vector instructions.
            match slots.len() {
                8 => ramp_cells::<8>(slots, weights, value, step),
                4 => ramp_cells::<4>(slots, weights, value, step),
                _ => {
                    for (slot, weight) in slots.iter_mut().zip(weights) {
                        *slot = value + step * weight;
                    }
                }
            }
        }
    }
}

fn ramp_cells<const N: usize>(slots: &mut [f32], weights: &[f32], value: f32, step: f32) {
    let (slots, weights) = (&mut slots[..N], &weights[..N]);
    for index in 0..N {
        slots[index] = value + step * weights[index];
    }
}

/// Adds up `rows` of a plane per column. Holds up to 257 rows.
pub(crate) fn column_sums(
    plane: &[u8],
    stride: usize,
    rows: std::ops::Range<usize>,
    sums: &mut [u16],
) {
    sums.fill(0);
    for row in rows {
        sums.iter_mut()
            .zip(&plane[row * stride..])
            .for_each(|(sum, &value)| *sum += u16::from(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_up_row_by_row_matches_resampling() {
        let mask = Mask::from_fn(20, 12, |x, y| (x * 7.).sin().abs() * y);
        for (width, height) in [(160, 96), (80, 48), (133, 71)] {
            let mut scale = Upscale::new((mask.width, mask.height), (width, height));
            let mut line = vec![0f32; width];
            for (row, expected) in mask
                .resampled(width, height)
                .chunks_exact(width)
                .enumerate()
            {
                scale.row(&mask.values, row, &mut line);
                assert!(
                    line.iter()
                        .zip(expected)
                        .all(|(value, expected)| (value - expected).abs() < 1e-5)
                );
            }
        }
    }

    #[test]
    fn resampling_keeps_flat_masks_and_interpolates_steps() {
        assert!(
            Mask::filled(4, 3, 0.7)
                .resampled(9, 5)
                .iter()
                .all(|&value| (value - 0.7).abs() < 1e-6)
        );
        let step = Mask::new(2, 1, vec![0., 1.]);
        assert_eq!(step.resampled(4, 1), vec![0., 0.25, 0.75, 1.]);
        let centre = Mask::from_fn(4, 2, |x, y| x + y);
        assert_eq!(
            centre.values,
            vec![0.375, 0.625, 0.875, 1.125, 0.875, 1.125, 1.375, 1.625]
        );
    }
}
