//! Persistent AVL index. End edges sort before starts. Subtree prefix sums
//! give exact polyphony even for an edit spanning the whole timeline.
use super::{Arc, Event};

type Key = (u64, bool, u64);

#[derive(Clone, Default)]
pub(super) struct Timeline(Option<Arc<Node>>);

#[derive(Clone)]
struct Node {
    key: Key,
    event: Option<Arc<Event>>,
    left: Timeline,
    right: Timeline,
    height: i32,
    sum: i32,
    peak: i32,
    end: u64,
}

impl Node {
    fn refresh(&mut self) {
        let after = self.left.sum() + if self.key.1 { 1 } else { -1 };
        self.height = 1 + self.left.height().max(self.right.height());
        self.peak = self.left.peak().max(after + self.right.peak());
        self.sum = after + self.right.sum();
        self.end = self
            .left
            .end()
            .max(self.right.end())
            .max(self.event.as_ref().map_or(0, |e| e.stop));
    }
}

impl Timeline {
    fn height(&self) -> i32 {
        self.0.as_ref().map_or(0, |n| n.height)
    }
    fn sum(&self) -> i32 {
        self.0.as_ref().map_or(0, |n| n.sum)
    }
    fn end(&self) -> u64 {
        self.0.as_ref().map_or(0, |n| n.end)
    }
    pub fn peak(&self) -> i32 {
        self.0.as_ref().map_or(0, |n| n.peak)
    }

    fn root(&mut self) -> &mut Node {
        Arc::make_mut(self.0.as_mut().unwrap())
    }
    fn balance(&self) -> i32 {
        self.0
            .as_ref()
            .map_or(0, |n| n.left.height() - n.right.height())
    }
    fn rotate(&mut self, right: bool) {
        let mut old = std::mem::take(self);
        let node = old.root();
        let child = if right {
            &mut node.left
        } else {
            &mut node.right
        };
        *self = std::mem::take(child);
        let parent = self.root();
        let branch = if right {
            &mut parent.right
        } else {
            &mut parent.left
        };
        *child = std::mem::take(branch);
        node.refresh();
        *branch = old;
        parent.refresh();
    }

    fn change(&mut self, key: Key, value: Option<Option<Arc<Event>>>) {
        let Some(n) = &mut self.0 else {
            let mut node = Node {
                key,
                event: value.unwrap(),
                left: Self::default(),
                right: Self::default(),
                height: 0,
                sum: 0,
                peak: 0,
                end: 0,
            };
            node.refresh();
            self.0 = Some(Arc::new(node));
            return;
        };
        let n = Arc::make_mut(n);
        match key.cmp(&n.key) {
            std::cmp::Ordering::Less => n.left.change(key, value),
            std::cmp::Ordering::Greater => n.right.change(key, value),
            std::cmp::Ordering::Equal => {
                if n.left.0.is_none() {
                    *self = std::mem::take(&mut n.right);
                    return;
                }
                let Some(mut next) = n.right.0.as_ref() else {
                    *self = std::mem::take(&mut n.left);
                    return;
                };
                while let Some(l) = &next.left.0 {
                    next = l;
                }
                n.key = next.key;
                n.event = next.event.clone();
                n.right.change(n.key, None);
            }
        }
        n.refresh();
        if self.balance() > 1 {
            if self.root().left.balance() < 0 {
                self.root().left.rotate(false);
            }
            self.rotate(true);
        } else if self.balance() < -1 {
            if self.root().right.balance() > 0 {
                self.root().right.rotate(true);
            }
            self.rotate(false);
        }
    }
    pub fn put(&mut self, id: u64, e: Arc<Event>) {
        self.change((e.stop, false, id), Some(None));
        self.change((e.start, true, id), Some(Some(e)));
    }
    pub fn remove(&mut self, id: u64, e: &Event) {
        self.change((e.stop, false, id), None);
        self.change((e.start, true, id), None);
    }
    pub fn active(&self, frame: u64, visit: &mut impl FnMut(&Event)) {
        if let Some(n) = &self.0 {
            if n.end <= frame {
                return;
            }
            n.left.active(frame, visit);
            if n.key.0 <= frame {
                if let Some(e) = &n.event {
                    if frame < e.stop {
                        visit(e);
                    }
                }
                n.right.active(frame, visit);
            }
        }
    }
}
