//! Only forms waiting on forward references can still participate in a cycle.
//! Track their reverse edges so completing a leaf releases the entire ready
//! part of the graph. No page, stream or resource name is retained.
use crate::writer::invalid;
use pdf_writer::Ref;
use std::{collections::BTreeMap, io::Result};

#[derive(Default)]
struct Pending {
    missing: usize,
    parents: Vec<Ref>,
}

#[derive(Default)]
pub(crate) struct FormDependencies(BTreeMap<Ref, Pending>);

impl FormDependencies {
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn define(
        &mut self,
        id: Ref,
        children: impl Iterator<Item = Ref>,
        reserved: impl Fn(Ref) -> bool,
    ) {
        let mut missing = 0;
        for child in children {
            if reserved(child) || self.0.contains_key(&child) {
                self.0.entry(child).or_default().parents.push(id);
                missing += 1;
            }
        }
        if missing == 0 {
            self.resolved(id);
        } else {
            self.0.entry(id).or_default().missing = missing;
        }
    }

    // Imported and caller-written objects are opaque leaves. The caller is
    // responsible for any references inside their raw content.
    pub(crate) fn resolved(&mut self, id: Ref) {
        let Some(leaf) = self.0.remove(&id) else {
            return;
        };
        debug_assert_eq!(leaf.missing, 0);
        let mut ready = leaf.parents;
        while let Some(parent) = ready.pop() {
            let node = self.0.get_mut(&parent).expect("waiting form");
            node.missing -= 1;
            if node.missing == 0 {
                ready.extend(self.0.remove(&parent).unwrap().parents);
            }
        }
    }

    pub(crate) fn finish(self) -> Result<()> {
        if self.0.values().any(|node| node.missing == 0) {
            return Err(invalid("undefined form reference"));
        }
        if !self.0.is_empty() {
            return Err(invalid("cyclic form references"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_forward_chain_releases_all_edges_when_leaf_arrives() {
        let mut graph = FormDependencies::default();
        for i in 1..=10_000 {
            graph.define(Ref::new(i), std::iter::once(Ref::new(i + 1)), |_| true);
        }
        assert_eq!(graph.0.len(), 10_001);
        graph.resolved(Ref::new(10_001));
        assert!(graph.0.is_empty());
        for i in 10_002..=20_000 {
            graph.define(Ref::new(i), std::iter::once(Ref::new(i - 1)), |_| false);
        }
        assert!(graph.0.is_empty());
    }

    #[test]
    fn shared_leaf_releases_only_finished_branches() {
        let mut graph = FormDependencies::default();
        let [a, b, c, d, e] = [1, 2, 3, 4, 5].map(Ref::new);
        graph.define(a, [c, d].into_iter(), |_| true);
        graph.define(b, [c].into_iter(), |_| true);
        graph.define(e, [a, b].into_iter(), |_| false);
        graph.resolved(c);
        assert_eq!(graph.0.len(), 3);
        assert_eq!(graph.0[&e].missing, 1);
        assert_eq!(graph.0[&a].missing, 1);
        graph.resolved(d);
        assert!(graph.0.is_empty());
    }
}
