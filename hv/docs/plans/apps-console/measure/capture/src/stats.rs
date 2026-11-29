//! Samples and their summary: count, mean, median, 95th percentile, maximum.

#[derive(Default)]
pub struct Samples(Vec<f64>);

impl Samples {
    pub fn push(&mut self, value: f64) {
        self.0.push(value);
    }

    pub fn json(&self) -> String {
        if self.0.is_empty() {
            return "{\"n\":0}".into();
        }
        let mut sorted = self.0.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let n = sorted.len();
        let at = |q: f64| sorted[((n as f64 - 1.0) * q).round() as usize];
        let mean = sorted.iter().sum::<f64>() / n as f64;
        format!(
            "{{\"n\":{n},\"mean\":{mean:.3},\"p50\":{:.3},\"p95\":{:.3},\"max\":{:.3}}}",
            at(0.5),
            at(0.95),
            sorted[n - 1]
        )
    }
}
