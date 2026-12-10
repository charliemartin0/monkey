//! A plan, its revisions, the person's markup on it, and the gate that keeps
//! unrevised markup from being approved.

use crate::{DomainError, Id};

/// What a person did to a piece of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationKind {
    /// Keep the anchored text, with a note.
    Comment,
    /// Remove the anchored text.
    Delete,
    /// Put `replacement` where the anchored text was.
    Replace,
}

/// A piece of markup against one plan revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    id: Id,
    version: u32,
    anchor: String,
    kind: AnnotationKind,
    body: String,
    replacement: Option<String>,
    addressed: bool,
}

impl Annotation {
    /// A replace without replacement text is not markup, it is a puzzle.
    pub fn new(
        id: Id,
        version: u32,
        anchor: impl Into<String>,
        kind: AnnotationKind,
        body: impl Into<String>,
        replacement: Option<String>,
    ) -> Result<Annotation, DomainError> {
        let anchor = anchor.into();
        if anchor.trim().is_empty() {
            return Err(DomainError::invalid("an annotation needs an anchor"));
        }
        if kind == AnnotationKind::Replace
            && replacement.as_deref().unwrap_or("").trim().is_empty()
        {
            return Err(DomainError::invalid(
                "a replace annotation needs replacement text",
            ));
        }
        Ok(Annotation {
            id,
            version,
            anchor,
            kind,
            body: body.into(),
            replacement,
            addressed: false,
        })
    }

    /// Rebuilds markup read from storage.
    pub fn restore(
        id: Id,
        version: u32,
        anchor: impl Into<String>,
        kind: AnnotationKind,
        body: impl Into<String>,
        replacement: Option<String>,
        addressed: bool,
    ) -> Result<Annotation, DomainError> {
        let mut annotation = Annotation::new(id, version, anchor, kind, body, replacement)?;
        annotation.addressed = addressed;
        Ok(annotation)
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn anchor(&self) -> &str {
        &self.anchor
    }

    pub fn kind(&self) -> AnnotationKind {
        self.kind
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn replacement(&self) -> Option<&str> {
        self.replacement.as_deref()
    }

    /// Whether the plan has been revised since this markup was written.
    pub fn addressed(&self) -> bool {
        self.addressed
    }
}

/// One saved revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanVersion {
    number: u32,
    markdown: String,
}

impl PlanVersion {
    /// Rebuilds a revision read from storage.
    pub fn restore(number: u32, markdown: impl Into<String>) -> Result<PlanVersion, DomainError> {
        if number == 0 {
            return Err(DomainError::invalid("plan revisions start at 1"));
        }
        Ok(PlanVersion {
            number,
            markdown: markdown.into(),
        })
    }

    pub fn number(&self) -> u32 {
        self.number
    }

    pub fn markdown(&self) -> &str {
        &self.markdown
    }
}

/// The plan gate. Approval is the only thing that starts implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Open,
    Approved,
}

/// A plan document with its revisions and the person's markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    id: Id,
    title: String,
    versions: Vec<PlanVersion>,
    annotations: Vec<Annotation>,
    gate: Gate,
}

impl Plan {
    /// A plan starts at revision 1, open for markup.
    pub fn start(id: Id, title: impl Into<String>, markdown: impl Into<String>) -> Result<Plan, DomainError> {
        let title = title.into().trim().to_string();
        if title.is_empty() {
            return Err(DomainError::invalid("a plan needs a title"));
        }
        Ok(Plan {
            id,
            title,
            versions: vec![PlanVersion {
                number: 1,
                markdown: markdown.into(),
            }],
            annotations: Vec::new(),
            gate: Gate::Open,
        })
    }

    /// Rebuilds a plan read from storage.
    pub fn restore(
        id: Id,
        title: impl Into<String>,
        versions: Vec<PlanVersion>,
        annotations: Vec<Annotation>,
        gate: Gate,
    ) -> Result<Plan, DomainError> {
        let title = title.into().trim().to_string();
        if title.is_empty() {
            return Err(DomainError::invalid("a plan needs a title"));
        }
        if versions.is_empty() {
            return Err(DomainError::invalid("a plan needs at least one revision"));
        }
        Ok(Plan {
            id,
            title,
            versions,
            annotations,
            gate,
        })
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn versions(&self) -> &[PlanVersion] {
        &self.versions
    }

    pub fn latest(&self) -> &PlanVersion {
        self.versions.last().expect("a plan always has a revision")
    }

    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    pub fn gate(&self) -> Gate {
        self.gate
    }

    /// Saves a new revision. It is the answer to every piece of markup so far,
    /// so that markup is now addressed and the gate is open again.
    pub fn revise(&mut self, markdown: impl Into<String>) -> u32 {
        let number = self.latest().number + 1;
        self.versions.push(PlanVersion {
            number,
            markdown: markdown.into(),
        });
        for annotation in &mut self.annotations {
            annotation.addressed = true;
        }
        self.gate = Gate::Open;
        number
    }

    /// Marks up the current revision. The gate is open again until the plan is
    /// revised or the person approves with the markup read.
    pub fn annotate(&mut self, annotation: Annotation) -> Result<(), DomainError> {
        if annotation.version != self.latest().number {
            return Err(DomainError::invalid(format!(
                "markup is against revision {}, the plan is at {}",
                annotation.version,
                self.latest().number
            )));
        }
        self.annotations.push(annotation);
        self.gate = Gate::Open;
        Ok(())
    }

    /// Approves the plan. Markup the person wrote and that no revision has
    /// answered blocks approval: send back, then approve.
    pub fn approve(&mut self) -> Result<(), DomainError> {
        if let Some(pending) = self.annotations.iter().find(|a| !a.addressed) {
            return Err(DomainError::invalid(format!(
                "cannot approve: annotation {} on revision {} has not been answered",
                pending.id,
                pending.version
            )));
        }
        self.gate = Gate::Approved;
        Ok(())
    }
}
