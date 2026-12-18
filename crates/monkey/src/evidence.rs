//! A settled dispatch's before/after evidence: typed items, pairing, and the pane that
//! shows them beside the conversation.
//!
//! The daemon's result carries `evidence` as typed items — image artifacts referenced by
//! state-relative path, inline mermaid diagrams and proof excerpts, and daemon notes for
//! artifacts that were missing or cut by a cap. Files are fetched only by array index
//! through `GET /dispatches/:id/evidence/:index/raw`; the window never reads `path` from
//! disk. Raw reads start once, when the evidence surface is opened, and are cached per
//! dispatch: nothing here polls or fetches for a dispatch the person has not opened.

use std::sync::{Arc, Mutex};

use rune::{El, ScrollSpec, SurfaceFit, col, el, row, text};

use crate::state::{Message, RawState, State};
use crate::theme;

/// How a before/after image is framed. Both sides of a pair use the same frame, so the two
/// images share one displayed size and each keeps its own aspect inside it; the frame is
/// known before any bytes decode, so loading never shifts the pane.
const IMAGE_FRAME_RATIO: f32 = 16.0 / 10.0;

/// What a piece of evidence is. Unknown kinds are ignored by [`parse_result_evidence`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    ImageBefore,
    ImageAfter,
    DiagramBefore,
    DiagramAfter,
    ProofBefore,
    ProofAfter,
    Note,
}

impl EvidenceKind {
    pub fn parse(kind: &str) -> Option<Self> {
        match kind {
            "image_before" => Some(Self::ImageBefore),
            "image_after" => Some(Self::ImageAfter),
            "diagram_before" => Some(Self::DiagramBefore),
            "diagram_after" => Some(Self::DiagramAfter),
            "proof_before" => Some(Self::ProofBefore),
            "proof_after" => Some(Self::ProofAfter),
            "note" => Some(Self::Note),
            _ => None,
        }
    }

    pub fn is_file(self) -> bool {
        matches!(self, Self::ImageBefore | Self::ImageAfter)
    }

    fn side(self) -> Option<(Family, Side)> {
        match self {
            Self::ImageBefore => Some((Family::Image, Side::Before)),
            Self::ImageAfter => Some((Family::Image, Side::After)),
            Self::DiagramBefore => Some((Family::Diagram, Side::Before)),
            Self::DiagramAfter => Some((Family::Diagram, Side::After)),
            Self::ProofBefore => Some((Family::Proof, Side::Before)),
            Self::ProofAfter => Some((Family::Proof, Side::After)),
            Self::Note => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Image,
    Diagram,
    Proof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
}

/// Where an item's content lives: a captured file artifact (fetched by index, never read
/// from its path) or inline text (a diagram, a proof excerpt or a daemon note).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceBody {
    File { path: String },
    Inline(String),
}

/// One evidence item, with the wire array index it was read at so the raw route can ask for
/// it even when earlier unknown kinds were ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceItem {
    pub index: usize,
    pub kind: EvidenceKind,
    pub label: String,
    pub size: Option<u64>,
    pub body: EvidenceBody,
}

impl EvidenceItem {
    pub fn content(&self) -> Option<&str> {
        match &self.body {
            EvidenceBody::Inline(content) => Some(content),
            EvidenceBody::File { .. } => None,
        }
    }

    fn is_inline(&self) -> bool {
        matches!(self.body, EvidenceBody::Inline(_))
    }
}

/// Reads the `evidence` array on a dispatch result. Old records without the key read as an
/// empty list; unknown kinds and malformed entries are ignored rather than failing the
/// whole result, and every kept item remembers its wire index.
pub fn parse_result_evidence(value: &serde_json::Value) -> Vec<EvidenceItem> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut evidence = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(object) = item.as_object() else { continue };
        let Some(kind) = object
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .and_then(EvidenceKind::parse)
        else {
            continue;
        };
        let label = object
            .get("label")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let size = object.get("size").and_then(serde_json::Value::as_u64);
        let body = if kind.is_file() {
            let Some(path) = object
                .get("path")
                .and_then(serde_json::Value::as_str)
                .filter(|path| !path.trim().is_empty())
            else {
                continue;
            };
            EvidenceBody::File { path: path.to_string() }
        } else {
            let Some(content) = object.get("content").and_then(serde_json::Value::as_str) else {
                continue;
            };
            EvidenceBody::Inline(content.to_string())
        };
        evidence.push(EvidenceItem {
            index,
            kind,
            label,
            size,
            body,
        });
    }
    evidence
}

