#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub start: f64,
    pub end: f64,
}

impl Range {
    pub fn new(a: f64, b: f64) -> Self {
        Range { start: a.min(b), end: a.max(b) }
    }

    pub fn len(&self) -> f64 {
        self.end - self.start
    }

    pub fn contains(&self, t: f64) -> bool {
        t >= self.start && t <= self.end
    }
}

/// Sorted, non-overlapping kept ranges with undo history.
#[derive(Default)]
pub struct Marks {
    ranges: Vec<Range>,
    undo: Vec<Vec<Range>>,
    redo: Vec<Vec<Range>>,
    edit_base: Option<Vec<Range>>,
}

impl Marks {
    /// Replaces everything, history included.
    pub fn reset(&mut self, ranges: Vec<Range>) {
        *self = Marks { ranges, ..Marks::default() };
    }

    pub fn ranges(&self) -> &[Range] {
        &self.ranges
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn total(&self) -> f64 {
        self.ranges.iter().map(Range::len).sum()
    }

    /// At the boundary of two touching ranges, the one that starts there wins.
    pub fn index_at(&self, t: f64) -> Option<usize> {
        self.ranges.iter().rposition(|r| r.contains(t))
    }

    /// Ranges as they would look if `r` were added now.
    pub fn preview(&self, r: Range) -> Vec<Range> {
        merge(&self.ranges, r)
    }

    pub fn add(&mut self, r: Range) {
        if r.len() <= 0.0 {
            return;
        }
        let next = merge(&self.ranges, r);
        if next != self.ranges {
            self.commit(next);
        }
    }

    /// Splits the range containing `t` in two; each half must be at least `min_len` long.
    pub fn split(&mut self, t: f64, min_len: f64) -> bool {
        let Some(i) = self.index_at(t) else { return false };
        let r = self.ranges[i];
        if t - r.start < min_len || r.end - t < min_len {
            return false;
        }
        let mut next = self.ranges.clone();
        next[i] = Range { start: r.start, end: t };
        next.insert(i + 1, Range { start: t, end: r.end });
        self.commit(next);
        true
    }

    pub fn remove_at(&mut self, t: f64) -> bool {
        let Some(i) = self.index_at(t) else { return false };
        let mut next = self.ranges.clone();
        next.remove(i);
        self.commit(next);
        true
    }

    /// Groups the following `set_edge` calls into one undo step, closed by `end_edit`.
    pub fn begin_edit(&mut self) {
        self.edit_base = Some(self.ranges.clone());
    }

    pub fn end_edit(&mut self) {
        if let Some(base) = self.edit_base.take()
            && base != self.ranges
        {
            self.undo.push(base);
            self.redo.clear();
        }
    }

    /// Moves one edge of range `i` towards `t`, stopping at its neighbours, the video bounds
    /// `[0, max]`, and `min_len` from its other edge. Returns where the edge ended up.
    pub fn set_edge(&mut self, i: usize, start: bool, t: f64, min_len: f64, max: f64) -> f64 {
        let r = self.ranges[i];
        if start {
            let lo = if i == 0 { 0.0 } else { self.ranges[i - 1].end };
            let t = t.clamp(lo, (r.end - min_len).max(lo));
            self.ranges[i].start = t;
            t
        } else {
            let hi = self.ranges.get(i + 1).map_or(max, |n| n.start);
            let t = t.clamp((r.start + min_len).min(hi), hi);
            self.ranges[i].end = t;
            t
        }
    }

    /// Moves range `i` by `delta` without resizing it, stopping at its neighbours and `[0, max]`.
    pub fn shift(&mut self, i: usize, delta: f64, max: f64) {
        let r = self.ranges[i];
        let lo = if i == 0 { 0.0 } else { self.ranges[i - 1].end };
        let hi = self.ranges.get(i + 1).map_or(max, |n| n.start);
        let delta = delta.clamp(lo - r.start, (hi - r.end).max(lo - r.start));
        self.ranges[i] = Range { start: r.start + delta, end: r.end + delta };
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(&mut self.ranges, prev));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(&mut self.ranges, next));
        true
    }

    fn commit(&mut self, next: Vec<Range>) {
        self.undo.push(std::mem::replace(&mut self.ranges, next));
        self.redo.clear();
    }
}

