//! Only counters reported by the provider. Unknown values are not estimates.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub reports: u32,
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub reasoning: u64,
}

pub fn empty(value: &Usage) -> bool {
    value.reports == 0
}

impl Usage {
    pub fn record(&mut self, next: &Self) {
        self.reports = self.reports.saturating_add(next.reports);
        self.input = self.input.saturating_add(next.input);
        self.output = self.output.saturating_add(next.output);
        self.cached = self.cached.saturating_add(next.cached);
        self.reasoning = self.reasoning.saturating_add(next.reasoning);
    }
}
