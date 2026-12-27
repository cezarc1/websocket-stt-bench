//! Exact counting histogram over integer microseconds. Quantiles are exact
//! nearest-rank, so two replays of one attempt always agree. Counts live in
//! fixed-size chunks allocated only where values occur, so memory follows the
//! spread of the data rather than its magnitude or volume.

use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct ExactHist {
    /// Each chunk counts `1 << bits` consecutive values.
    bits: u32,
    chunks: BTreeMap<i64, Box<[u64]>>,
    count: u64,
}

impl ExactHist {
    /// `bits` trades lookup cost against waste: large for dense data, small
    /// for a few scattered values.
    pub const fn new(bits: u32) -> Self {
        Self {
            bits,
            chunks: BTreeMap::new(),
            count: 0,
        }
    }

    pub fn record(&mut self, value: i64) {
        self.add(value, 1);
    }

    fn add(&mut self, value: i64, times: u64) {
        self.count += times;
        let size = 1_usize << self.bits;
        // Arithmetic shift: floors, so negative values chunk correctly.
        let chunk = self
            .chunks
            .entry(value >> self.bits)
            .or_insert_with(|| vec![0; size].into_boxed_slice());
        chunk[(value & (size as i64 - 1)) as usize] += times;
    }

    pub fn merge(&mut self, other: &Self) {
        for (value, times) in other.iter() {
            self.add(value, times);
        }
    }

    #[cfg(test)]
    pub const fn count(&self) -> u64 {
        self.count
    }

    /// `(value, occurrences)` in ascending value order.
    fn iter(&self) -> impl Iterator<Item = (i64, u64)> + '_ {
        self.chunks.iter().flat_map(move |(key, chunk)| {
            let base = key << self.bits;
            chunk
                .iter()
                .enumerate()
                .filter(|(_, times)| **times > 0)
                .map(move |(slot, times)| (base + slot as i64, *times))
        })
    }

    /// Nearest-rank quantile `num/den`: the `ceil(q * n)`-th smallest value.
    pub fn quantile(&self, num: u64, den: u64) -> Option<i64> {
        if self.count == 0 || den == 0 {
            return None;
        }
        let rank = (u128::from(num) * u128::from(self.count)).div_ceil(u128::from(den));
        let rank = rank.clamp(1, u128::from(self.count));
        let mut seen = 0_u128;
        for (value, times) in self.iter() {
            seen += u128::from(times);
            if seen >= rank {
                return Some(value);
            }
        }
        None
    }

    pub fn min(&self) -> Option<i64> {
        self.iter().next().map(|(value, _)| value)
    }

    pub fn max(&self) -> Option<i64> {
        let (key, chunk) = self.chunks.last_key_value()?;
        let slot = chunk.iter().rposition(|times| *times > 0)?;
        Some((key << self.bits) + slot as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hist(values: &[i64]) -> ExactHist {
        let mut h = ExactHist::new(4);
        for &v in values {
            h.record(v);
        }
        h
    }

    #[test]
    fn nearest_rank_matches_a_sorted_vector() {
        let values: Vec<i64> = (0..1_000).map(|i| (i * 7_919) % 1_013 - 40).collect();
        let h = hist(&values);
        let mut sorted = values;
        sorted.sort_unstable();
        for (num, den) in [(1, 2), (95, 100), (99, 100), (999, 1_000), (1, 1), (0, 1)] {
            let rank = ((num * sorted.len() as u64).div_ceil(den)).max(1) as usize;
            assert_eq!(h.quantile(num, den), Some(sorted[rank - 1]), "{num}/{den}");
        }
        assert_eq!(h.max(), sorted.last().copied());
        assert_eq!(h.count(), 1_000);
        assert!(sorted[0] < 0, "negative values are covered");
    }

    #[test]
    fn small_sets() {
        assert_eq!(hist(&[]).quantile(1, 2), None);
        assert_eq!(hist(&[]).max(), None);
        assert_eq!(hist(&[5]).quantile(999, 1_000), Some(5));
        // ceil(0.5 * 2) = 1st smallest; ceil(0.95 * 2) = 2nd.
        assert_eq!(hist(&[10, 20]).quantile(1, 2), Some(10));
        assert_eq!(hist(&[10, 20]).quantile(95, 100), Some(20));
        // ceil(0.99 * 200) = 198.
        let mut values = vec![0_i64; 192];
        values.extend([20_000; 8]);
        assert_eq!(hist(&values).quantile(99, 100), Some(20_000));
        assert_eq!(hist(&values).quantile(95, 100), Some(0));
    }

    #[test]
    fn merge_is_order_independent() {
        let a = hist(&[1, 2, 3, -5, 100]);
        let b = hist(&[2, 2, 50, 15, 16]);
        let mut ab = a.clone();
        ab.merge(&b);
        let mut ba = b;
        ba.merge(&a);
        assert_eq!(ab.iter().collect::<Vec<_>>(), ba.iter().collect::<Vec<_>>());
        assert_eq!(ab.count(), 10);
        assert_eq!(ab.quantile(1, 2), Some(2));
        // Merging into a histogram with another chunk size keeps the values.
        let mut wide = ExactHist::new(11);
        wide.merge(&ab);
        assert_eq!(
            wide.iter().collect::<Vec<_>>(),
            ab.iter().collect::<Vec<_>>()
        );
        assert_eq!((wide.max(), wide.quantile(0, 1)), (Some(100), Some(-5)));
        let mut extreme = ExactHist::new(11);
        extreme.record(i64::MAX);
        extreme.record(i64::MIN);
        assert_eq!(
            (extreme.quantile(0, 1), extreme.max()),
            (Some(i64::MIN), Some(i64::MAX))
        );
    }
}
