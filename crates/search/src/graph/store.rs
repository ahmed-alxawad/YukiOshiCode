//! The graph itself: files as nodes, relations as edges, symbols kept in the order they were added.
//! Every query returns the same results, in the same order, as the TypeScript `GraphStore`.

use std::collections::{HashMap, HashSet};

use super::collate::locale_compare;
use super::{ImportantFile, Neighbor, Relation, Symbol};
use crate::paths::js_trim;

#[derive(Debug, Clone)]
struct Edge {
    to: String,
    relation: Relation,
}

/// The relation seen from the other end of an edge.
fn inverse(relation: Relation) -> Relation {
    match relation {
        Relation::Imports => Relation::ImportedBy,
        Relation::ImportedBy => Relation::Imports,
        Relation::Calls => Relation::CalledBy,
        Relation::CalledBy => Relation::Calls,
        Relation::Tests => Relation::TestedBy,
        Relation::TestedBy => Relation::Tests,
        Relation::Contains | Relation::Related => Relation::Related,
    }
}

#[derive(Debug, Default)]
pub struct GraphStore {
    adjacency: HashMap<String, Vec<Edge>>,
    symbols: Vec<Symbol>,
    edge_count: usize,
}

impl GraphStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_file(&mut self, path: &str) {
        self.adjacency.entry(path.to_string()).or_default();
    }

    /// Adds a link and its inverse. A file linked to itself is not a link, and a repeated link is ignored.
    pub fn add_edge(&mut self, from: &str, to: &str, relation: Relation) {
        if from == to {
            return;
        }
        self.add_file(from);
        self.add_file(to);
        let duplicate = self
            .adjacency
            .get(from)
            .is_some_and(|edges| edges.iter().any(|e| e.to == to && e.relation == relation));
        if duplicate {
            return;
        }
        self.adjacency
            .entry(from.to_string())
            .or_default()
            .push(Edge { to: to.to_string(), relation });
        self.adjacency
            .entry(to.to_string())
            .or_default()
            .push(Edge { to: from.to_string(), relation: inverse(relation) });
        self.edge_count += 1;
    }

    pub fn add_symbol(&mut self, symbol: Symbol) {
        self.add_file(&symbol.path);
        self.symbols.push(symbol);
    }

    pub fn node_count(&self) -> usize {
        self.adjacency.len()
    }

    pub fn edge_count(&self) -> usize {
        self.edge_count
    }

    /// Symbols whose name contains the text, exact and prefix matches first. An export alone is not a match.
    pub fn find_symbols(&self, text: &str, limit: usize) -> Vec<Symbol> {
        let needle = js_trim(text).to_lowercase();
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut scored: Vec<(f64, usize, &Symbol)> = self
            .symbols
            .iter()
            .filter_map(|symbol| {
                let name = symbol.name.to_lowercase();
                let rank = if name == needle {
                    3
                } else if name.starts_with(&needle) {
                    2
                } else if name.contains(&needle) {
                    1
                } else {
                    0
                };
                (rank > 0).then(|| {
                    let bonus = if symbol.exported == Some(true) { 0.5 } else { 0.0 };
                    (f64::from(rank) + bonus, symbol.name.encode_utf16().count(), symbol)
                })
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.into_iter().take(limit).map(|(_, _, symbol)| symbol.clone()).collect()
    }

    /// Files within `depth` links, breadth first. The relation is the edge's own for direct links and the
    /// relation of the first hop for longer ones.
    pub fn neighbors(&self, path: &str, depth: usize, limit: usize) -> Vec<Neighbor> {
        if depth == 0 || limit == 0 {
            return Vec::new();
        }
        let mut output = Vec::new();
        let mut seen: HashSet<String> = HashSet::from([path.to_string()]);
        let mut frontier: Vec<(String, Relation)> = vec![(path.to_string(), Relation::Related)];
        let mut distance = 1;
        while distance <= depth && !frontier.is_empty() {
            let mut next = Vec::new();
            for (node, node_relation) in &frontier {
                for edge in self.adjacency.get(node).map(Vec::as_slice).unwrap_or_default() {
                    if !seen.insert(edge.to.clone()) {
                        continue;
                    }
                    let relation = if distance == 1 { edge.relation } else { *node_relation };
                    let via = (distance > 1).then(|| node.clone());
                    output.push(Neighbor { path: edge.to.clone(), relation, distance, via });
                    next.push((edge.to.clone(), relation));
                    if output.len() >= limit {
                        return output;
                    }
                }
            }
            frontier = next;
            distance += 1;
        }
        output
    }

    /// The shortest chain of files from one to another, both ends included, or `None` when there is none within `max_depth`.
    pub fn shortest_path(&self, from: &str, to: &str, max_depth: usize) -> Option<Vec<String>> {
        if !self.adjacency.contains_key(from) || !self.adjacency.contains_key(to) {
            return None;
        }
        let mut previous: HashMap<String, Option<String>> =
            HashMap::from([(from.to_string(), None)]);
        let mut frontier = vec![from.to_string()];
        for _ in 0..max_depth {
            if frontier.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for node in &frontier {
                for edge in self.adjacency.get(node).map(Vec::as_slice).unwrap_or_default() {
                    if previous.contains_key(&edge.to) {
                        continue;
                    }
                    previous.insert(edge.to.clone(), Some(node.clone()));
                    if edge.to == to {
                        return Some(rebuild_path(&previous, to, node));
                    }
                    next.push(edge.to.clone());
                }
            }
            frontier = next;
        }
        None
    }

    /// Files with the most links, most first; ties are ordered by path with the locale order.
    pub fn important_files(&self, limit: usize) -> Vec<ImportantFile> {
        let mut items: Vec<ImportantFile> = self
            .adjacency
            .iter()
            .map(|(path, edges)| ImportantFile { path: path.clone(), score: edges.len() })
            .filter(|item| item.score > 0)
            .collect();
        items.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| locale_compare(&a.path, &b.path)));
        items.truncate(limit);
        items
    }
}

/// Walks back from the last node to the start, then returns the chain from start to end.
fn rebuild_path(previous: &HashMap<String, Option<String>>, to: &str, last: &str) -> Vec<String> {
    let mut result = vec![to.to_string()];
    let mut cursor = Some(last.to_string());
    while let Some(node) = cursor {
        cursor = previous.get(&node).cloned().flatten();
        result.insert(0, node);
    }
    result
}
