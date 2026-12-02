//! Local 1-hop graph around a note: immediate outgoing and incoming neighbours
//! placed on an ellipse around the centre node, ready to draw in any UI.

use {
    super::Index,
    crate::Error,
    rusqlite::OptionalExtension,
    serde::Serialize,
    std::{collections::BTreeMap, f64::consts::PI},
};

const BOX_WIDTH: f64 = 320.0;
const BOX_HEIGHT: f64 = 180.0;
const CENTRE_X: f64 = 160.0;
const CENTRE_Y: f64 = 90.0;
const RADIUS: f64 = 62.0;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GraphNode {
    pub path: String,
    pub title: String,
    pub kind: Option<String>,
    pub x: f64,
    pub y: f64,
    pub out: bool,
    pub inward: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LocalGraph {
    pub centre: GraphNode,
    pub neighbours: Vec<GraphNode>,
    pub total: usize,
    pub width: f64,
    pub height: f64,
}

impl Index {
    /// Computes the 1-hop neighbourhood around `path`, placing up to `max_neighbours`
    /// (default 12) nodes on an ellipse around the centre. Excludes `tagged` links
    /// and `day` notes so the graph highlights conceptual relationships.
    pub fn local_graph(
        &self,
        path: &str,
        max_neighbours: usize,
    ) -> Result<Option<LocalGraph>, Error> {
        let found: Option<(i64, String, Option<String>)> = self
            .db
            .query_row(
                "SELECT id, title, kind FROM notes WHERE path = ?1",
                [path],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((id, title, kind)) = found else {
            return Ok(None);
        };

        let mut map: BTreeMap<String, (String, Option<String>, bool, bool)> = BTreeMap::new();

        // Outgoing links.
        {
            let mut stmt = self.db.prepare_cached(
                "SELECT DISTINCT d.path, d.title, d.kind
                 FROM links l
                 JOIN notes d ON d.id = l.dst
                 WHERE l.note = ?1 AND l.dst != ?1
                   AND COALESCE(lower(l.property), '') != 'tagged'
                   AND COALESCE(lower(d.kind), '') != 'day'",
            )?;
            let rows = stmt.query_map([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            for row in rows {
                let (nb_path, nb_title, nb_kind) = row?;
                let entry = map
                    .entry(nb_path)
                    .or_insert((nb_title, nb_kind, false, false));
                entry.2 = true;
            }
        }

        // Incoming links.
        {
            let mut stmt = self.db.prepare_cached(
                "SELECT DISTINCT s.path, s.title, s.kind
                 FROM links l
                 JOIN notes s ON s.id = l.note
                 WHERE l.dst = ?1 AND l.note != ?1
                   AND COALESCE(lower(l.property), '') != 'tagged'
                   AND COALESCE(lower(s.kind), '') != 'day'",
            )?;
            let rows = stmt.query_map([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            for row in rows {
                let (nb_path, nb_title, nb_kind) = row?;
                let entry = map
                    .entry(nb_path)
                    .or_insert((nb_title, nb_kind, false, false));
                entry.3 = true;
            }
        }

        let mut entries: Vec<(String, String, Option<String>, bool, bool)> = map
            .into_iter()
            .map(|(p, (t, k, out, inward))| (p, t, k, out, inward))
            .collect();
        entries.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });

        let total = entries.len();
        let cap = max_neighbours.clamp(1, 32);
        let shown: Vec<_> = entries.into_iter().take(cap).collect();
        let count = shown.len().max(1) as f64;
        let neighbours: Vec<GraphNode> = shown
            .into_iter()
            .enumerate()
            .map(|(idx, (nb_path, nb_title, nb_kind, out, inward))| {
                let angle = -PI / 2.0 + (2.0 * PI * idx as f64) / count;
                let x = (CENTRE_X + RADIUS * angle.cos() * 1.6).round();
                let y = (CENTRE_Y + RADIUS * angle.sin()).round();
                GraphNode {
                    path: nb_path,
                    title: nb_title,
                    kind: nb_kind,
                    x,
                    y,
                    out,
                    inward,
                }
            })
            .collect();

        Ok(Some(LocalGraph {
            centre: GraphNode {
                path: path.to_string(),
                title,
                kind,
                x: CENTRE_X,
                y: CENTRE_Y,
                out: false,
                inward: false,
            },
            neighbours,
            total,
            width: BOX_WIDTH,
            height: BOX_HEIGHT,
        }))
    }
}
