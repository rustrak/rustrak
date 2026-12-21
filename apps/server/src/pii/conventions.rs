//! How personal an attribute is, by `sentry-conventions`' `apply_scrubbing`:
//! `auto` is [`Pii::True`], `manual` [`Pii::Maybe`], `never` [`Pii::False`].
//! An attribute it does not know is [`Pii::True`].

use std::collections::HashMap;
use std::sync::LazyLock;

use super::conventions_table::ATTRIBUTES;
use super::schema::Pii;

/// The attributes by segment, `<key>` standing for any one segment.
#[derive(Default)]
struct Node {
    pii: Option<Pii>,
    children: HashMap<&'static str, Node>,
}

const ANY_SEGMENT: &str = "<key>";

static TREE: LazyLock<Node> = LazyLock::new(|| {
    let mut root = Node::default();
    for (key, pii) in ATTRIBUTES {
        let node = key.split('.').fold(&mut root, |node, segment| {
            node.children.entry(segment).or_default()
        });
        node.pii = Some(*pii);
    }
    root
});

impl Node {
    /// A segment as written first, then as `<key>`.
    fn find(&self, mut segments: std::str::Split<'_, char>) -> Option<Pii> {
        let Some(segment) = segments.next() else {
            return self.pii;
        };
        self.children
            .get(segment)
            .filter(|_| segment != ANY_SEGMENT)
            .and_then(|child| child.find(segments.clone()))
            .or_else(|| self.children.get(ANY_SEGMENT)?.find(segments))
    }
}

/// What `sentry-conventions` says of `key`, if it knows it.
pub(super) fn known(key: &str) -> Option<Pii> {
    TREE.find(key.split('.'))
}

/// A key of a span's `data`.
pub(super) fn span_data(key: &str) -> Pii {
    known(key).unwrap_or(Pii::True)
}