/// Adds `r`, joining it with every range it overlaps. Ranges that only touch stay separate.
fn merge(ranges: &[Range], r: Range) -> Vec<Range> {
    let mut merged = r;
    let mut out = Vec::with_capacity(ranges.len() + 1);
    for &x in ranges {
        if x.end <= merged.start || x.start >= merged.end {
            out.push(x);
        } else {
            merged = Range { start: merged.start.min(x.start), end: merged.end.max(x.end) };
        }
    }
    out.push(merged);
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(a: f64, b: f64) -> Range {
        Range::new(a, b)
    }

    #[test]
    fn inside_existing_does_nothing() {
        let mut m = Marks::default();
        m.add(r(10.0, 20.0));
        m.add(r(12.0, 15.0));
        assert_eq!(m.ranges(), &[r(10.0, 20.0)]);
        assert_eq!(m.undo.len(), 1);
    }

    #[test]
    fn overlapping_extends() {
        let mut m = Marks::default();
        m.add(r(10.0, 20.0));
        m.add(r(15.0, 30.0));
        m.add(r(5.0, 12.0));
        assert_eq!(m.ranges(), &[r(5.0, 30.0)]);
    }

    #[test]
    fn spanning_merges_several() {
        let mut m = Marks::default();
        m.add(r(0.0, 1.0));
        m.add(r(10.0, 20.0));
        m.add(r(30.0, 40.0));
        m.add(r(15.0, 35.0));
        assert_eq!(m.ranges(), &[r(0.0, 1.0), r(10.0, 40.0)]);
    }

    #[test]
    fn split_makes_two_independent_ranges() {
        let mut m = Marks::default();
        m.reset(vec![r(0.0, 10.0)]);
        assert!(m.split(4.0, 0.1));
        assert_eq!(m.ranges(), &[r(0.0, 4.0), r(4.0, 10.0)]);
        assert!(!m.split(4.05, 0.1));
        assert_eq!(m.index_at(4.0), Some(1));
        m.add(r(1.0, 2.0));
        assert_eq!(m.ranges().len(), 2);
        m.undo();
        assert_eq!(m.ranges(), &[r(0.0, 10.0)]);
    }

    #[test]
    fn edges_stop_at_neighbours_and_min_len() {
        let mut m = Marks::default();
        m.reset(vec![r(0.0, 4.0), r(6.0, 10.0)]);
        m.begin_edit();
        assert_eq!(m.set_edge(1, true, 2.0, 0.5, 12.0), 4.0);
        assert_eq!(m.set_edge(0, false, 9.0, 0.5, 12.0), 4.0);
        assert_eq!(m.set_edge(1, false, 99.0, 0.5, 12.0), 12.0);
        assert_eq!(m.set_edge(1, false, 1.0, 0.5, 12.0), 4.5);
        m.end_edit();
        assert_eq!(m.ranges(), &[r(0.0, 4.0), r(4.0, 4.5)]);
        m.undo();
        assert_eq!(m.ranges(), &[r(0.0, 4.0), r(6.0, 10.0)]);
    }

    #[test]
    fn shift_keeps_length_and_stops_at_neighbours() {
        let mut m = Marks::default();
        m.reset(vec![r(0.0, 2.0), r(4.0, 6.0), r(9.0, 10.0)]);
        m.shift(1, 1.5, 12.0);
        assert_eq!(m.ranges()[1], r(5.5, 7.5));
        m.shift(1, 5.0, 12.0);
        assert_eq!(m.ranges()[1], r(7.0, 9.0));
        m.shift(1, -10.0, 12.0);
        assert_eq!(m.ranges()[1], r(2.0, 4.0));
        m.shift(2, 5.0, 12.0);
        assert_eq!(m.ranges()[2], r(11.0, 12.0));
    }

    #[test]
    fn unchanged_edit_adds_no_history() {
        let mut m = Marks::default();
        m.reset(vec![r(0.0, 4.0)]);
        m.begin_edit();
        m.end_edit();
        assert!(!m.undo());
    }

    #[test]
    fn undo_redo_and_remove() {
        let mut m = Marks::default();
        m.add(r(0.0, 5.0));
        m.add(r(10.0, 15.0));
        assert!(m.remove_at(12.0));
        assert_eq!(m.ranges(), &[r(0.0, 5.0)]);
        m.undo();
        assert_eq!(m.ranges().len(), 2);
        m.redo();
        assert_eq!(m.ranges().len(), 1);
        assert!(!m.remove_at(7.0));
    }
}
