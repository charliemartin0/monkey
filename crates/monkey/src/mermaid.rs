//! A flowchart out of a mermaid fence, and where to put its boxes.
//!
//! Two hundred lines of parsing and arithmetic, no dependency: enough for `graph TD` with
//! `A[Label] --> B[Label]`, which is what a plan or a report writes. Anything else is refused,
//! and the window then shows the fence as code and says so.

/// One box in the diagram: the id mermaid writes and the label a person reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub label: String,
}

/// A flowchart: its nodes, the arrows between them, and which way it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagram {
    pub nodes: Vec<Node>,
    pub edges: Vec<(usize, usize)>,
    pub left_to_right: bool,
}

/// A box placed on the surface, in points from the top-left corner.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A diagram drawn: its boxes, the arrows between them, and the surface they need.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    pub boxes: Vec<Placed>,
    pub lines: Vec<([f32; 2], [f32; 2])>,
    pub width: f32,
    pub height: f32,
}

const BOX_H: f32 = 28.0;
const RANK_GAP: f32 = 30.0;
const NODE_GAP: f32 = 14.0;
const PAD: f32 = 2.0;

/// Reads a mermaid flowchart. Text that is not one is refused with a reason.
pub fn parse(source: &str) -> Result<Diagram, String> {
    let mut direction = None;
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<(usize, usize)> = Vec::new();

    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if direction.is_none() {
            direction = Some(read_direction(line)?);
            continue;
        }
        for statement in line.split(';') {
            let statement = statement.trim();
            if statement.is_empty() {
                continue;
            }
            read_statement(statement, &mut nodes, &mut edges)?;
        }
    }

    let direction = direction.ok_or_else(|| "a mermaid diagram starts with `graph` or `flowchart`".to_string())?;
    if nodes.is_empty() {
        return Err("the flowchart has no nodes".to_string());
    }
    Ok(Diagram {
        nodes,
        edges,
        left_to_right: matches!(direction, Direction::LeftToRight | Direction::RightToLeft),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Down,
    LeftToRight,
    RightToLeft,
    Up,
}

fn read_direction(line: &str) -> Result<Direction, String> {
    let mut words = line.split_whitespace();
    let head = words.next().unwrap_or_default().to_ascii_lowercase();
    if head != "graph" && head != "flowchart" {
        return Err(format!("{line:?} is not a flowchart header"));
    }
    let direction = words.next().unwrap_or("TD").to_ascii_uppercase();
    match direction.as_str() {
        "TD" | "TB" => Ok(Direction::Down),
        "LR" => Ok(Direction::LeftToRight),
        "RL" => Ok(Direction::RightToLeft),
        "BT" => Ok(Direction::Up),
        other => Err(format!("{other:?} is not a flowchart direction")),
    }
}

/// One statement: nodes joined by arrows, `A[Label] --> B{Label}`.
fn read_statement(
    statement: &str,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<(usize, usize)>,
) -> Result<(), String> {
    let mut rest = statement;
    let mut previous: Option<usize> = None;
    loop {
        let (token, after) = split_node(rest);
        if token.trim().is_empty() {
            return Err(format!("{statement:?} has an arrow with no node before it"));
        }
        let index = intern(token.trim(), nodes)?;
        if let Some(previous) = previous {
            edges.push((previous, index));
        }
        previous = Some(index);

        let after = after.trim_start();
        if after.is_empty() {
            return Ok(());
        }
        match strip_arrow(after) {
            Some(tail) => rest = tail,
            None => return Err(format!("{after:?} is not an arrow")),
        }
    }
}

/// Splits a node token — an id, optionally with a label in brackets — from what follows.
fn split_node(text: &str) -> (&str, &str) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let c = bytes[index];
        if c == b'[' || c == b'(' || c == b'{' || c == b'-' || c == b'=' {
            break;
        }
        index += 1;
    }
    // One bracketed label, honouring a quoted body.
    if index < bytes.len() && matches!(bytes[index], b'[' | b'(' | b'{') {
        let close = match bytes[index] {
            b'[' => b']',
            b'(' => b')',
            _ => b'}',
        };
        index += 1;
        let mut quoted = false;
        while index < bytes.len() {
            match bytes[index] {
                b'"' => quoted = !quoted,
                c if c == close && !quoted => {
                    index += 1;
                    break;
                }
                _ => {}
            }
            index += 1;
        }
    }
    (&text[..index], &text[index..])
}

