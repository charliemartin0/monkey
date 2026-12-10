//! A routine: a trigger plus a prompt, which wakes the captain when it comes due.

use std::time::Duration;

use crate::{DomainError, Timestamp};

/// A routine belongs to a project and wakes its captain. It calls no model by
/// itself: the wake-up is a transcript entry the captain answers on its next turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routine {
    name: String,
    prompt: String,
    every: Duration,
    last_run: Option<Timestamp>,
    enabled: bool,
}

impl Routine {
    pub fn new(
        name: impl Into<String>,
        prompt: impl Into<String>,
        every: Duration,
    ) -> Result<Routine, DomainError> {
        let name = name.into().trim().to_string();
        if name.is_empty() {
            return Err(DomainError::invalid("a routine needs a name"));
        }
        if name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(DomainError::invalid(
                "a routine name is lowercase letters, digits, - and _",
            ));
        }
        let prompt = prompt.into().trim().to_string();
        if prompt.is_empty() {
            return Err(DomainError::invalid("a routine needs a prompt"));
        }
        if every.is_zero() {
            return Err(DomainError::invalid("a routine needs an interval"));
        }
        Ok(Routine {
            name,
            prompt,
            every,
            last_run: None,
            enabled: true,
        })
    }

    /// Rebuilds a routine read from storage.
    pub fn restore(
        name: impl Into<String>,
        prompt: impl Into<String>,
        every: Duration,
        last_run: Option<Timestamp>,
        enabled: bool,
    ) -> Result<Routine, DomainError> {
        let mut routine = Routine::new(name, prompt, every)?;
        routine.last_run = last_run;
        routine.enabled = enabled;
        Ok(routine)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    pub fn every(&self) -> Duration {
        self.every
    }

    pub fn last_run(&self) -> Option<Timestamp> {
        self.last_run
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Due when enabled and the interval has passed since the last run.
    pub fn is_due(&self, now: Timestamp) -> bool {
        if !self.enabled {
            return false;
        }
        match self.last_run {
            None => true,
            Some(last) => now.millis().saturating_sub(last.millis()) >= self.every.as_millis() as u64,
        }
    }

    /// Records a wake-up. Due before it is called, not due right after.
    pub fn fired(&mut self, at: Timestamp) {
        self.last_run = Some(at);
    }
}