/// One grouped unit of the evidence surface. A pair places a matching before and after
/// together; an unpaired item stays alone with its own label; notes are kept apart so they
/// render as muted lines under the section, never as images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceGroup {
    Pair {
        family: Family,
        before: EvidenceItem,
        after: EvidenceItem,
    },
    Single(EvidenceItem),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EvidenceLayout {
    pub groups: Vec<EvidenceGroup>,
    pub notes: Vec<EvidenceItem>,
}

/// Pairs the k-th before item of each family with the k-th after item of the same family,
/// anchored where the before appears; unmatched items stay alone in wire order; notes are
/// collected for the muted lines under the section.
pub fn layout(items: &[EvidenceItem]) -> EvidenceLayout {
    let mut layout = EvidenceLayout::default();
    let mut used = vec![false; items.len()];
    for (position, item) in items.iter().enumerate() {
        if item.kind == EvidenceKind::Note {
            layout.notes.push(item.clone());
            used[position] = true;
        }
    }
    for (position, item) in items.iter().enumerate() {
        if used[position] {
            continue;
        }
        used[position] = true;
        let Some((family, side)) = item.kind.side() else { continue };
        if side == Side::Before {
            let partner = items.iter().enumerate().skip(position + 1).find(|(index, other)| {
                !used[*index]
                    && other.kind.side() == Some((family, Side::After))
                    && other.is_inline() == item.is_inline()
            });
            if let Some((index, after)) = partner {
                used[index] = true;
                layout.groups.push(EvidenceGroup::Pair {
                    family,
                    before: item.clone(),
                    after: after.clone(),
                });
                continue;
            }
        }
        layout.groups.push(EvidenceGroup::Single(item.clone()));
    }
    layout
}

/// The fingerprint of an evidence list, used to decide whether the per-dispatch cache is
/// still the same list. Landing does not change it, so applying a branch never refetches
/// image bytes.
pub fn fingerprint(items: &[EvidenceItem]) -> String {
    let mut out = String::new();
    for item in items {
        out.push_str(&format!(
            "{}\u{1f}{:?}\u{1f}{}\u{1f}{:?}\u{1f}",
            item.index, item.kind, item.label, item.size
        ));
        match &item.body {
            EvidenceBody::File { path } => out.push_str(&format!("file:{path}\u{1e}")),
            EvidenceBody::Inline(content) => out.push_str(&format!("text:{content}\u{1e}")),
        }
    }
    out
}

/// Reads the raw artifact once off the poll thread; a slow image read never blocks a frame.
pub(crate) fn read_offload(
    backend: Arc<dyn crate::state::Backend>,
    inbox: Arc<Mutex<std::collections::VecDeque<Message>>>,
    wake: Arc<Mutex<Option<rune::Waker>>>,
    id: String,
    index: usize,
) {
    std::thread::spawn(move || {
        let result = backend.dispatch_evidence_raw(&id, index);
        inbox.lock().expect("inbox lock").push_back(Message::EvidenceRaw {
            id,
            index,
            result: Box::new(result),
        });
        if let Some(wake) = wake.lock().expect("wake lock").as_ref() {
            wake();
        }
    });
}

// ---- view ---------------------------------------------------------------------------------

/// The evidence surface inside the dispatch detail pane. Empty evidence draws nothing at
/// all — no section header, no placeholder.
pub fn view(s: &State, dispatch: &str) -> El {
    let items = s.dispatch_evidence(dispatch);
    if items.is_empty() {
        return col().key("dispatch-evidence-none");
    }
    let plan = layout(items);
    let mut content = col().key("dispatch-evidence").w_full().gap(16.0);
    for (position, group) in plan.groups.iter().enumerate() {
        content = content.child(group_view(s, dispatch, position, group));
    }
    if !plan.notes.is_empty() {
        let mut notes = col().key("dispatch-evidence-notes").w_full().gap(4.0);
        for note in &plan.notes {
            notes = notes.child(
                text(note_line(note))
                    .key(format!("dispatch-evidence-{}-note", note.index))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .w_full()
                    .wrap(),
            );
        }
        content = content.child(notes);
    }
    col()
        .key("dispatch-evidence-panel")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(
            col()
                .key("dispatch-evidence-body")
                .w_full()
                .px(18.0)
                .pt(16.0)
                .pb(24.0)
                .gap(16.0)
                .child(
                    text("Evidence")
                        .key("dispatch-evidence-label")
                        .font(theme::CAPTION)
                        .color(theme::muted())
                        .w_full(),
                )
                .child(content),
        )
}