/// Strips one arrow — and an optional `|label|` — from the front of `text`.
fn strip_arrow(text: &str) -> Option<&str> {
    for arrow in ["-->", "==>", "-.->", "---", "===", "--", "==", "-.", "->"] {
        if let Some(tail) = text.strip_prefix(arrow) {
            let tail = tail.trim_start();
            if let Some(after) = tail.strip_prefix('|')
                && let Some(end) = after.find('|')
            {
                return Some(after[end + 1..].trim_start());
            }
            return Some(tail);
        }
    }
    None
}

/// The index of a node in the diagram, adding it the first time it appears.
fn intern(token: &str, nodes: &mut Vec<Node>) -> Result<usize, String> {
    let (id, label) = read_node(token)?;
    if let Some(index) = nodes.iter().position(|node| node.id == id) {
        if nodes[index].label == nodes[index].id && label != id {
            nodes[index].label = label;
        }
        return Ok(index);
    }
    nodes.push(Node { id, label });
    Ok(nodes.len() - 1)
}

fn read_node(token: &str) -> Result<(String, String), String> {
    let token = token.trim();
    let id_end = token
        .find(['[', '(', '{'])
        .unwrap_or(token.len());
    let id = token[..id_end].trim();
    if id.is_empty() {
        return Err(format!("{token:?} has no node id"));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return Err(format!("{id:?} is not a node id"));
    }
    let rest = token[id_end..].trim();
    let label = match rest.chars().next() {
        Some(open @ ('[' | '(' | '{')) => {
            let close = match open {
                '[' => ']',
                '(' => ')',
                _ => '}',
            };
            let body = rest
                .strip_prefix(open)
                .and_then(|rest| rest.strip_suffix(close))
                .ok_or_else(|| format!("{token:?} has an unclosed label"))?;
            body.trim().trim_matches('"').trim().to_string()
        }
        _ if rest.is_empty() => id.to_string(),
        _ => return Err(format!("{rest:?} is not a label")),
    };
    Ok((id.to_string(), if label.is_empty() { id.to_string() } else { label }))
}

/// Where every box and arrow goes, in points.
pub fn draw(diagram: &Diagram) -> Drawing {
    let ranks = ranks(diagram);
    let depth = ranks.iter().copied().max().unwrap_or(0) + 1;
    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); depth];
    for (node, rank) in ranks.iter().enumerate() {
        columns[*rank].push(node);
    }

    let sizes: Vec<[f32; 2]> = diagram
        .nodes
        .iter()
        .map(|node| {
            let glyphs = node.label.chars().count() as f32;
            [(glyphs * 6.6 + 24.0).max(88.0), BOX_H]
        })
        .collect();

    // Each rank's cross extent, and the whole diagram's.
    let rank_cross: Vec<f32> = columns
        .iter()
        .map(|column| {
            let total: f32 = column.iter().map(|node| sizes[*node][0]).sum();
            total + NODE_GAP * (column.len().saturating_sub(1)) as f32
        })
        .collect();
    let cross = rank_cross.iter().copied().fold(0.0_f32, f32::max);

    let mut placed = vec![Placed { label: String::new(), x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; diagram.nodes.len()];
    for column in columns.iter() {
        for node in column {
            placed[*node].label = diagram.nodes[*node].label.clone();
            placed[*node].w = sizes[*node][0];
            placed[*node].h = sizes[*node][1];
        }
        let _ = column;
    }

    let along = if diagram.left_to_right {
        let mut x = PAD;
        for (rank, column) in columns.iter().enumerate() {
            let mut y = PAD + (cross - rank_cross[rank]) * 0.5;
            for node in column {
                placed[*node].x = x;
                placed[*node].y = y;
                y += sizes[*node][1] + NODE_GAP;
            }
            x += column.iter().map(|node| sizes[*node][0]).fold(0.0, f32::max) + RANK_GAP;
        }
        x - RANK_GAP + PAD
    } else {
        let mut y = PAD;
        for (rank, column) in columns.iter().enumerate() {
            let mut x = PAD + (cross - rank_cross[rank]) * 0.5;
            for node in column {
                placed[*node].x = x;
                placed[*node].y = y;
                x += sizes[*node][0] + NODE_GAP;
            }
            y += BOX_H + RANK_GAP;
        }
        y - RANK_GAP + PAD
    };

    let lines = diagram
        .edges
        .iter()
        .map(|(from, to)| {
            let a = &placed[*from];
            let b = &placed[*to];
            if diagram.left_to_right {
                ([a.x + a.w, a.y + a.h * 0.5], [b.x, b.y + b.h * 0.5])
            } else {
                ([a.x + a.w * 0.5, a.y + a.h], [b.x + b.w * 0.5, b.y])
            }
        })
        .collect::<Vec<_>>();

    let (width, height) = if diagram.left_to_right {
        (along, cross + PAD * 2.0)
    } else {
        (cross + PAD * 2.0, along)
    };

    Drawing {
        boxes: placed,
        lines,
        width,
        height,
    }
}

