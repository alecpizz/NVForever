//! The gem's KD-tree (`KdTree.cpp`): one level per feature dimension, each split at the
//! median of the frames that reach it, down to `max_depth` levels or fewer than twice
//! `min_frames` frames; leaves under `min_frames` frames merged away. A query walks down
//! by the medians and returns the frames of the node it stops at (no backtracking).

/// A node: its split (dimension = its depth) and children; frames kept only where a
/// query can stop.
#[derive(Debug, Clone)]
struct Node {
    left: Option<usize>,
    right: Option<usize>,
    parent: Option<usize>,
    median: f32,
    dimension: usize,
    frames: Vec<u32>,
    alive: bool,
}

#[derive(Debug, Clone, Default)]
pub struct KdTree {
    nodes: Vec<Node>,
    dims: usize,
}

impl KdTree {
    /// Build over `frames` (row indices), reading dimension `d` of a row through
    /// `value(row, d)`.
    pub fn build(frames: &[u32], dims: usize, max_depth: usize, min_frames: usize, value: impl Fn(u32, usize) -> f32) -> KdTree {
        let mut t = KdTree { nodes: Vec::new(), dims };
        if frames.is_empty() || dims == 0 {
            return t;
        }
        let max_dims = dims.min(max_depth);
        // Depth first, left before right, as the gem.
        let mut stack: Vec<(Option<usize>, bool, usize)> = vec![(None, true, 0)];
        while let Some((parent, left, dimension)) = stack.pop() {
            let id = t.nodes.len();
            let own: Vec<u32> = match parent {
                None => frames.to_vec(),
                Some(p) => {
                    let (pd, m) = (t.nodes[p].dimension, t.nodes[p].median);
                    t.nodes[p].frames.iter().copied().filter(|&f| (value(f, pd) <= m) == left).collect()
                }
            };
            let mut vals: Vec<f32> = own.iter().map(|&f| value(f, dimension.min(dims - 1))).collect();
            let median = if vals.is_empty() {
                0.0
            } else {
                let mid = vals.len() / 2;
                *vals.select_nth_unstable_by(mid, |a, b| a.total_cmp(b)).1
            };
            let split = own.len() >= min_frames * 2 && dimension < max_dims;
            t.nodes.push(Node { left: None, right: None, parent, median, dimension, frames: own, alive: true });
            if let Some(p) = parent {
                if left {
                    t.nodes[p].left = Some(id);
                } else {
                    t.nodes[p].right = Some(id);
                }
            }
            if split {
                // The right child is pushed first so the left is built first.
                stack.push((Some(id), false, dimension + 1));
                stack.push((Some(id), true, dimension + 1));
            }
        }
        // Small leaves merge into their parents (removed; the parent keeps its frames).
        let small: Vec<usize> = (0..t.nodes.len()).filter(|&i| t.is_leaf(i) && t.nodes[i].frames.len() < min_frames).collect();
        if t.nodes.len() >= 2 {
            for i in small {
                t.remove(i);
            }
        }
        // Frames only where a query stops: not at a node with both children.
        for n in t.nodes.iter_mut().filter(|n| n.alive && n.left.is_some() && n.right.is_some()) {
            n.frames = Vec::new();
        }
        let empty: Vec<usize> = (0..t.nodes.len()).filter(|&i| t.nodes[i].alive && t.is_leaf(i) && t.nodes[i].frames.is_empty() && t.nodes[i].parent.is_some()).collect();
        for i in empty {
            t.remove(i);
        }
        t
    }

    fn is_leaf(&self, i: usize) -> bool {
        self.nodes[i].left.is_none() && self.nodes[i].right.is_none()
    }

    fn remove(&mut self, i: usize) {
        if let Some(p) = self.nodes[i].parent {
            if self.nodes[p].left == Some(i) {
                self.nodes[p].left = None;
            }
            if self.nodes[p].right == Some(i) {
                self.nodes[p].right = None;
            }
        }
        self.nodes[i].alive = false;
        self.nodes[i].frames = Vec::new();
    }

    pub fn dims(&self) -> usize {
        self.dims
    }

    /// Leaves and their average size, for the log.
    pub fn stats(&self) -> (usize, usize) {
        let leaves: Vec<usize> = (0..self.nodes.len()).filter(|&i| self.nodes[i].alive && !self.nodes[i].frames.is_empty()).collect();
        let total: usize = leaves.iter().map(|&i| self.nodes[i].frames.len()).sum();
        (leaves.len(), if leaves.is_empty() { 0 } else { total / leaves.len() })
    }

    /// The frames near `q` (one value per dimension).
    pub fn nearest(&self, q: &[f32]) -> &[u32] {
        if self.nodes.is_empty() {
            return &[];
        }
        let mut cur = 0;
        for &v in q.iter().take(self.dims) {
            let n = &self.nodes[cur];
            let next = match (n.left, n.right) {
                (Some(l), Some(r)) => Some(if v <= n.median { l } else { r }),
                (None, None) => None,
                (Some(l), None) => (v <= n.median).then_some(l),
                (None, Some(r)) => (v > n.median).then_some(r),
            };
            match next {
                Some(c) => cur = c,
                None => return &self.nodes[cur].frames,
            }
        }
        &self.nodes[cur].frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_medians_and_finds_the_side() {
        // 4000 frames on a line in 2 dimensions: two levels of splits, leaves of 1000.
        let frames: Vec<u32> = (0..4000).collect();
        let t = KdTree::build(&frames, 2, 15, 1000, |f, d| if d == 0 { f as f32 } else { (f % 2) as f32 });
        let low = t.nearest(&[10.0, 0.0]);
        assert!(!low.is_empty() && low.iter().all(|&f| f <= 2000));
        let high = t.nearest(&[3900.0, 1.0]);
        assert!(!high.is_empty() && high.iter().all(|&f| f > 2000));
        // The median (frame 2000) goes left: 2001 frames split again, 1999 do not.
        let (leaves, avg) = t.stats();
        assert_eq!(leaves, 3);
        assert_eq!(avg, 4000 / 3);
    }
}
