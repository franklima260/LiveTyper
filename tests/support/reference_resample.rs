// Frozen numerical reference from baseline 6da4043. Test oracle only.

use std::f64::consts::PI;

pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    /// Cut-off frequency in cycles per input sample.
    cutoff: f64,
    /// Filter half-width in input samples.
    half: f64,
    /// Input samples that the next outputs still need.
    history: Vec<f32>,
    /// Position of the next output sample, in `history` index units.
    position: f64,
}

impl Resampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        let step = input_rate as f64 / output_rate as f64;
        // Keep a small margin below the output Nyquist frequency.
        let cutoff = 0.5 * (1.0 / step).min(1.0) * 0.92;
        Resampler {
            step,
            cutoff,
            half: (8.0 * step.max(1.0)).ceil(),
            history: Vec::new(),
            position: 0.0,
        }
    }

    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if self.step == 1.0 {
            output.extend_from_slice(input);
            return;
        }
        self.history.extend_from_slice(input);
        while self.position + self.half < self.history.len() as f64 {
            let center = self.position;
            let first = (center - self.half).ceil().max(0.0) as usize;
            let last = (center + self.half).floor() as usize;
            let mut sum = 0.0f64;
            for (k, &x) in self.history[first..=last].iter().enumerate() {
                let t = center - (first + k) as f64;
                sum += x as f64 * self.kernel(t);
            }
            output.push(sum as f32);
            self.position += self.step;
        }
        let consumed = (self.position - self.half).floor().max(0.0) as usize;
        let consumed = consumed.min(self.history.len());
        self.history.drain(..consumed);
        self.position -= consumed as f64;
    }

    /// Low-pass impulse response at `t` input samples from the center, with a Blackman window.
    fn kernel(&self, t: f64) -> f64 {
        let x = 2.0 * self.cutoff * t;
        let sinc = if x == 0.0 {
            1.0
        } else {
            (PI * x).sin() / (PI * x)
        };
        let u = t / self.half; // -1..1
        let blackman = 0.42 + 0.5 * (PI * u).cos() + 0.08 * (2.0 * PI * u).cos();
        2.0 * self.cutoff * sinc * blackman
    }
}
