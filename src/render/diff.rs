//! Retain the drawing commands' fingerprints by logical bounds. Inserting or
//! removing a row does not invalidate everything following it in draw order.
use super::{Box2D, HEIGHT, WIDTH};
use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
};

#[derive(Default)]
pub struct DisplayList(BTreeMap<Box2D, DefaultHasher>);

impl DisplayList {
    pub(super) fn record(&mut self, area: Box2D, item: impl Hash) {
        item.hash(self.0.entry(area).or_default());
    }

    pub fn changes(&self, next: &Self) -> Vec<Box2D> {
        let mut dirty = Vec::new();
        for (area, value) in &self.0 {
            if next
                .0
                .get(area)
                .is_none_or(|new| new.finish() != value.finish())
            {
                invalidate(&mut dirty, *area);
            }
        }
        for area in next.0.keys() {
            if !self.0.contains_key(area) {
                invalidate(&mut dirty, *area);
            }
        }
        dirty
    }
}

fn invalidate(dirty: &mut Vec<Box2D>, [x, y, w, h]: Box2D) {
    // Include anti-aliased outlines on both sides of the logical boundary.
    let (mut l, mut t) = ((x - 2).max(0), (y - 2).max(0));
    let (mut r, mut b) = ((x + w + 2).min(WIDTH), (y + h + 2).min(HEIGHT));
    while let Some(i) = dirty
        .iter()
        .position(|&[x, y, w, h]| x <= r && x + w >= l && y <= b && y + h >= t)
    {
        let [x, y, w, h] = dirty.swap_remove(i);
        l = l.min(x);
        t = t.min(y);
        r = r.max(x + w);
        b = b.max(y + h);
    }
    dirty.push([l, t, r - l, b - t]);
}