/// How far from the top each node sits: one rank per arrow, longest path from a root.
fn ranks(diagram: &Diagram) -> Vec<usize> {
    let count = diagram.nodes.len();
    let mut incoming = vec![0_usize; count];
    for (_, to) in &diagram.edges {
        incoming[*to] += 1;
    }
    let mut rank = vec![0_usize; count];
    // Relax longest paths; a cycle stops growing when the count is spent.
    for _ in 0..count {
        let mut changed = false;
        for (from, to) in &diagram.edges {
            if rank[*from] + 1 > rank[*to] && rank[*from] + 1 < count {
                rank[*to] = rank[*from] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // A diagram that is one cycle keeps the order it was written in.
    if incoming.iter().all(|count| *count > 0) {
        for (node, slot) in rank.iter_mut().enumerate() {
            *slot = node;
        }
    }
    rank
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOW: &str = "\
graph TD
  A[Person asks] --> B{Plan gate}
  B -->|yes| C[Write the plan]
  B -->|no| D[Take the turn]
  C --> E[Annotate]
";

    #[test]
    fn a_flowchart_reads_its_nodes_labels_and_arrows() {
        let diagram = parse(FLOW).expect("a simple flowchart");
        let labels: Vec<&str> = diagram.nodes.iter().map(|node| node.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Person asks", "Plan gate", "Write the plan", "Take the turn", "Annotate"]
        );
        assert_eq!(diagram.edges, [(0, 1), (1, 2), (1, 3), (2, 4)]);
        assert!(!diagram.left_to_right);
    }

    #[test]
    fn a_left_to_right_flowchart_is_horizontal() {
        let diagram = parse("flowchart LR\n  a --> b").expect("a flowchart");
        assert!(diagram.left_to_right);
        assert_eq!(diagram.nodes.len(), 2);
        let drawn = draw(&diagram);
        assert!(drawn.width > drawn.height, "{drawn:?}");
    }

    #[test]
    fn every_box_lands_below_the_one_before_it() {
        let drawn = draw(&parse(FLOW).unwrap());
        assert_eq!(drawn.boxes.len(), 5);
        assert_eq!(drawn.lines.len(), 4);
        assert!(drawn.boxes[1].y > drawn.boxes[0].y, "the gate sits under the ask");
        assert_eq!(drawn.boxes[2].y, drawn.boxes[3].y, "two branches share a rank");
        for placed in &drawn.boxes {
            assert!(placed.x >= 0.0 && placed.x + placed.w <= drawn.width + 0.5, "{placed:?}");
            assert!(placed.y >= 0.0 && placed.y + placed.h <= drawn.height + 0.5, "{placed:?}");
        }
    }

    #[test]
    fn text_that_is_not_a_flowchart_is_refused() {
        assert!(parse("sequenceDiagram\n  a -> b").is_err());
        assert!(parse("").is_err());
        assert!(parse("graph TD\n  A --> ").is_err());
        assert!(parse("graph TD\n  [no id] --> B").is_err());
    }

    #[test]
    fn a_cycle_still_lands() {
        let drawn = draw(&parse("graph TD\n  A --> B\n  B --> A").unwrap());
        assert_eq!(drawn.boxes.len(), 2);
    }
}
