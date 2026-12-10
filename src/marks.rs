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
}

impl Marks {
    pub fn ranges(&self) -> &[Range] {
        &self.ranges
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Marks::default();
    }

    pub fn total(&self) -> f64 {
        self.ranges.iter().map(Range::len).sum()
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

    pub fn replace(&mut self, index: usize, r: Range) {
        let mut rest = self.ranges.clone();
        rest.remove(index);
        let next = if r.len() > 0.0 { merge(&rest, r) } else { rest };
        if next != self.ranges {
            self.commit(next);
        }
    }

    pub fn remove_at(&mut self, t: f64) -> bool {
        let Some(i) = self.ranges.iter().position(|r| r.contains(t)) else {
            return false;
        };
        let mut next = self.ranges.clone();
        next.remove(i);
        self.commit(next);
        true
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

fn merge(ranges: &[Range], r: Range) -> Vec<Range> {
    let mut merged = r;
    let mut out = Vec::with_capacity(ranges.len() + 1);
    for &x in ranges {
        if x.end < merged.start || x.start > merged.end {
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