fn note_line(note: &EvidenceItem) -> String {
    let content = note.content().unwrap_or_default();
    if note.label.trim().is_empty() {
        content.to_string()
    } else {
        format!("{} — {content}", note.label)
    }
}

fn group_view(s: &State, dispatch: &str, position: usize, group: &EvidenceGroup) -> El {
    match group {
        EvidenceGroup::Pair {
            family: Family::Image,
            before,
            after,
        } => row()
            .key(format!("dispatch-evidence-pair-{position}"))
            .w_full()
            .gap(12.0)
            .child(image_cell(s, dispatch, before))
            .child(image_cell(s, dispatch, after)),
        EvidenceGroup::Pair {
            family: Family::Diagram,
            before,
            after,
        } => col()
            .key(format!("dispatch-evidence-pair-{position}"))
            .w_full()
            .gap(12.0)
            .child(diagram_item(before))
            .child(diagram_item(after)),
        EvidenceGroup::Pair {
            family: Family::Proof,
            before,
            after,
        } => row()
            .key(format!("dispatch-evidence-pair-{position}"))
            .w_full()
            .gap(12.0)
            .child(proof_cell(before))
            .child(proof_cell(after)),
        EvidenceGroup::Single(item) => match item.kind {
            EvidenceKind::ImageBefore | EvidenceKind::ImageAfter => col()
                .key(format!("dispatch-evidence-{}-cell", item.index))
                .w_full()
                .gap(4.0)
                .child(label(item))
                .child(image_artifact(s, dispatch, item)),
            EvidenceKind::DiagramBefore | EvidenceKind::DiagramAfter => diagram_item(item),
            EvidenceKind::ProofBefore | EvidenceKind::ProofAfter => col()
                .key(format!("dispatch-evidence-{}-cell", item.index))
                .w_full()
                .gap(4.0)
                .child(label(item))
                .child(crate::parts::code_excerpt(
                    &format!("dispatch-evidence-{}-proof", item.index),
                    item.content().unwrap_or_default(),
                )),
            EvidenceKind::Note => col().key(format!("dispatch-evidence-{}-note-only", item.index)),
        },
    }
}

fn label(item: &EvidenceItem) -> El {
    text(item.label.clone())
        .key(format!("dispatch-evidence-{}-label", item.index))
        .font(theme::SMALL)
        .color(theme::muted())
        .w_full()
        .wrap()
}

fn image_cell(s: &State, dispatch: &str, item: &EvidenceItem) -> El {
    col()
        .key(format!("dispatch-evidence-{}-cell", item.index))
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(label(item))
        .child(image_artifact(s, dispatch, item))
}

fn image_artifact(s: &State, dispatch: &str, item: &EvidenceItem) -> El {
    let key = format!("dispatch-evidence-{}-image", item.index);
    match s.evidence_raw(dispatch, item.index) {
        Some(RawState::Failed(error)) => unavailable(&format!("{key}-unavailable"), error),
        _ => match s.evidence_image(dispatch, item.index) {
            Some(image) if image.is_ready() => {
                if image.error().is_some() {
                    unavailable(
                        &format!("{key}-unavailable"),
                        "the image could not be decoded",
                    )
                } else {
                    el().key(key)
                        .w_full()
                        .aspect_ratio(IMAGE_FRAME_RATIO)
                        .pixels_fit(image.pixels(), SurfaceFit::Fit)
                        .fill(theme::ground())
                        .border(1.0, theme::line())
                }
            }
            _ => el().key(key)
                .w_full()
                .aspect_ratio(IMAGE_FRAME_RATIO)
                .fill(theme::ground())
                .border(1.0, theme::line()),
        },
    }
}

fn unavailable(key: &str, error: &str) -> El {
    text(format!("Image unavailable — {error}"))
        .key(key.to_string())
        .font(theme::SMALL)
        .color(theme::muted())
        .w_full()
        .wrap()
}

fn diagram_item(item: &EvidenceItem) -> El {
    let content = item.content().unwrap_or_default();
    col()
        .key(format!("dispatch-evidence-{}-item", item.index))
        .w_full()
        .gap(4.0)
        .child(label(item))
        .child(crate::parts::diagram(
            &format!("dispatch-evidence-{}", item.index),
            content,
            0.0,
        ))
}

fn proof_cell(item: &EvidenceItem) -> El {
    col()
        .key(format!("dispatch-evidence-{}-cell", item.index))
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(label(item))
        .child(crate::parts::code_excerpt(
            &format!("dispatch-evidence-{}-proof", item.index),
            item.content().unwrap_or_default(),
        ))
}
