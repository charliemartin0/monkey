//! Embedded routing snapshots and pure table lookups.
//!
//! The ability and Synthetic price snapshots are checked-in JSON with
//! provenance (source URL, fetched date, extraction notes). They are embedded
//! at compile time with `include_str!` and parsed as pure data: the daemon
//! never fetches either source at runtime. Missing rows stay unknown; no
//! ability or price number is ever invented.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::ports::EngineKind;

pub const ABILITIES_JSON: &str = include_str!("../data/abilities.json");
pub const SYNTHETIC_PRICES_JSON: &str = include_str!("../data/synthetic-prices.json");

/// Provenance metadata for one embedded snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotMeta {
    pub snapshot_version: String,
    pub source_url: String,
    pub fetched_at: String,
    pub index_version: Option<String>,
}

/// One ability row from the Artificial Analysis coding-agents snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct AbilityRow {
    pub harness: String,
    pub harness_slug: String,
    pub model: String,
    pub effort: Option<String>,
    pub coding_agent_index: f64,
    pub wall_time_sec_per_task: Option<f64>,
    pub source_url: String,
    pub fetched_at: String,
}

/// One match for a candidate model on one engine kind.
#[derive(Debug, Clone, PartialEq)]
pub struct AbilityMatch {
    pub ability: f64,
    pub wall_time_sec_per_task: Option<f64>,
    pub harness_slug: String,
    pub effort: Option<String>,
}

/// The embedded ability table and its explicit reviewed model map. An unmapped
/// model, an unmapped harness (omp has no AA row) or an absent harness map
/// entry resolves to `None`: unknown ability, never a guessed score.
#[derive(Debug, Clone, Default)]
pub struct AbilityTable {
    rows: Vec<AbilityRow>,
    model_map: BTreeMap<String, String>,
    harness_map: BTreeMap<String, Option<String>>,
    aliases: Vec<PriceAlias>,
}

impl AbilityTable {
    /// Looks up the measured ability for `model` on `engine_kind`.
    pub fn lookup(&self, engine_kind: EngineKind, model: &str) -> Option<AbilityMatch> {
        let harness_slug = self.harness_for(engine_kind)?;
        let display = self.display_name(model)?;
        self.rows
            .iter()
            .filter(|row| row.harness_slug == harness_slug && row.model == display)
            .min_by(|a, b| {
                b.coding_agent_index
                    .total_cmp(&a.coding_agent_index)
                    .then_with(|| {
                        option_asc(
                            a.wall_time_sec_per_task,
                            b.wall_time_sec_per_task,
                        )
                    })
                    .then_with(|| a.effort.cmp(&b.effort))
            })
            .map(|row| AbilityMatch {
                ability: row.coding_agent_index,
                wall_time_sec_per_task: row.wall_time_sec_per_task,
                harness_slug: row.harness_slug.clone(),
                effort: row.effort.clone(),
            })
    }

    fn harness_for(&self, engine_kind: EngineKind) -> Option<String> {
        let key = engine_kind.as_str();
        match self.harness_map.get(key) {
            Some(Some(mapped)) if !mapped.is_empty() => Some(mapped.clone()),
            Some(_) => None,
            // No harness map entry at all: only the exact evaluated harnesses
            // (claude-code, codex, grok-build) are known equivalences. omp is
            // deliberately absent and never mapped to Pi or another harness.
            None => match engine_kind {
                EngineKind::ClaudeCode => Some("claude-code".to_string()),
                EngineKind::Codex => Some("codex".to_string()),
                EngineKind::GrokBuild => Some("grok-build".to_string()),
                EngineKind::Omp => None,
            },
        }
    }

    fn display_name(&self, model: &str) -> Option<String> {
        for key in model_keys(model, &self.aliases) {
            if let Some(display) = self.model_map.get(&key) {
                return Some(display.clone());
            }
        }
        None
    }

    pub fn rows(&self) -> &[AbilityRow] {
        &self.rows
    }
}

/// Rates in USD per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceRates {
    pub input: f64,
    pub cached_input: f64,
    pub output: f64,
}

/// One effective price row keyed by `(model, engine kind)`; `engine_kind: None`
/// is the base `(model, "*")` row.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceRow {
    pub model: String,
    pub engine_kind: Option<EngineKind>,
    pub billing_route: String,
    pub rates: PriceRates,
    pub context_tokens: Option<u32>,
    pub included_in_subscription: bool,
    pub currency: String,
    pub source_url: String,
    pub fetched_at: String,
    pub origin: PriceOrigin,
}

/// Whether a row came from the embedded snapshot or a user config override.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceOrigin {
    Snapshot,
    Override,
}

/// One alias row from the Synthetic snapshot (`syn:`/`infinite:` to an `hf:` id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceAlias {
    pub alias: String,
    pub resolves_to: String,
    pub source_url: String,
    pub fetched_at: String,
}

/// One resolved price row plus how it was chosen, for preview notes.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectivePrice<'a> {
    pub row: &'a PriceRow,
    pub source: String,
}

/// A user-configured price override row, keyed by `(model, engine kind)`.
/// Overrides always win over embedded snapshot rows.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceOverride {
    pub model: String,
    pub engine_kind: Option<EngineKind>,
    pub input_usd_per_mtok: f64,
    pub cached_input_usd_per_mtok: f64,
    pub output_usd_per_mtok: f64,
    pub context_tokens: Option<u32>,
    pub currency: String,
    pub billing_route: String,
}

/// The price table: embedded snapshot rows with aliases plus any config
/// override rows. Priced mode reads the `usage` billing route.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceTable {
    rows: Vec<PriceRow>,
    aliases: Vec<PriceAlias>,
}

impl PriceTable {
    /// Looks up the effective priced row for `(model, engine kind)`: user
    /// overrides first (exact engine kind, then base), then snapshot rows
    /// (exact engine kind, then base). A missing row stays unknown.
    pub fn lookup(&self, model: &str, engine_kind: EngineKind) -> Option<EffectivePrice<'_>> {
        let keys = model_keys(model, &self.aliases);
        let route = "usage";
        for key in &keys {
            if let Some(row) = self.rows.iter().find(|row| {
                row.origin == PriceOrigin::Override
                    && row.billing_route == route
                    && &row.model == key
                    && row.engine_kind == Some(engine_kind)
            }) {
                return Some(EffectivePrice {
                    row,
                    source: format!("override:{}", engine_kind.as_str()),
                });
            }
        }
        for key in &keys {
            if let Some(row) = self.rows.iter().find(|row| {
                row.origin == PriceOrigin::Override
                    && row.billing_route == route
                    && &row.model == key
                    && row.engine_kind.is_none()
            }) {
                return Some(EffectivePrice {
                    row,
                    source: "override:base".to_string(),
                });
            }
        }
        for key in &keys {
            if let Some(row) = self.rows.iter().find(|row| {
                row.origin == PriceOrigin::Snapshot
                    && row.billing_route == route
                    && &row.model == key
                    && row.engine_kind == Some(engine_kind)
            }) {
                return Some(EffectivePrice {
                    row,
                    source: format!("snapshot:{}", engine_kind.as_str()),
                });
            }
        }
        for key in &keys {
            if let Some(row) = self.rows.iter().find(|row| {
                row.origin == PriceOrigin::Snapshot
                    && row.billing_route == route
                    && &row.model == key
                    && row.engine_kind.is_none()
            }) {
                return Some(EffectivePrice {
                    row,
                    source: "snapshot:base".to_string(),
                });
            }
        }
        None
    }

    /// Adds user override rows on top of this table. Overrides replace matching
    /// effective rows through lookup precedence and never mutate the snapshot.
    pub fn with_overrides(&self, overrides: &[PriceOverride]) -> PriceTable {
        let mut table = self.clone();
        for row in overrides {
            if !row.input_usd_per_mtok.is_finite()
                || !row.cached_input_usd_per_mtok.is_finite()
                || !row.output_usd_per_mtok.is_finite()
                || row.input_usd_per_mtok < 0.0
                || row.cached_input_usd_per_mtok < 0.0
                || row.output_usd_per_mtok < 0.0
            {
                continue;
            }
            table.rows.push(PriceRow {
                model: row.model.trim().to_string(),
                engine_kind: row.engine_kind,
                billing_route: row.billing_route.trim().to_string(),
                rates: PriceRates {
                    input: row.input_usd_per_mtok,
                    cached_input: row.cached_input_usd_per_mtok,
                    output: row.output_usd_per_mtok,
                },
                context_tokens: row.context_tokens,
                included_in_subscription: false,
                currency: row.currency.trim().to_string(),
                source_url: String::new(),
                fetched_at: String::new(),
                origin: PriceOrigin::Override,
            });
        }
        table
    }

    pub fn aliases(&self) -> Vec<PriceAlias> {
        self.aliases.clone()
    }

    pub fn rows(&self) -> &[PriceRow] {
        &self.rows
    }
}

/// All embedded routing data, parsed once.
#[derive(Debug, Clone)]
pub struct Snapshots {
    pub abilities: AbilityTable,
    pub prices: PriceTable,
    pub abilities_meta: SnapshotMeta,
    pub prices_meta: SnapshotMeta,
}

static SNAPSHOTS: OnceLock<Snapshots> = OnceLock::new();

/// The embedded runtime snapshots. Panics only if the checked-in JSON is
/// malformed; provenance tests parse and validate the same files.
pub fn snapshots() -> &'static Snapshots {
    SNAPSHOTS.get_or_init(|| {
        parse_snapshots(ABILITIES_JSON, SYNTHETIC_PRICES_JSON)
            .expect("embedded routing snapshots must parse")
    })
}

pub fn snapshot_versions() -> (&'static str, &'static str) {
    let data = snapshots();
    (
        data.abilities_meta.snapshot_version.as_str(),
        data.prices_meta.snapshot_version.as_str(),
    )
}

pub fn parse_snapshots(abilities_json: &str, prices_json: &str) -> Result<Snapshots, String> {
    let (prices, prices_meta) = parse_price_snapshot(prices_json)?;
    let (abilities, abilities_meta) = parse_ability_snapshot(abilities_json, &prices)?;
    Ok(Snapshots {
        abilities,
        prices,
        abilities_meta,
        prices_meta,
    })
}

fn parse_ability_snapshot(
    json: &str,
    prices: &PriceTable,
) -> Result<(AbilityTable, SnapshotMeta), String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|error| format!("abilities JSON: {error}"))?;
    let schema = root
        .get("schema")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "abilities snapshot needs a numeric schema".to_string())?;
    if schema != 1 {
        return Err(format!("unsupported abilities schema {schema}"));
    }
    let snapshot_version = required_str(&root, "snapshot_version", "abilities snapshot")?;
    let provenance = root
        .get("provenance")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "abilities snapshot needs provenance".to_string())?;
    let source_url = object_str(provenance, "source_url", "abilities provenance")?;
    let fetched_at = object_str(provenance, "fetched_at", "abilities provenance")?;
    let index_version = object_str(provenance, "index_version", "abilities provenance")?;
    let mut ability_rows = Vec::new();
    let rows = root
        .get("abilities")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "abilities snapshot needs an abilities array".to_string())?;
    for (index, row) in rows.iter().enumerate() {
        let label = format!("abilities row {index}");
        let object = row
            .as_object()
            .ok_or_else(|| format!("{label} is not an object"))?;
        let row_source = object_str(object, "source_url", &label)?;
        let row_fetched = object_str(object, "fetched_at", &label)?;
        if row_source.trim().is_empty() || row_fetched.trim().is_empty() {
            return Err(format!("{label} lacks provenance"));
        }
        let index_value = object
            .get("coding_agent_index")
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite() && *value > 0.0 && *value <= 1.0)
            .ok_or_else(|| format!("{label} lacks a usable coding_agent_index"))?;
        let wall_time_sec_per_task = object
            .get("mean")
            .and_then(serde_json::Value::as_object)
            .and_then(|mean| mean.get("wall_time_sec_per_task"))
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0);
        let effort = match row.get("effort") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(text)) => Some(text.clone()),
            Some(_) => return Err(format!("{label} effort must be a string or null")),
        };
        ability_rows.push(AbilityRow {
            harness: object_str(object, "harness", &label)?,
            harness_slug: object_str(object, "harness_slug", &label)?,
            model: object_str(object, "model", &label)?,
            effort,
            coding_agent_index: index_value,
            wall_time_sec_per_task,
            source_url: row_source,
            fetched_at: row_fetched,
        });
    }
    let model_map = match provenance.get("model_map_for_monkey") {
        Some(serde_json::Value::Object(map)) => {
            let mut parsed = BTreeMap::new();
            for (key, value) in map {
                let display = value
                    .as_str()
                    .ok_or_else(|| "model_map_for_monkey values must be strings".to_string())?;
                parsed.insert(key.clone(), display.to_string());
            }
            parsed
        }
        _ => BTreeMap::new(),
    };
    let harness_map = match provenance.get("harness_map_for_monkey") {
        Some(serde_json::Value::Object(map)) => {
            let mut parsed = BTreeMap::new();
            for (key, value) in map {
                match value {
                    serde_json::Value::Null => {
                        parsed.insert(key.clone(), None);
                    }
                    serde_json::Value::String(text) => {
                        parsed.insert(key.clone(), Some(text.clone()));
                    }
                    _ => {
                        return Err(
                            "harness_map_for_monkey values must be strings or null".to_string()
                        );
                    }
                }
            }
            parsed
        }
        _ => BTreeMap::new(),
    };
    let abilities_meta = SnapshotMeta {
        snapshot_version,
        source_url,
        fetched_at,
        index_version: Some(index_version),
    };
    let table = AbilityTable {
        rows: ability_rows,
        model_map,
        harness_map,
        aliases: prices.aliases(),
    };
    Ok((table, abilities_meta))
}

fn parse_price_snapshot(json: &str) -> Result<(PriceTable, SnapshotMeta), String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|error| format!("prices JSON: {error}"))?;
    let schema = root
        .get("schema")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "prices snapshot needs a numeric schema".to_string())?;
    if schema != 1 {
        return Err(format!("unsupported prices schema {schema}"));
    }
    let snapshot_version = required_str(&root, "snapshot_version", "prices snapshot")?;
    let provenance = root
        .get("provenance")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "prices snapshot needs provenance".to_string())?;
    let source_url = object_str(provenance, "source_url", "prices provenance")?;
    let fetched_at = object_str(provenance, "fetched_at", "prices provenance")?;
    let model_prices = root
        .get("model_prices")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "prices snapshot needs a model_prices array".to_string())?;
    let mut rows = Vec::new();
    for (index, row) in model_prices.iter().enumerate() {
        let label = format!("prices row {index}");
        let object = row
            .as_object()
            .ok_or_else(|| format!("{label} is not an object"))?;
        let model = object_str(object, "model_id", &label)?;
        let engine_raw = object
            .get("engine_kind")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("{label} lacks engine_kind"))?;
        let engine_kind = if engine_raw == "*" {
            None
        } else {
            Some(
                EngineKind::parse(engine_raw)
                    .ok_or_else(|| format!("{label} has unknown engine_kind {engine_raw:?}"))?,
            )
        };
        let row_source = object_str(object, "source_url", &label)?;
        let row_fetched = object_str(object, "fetched_at", &label)?;
        let context_tokens = object
            .get("context_tokens")
            .and_then(serde_json::Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0);
        let included_in_subscription = object
            .get("included_in_subscription")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let currency = object
            .get("currency")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("USD")
            .to_string();
        let usage = parse_rates(object.get("usage_usd_per_mtok"), &format!("{label} usage"))?;
        rows.push(PriceRow {
            model: model.clone(),
            engine_kind,
            billing_route: "usage".to_string(),
            rates: usage,
            context_tokens,
            included_in_subscription,
            currency: currency.clone(),
            source_url: row_source.clone(),
            fetched_at: row_fetched.clone(),
            origin: PriceOrigin::Snapshot,
        });
        if let Some(value) = object.get("subscription_discounted_usd_per_mtok") {
            let discounted = parse_rates(Some(value), &format!("{label} subscription"))?;
            rows.push(PriceRow {
                model,
                engine_kind,
                billing_route: "subscription_discounted".to_string(),
                rates: discounted,
                context_tokens,
                included_in_subscription,
                currency,
                source_url: row_source,
                fetched_at: row_fetched,
                origin: PriceOrigin::Snapshot,
            });
        }
    }
    let aliases = match root.get("aliases").and_then(serde_json::Value::as_array) {
        Some(items) => {
            let mut parsed = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let label = format!("alias row {index}");
                let object = item
                    .as_object()
                    .ok_or_else(|| format!("{label} is not an object"))?;
                parsed.push(PriceAlias {
                    alias: object_str(object, "alias", &label)?,
                    resolves_to: object_str(object, "resolves_to", &label)?,
                    source_url: object_str(object, "source_url", &label)?,
                    fetched_at: object_str(object, "fetched_at", &label)?,
                });
            }
            parsed
        }
        None => Vec::new(),
    };
    Ok((
        PriceTable { rows, aliases },
        SnapshotMeta {
            snapshot_version,
            source_url,
            fetched_at,
            index_version: None,
        },
    ))
}

fn parse_rates(
    value: Option<&serde_json::Value>,
    label: &str,
) -> Result<PriceRates, String> {
    let object = value
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| format!("{label} rates missing"))?;
    let rate = |key: &str| -> Result<f64, String> {
        object
            .get(key)
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or_else(|| format!("{label} rate {key} missing or invalid"))
    };
    Ok(PriceRates {
        input: rate("input")?,
        cached_input: rate("cached_input")?,
        output: rate("output")?,
    })
}

fn required_str(
    root: &serde_json::Value,
    key: &str,
    label: &str,
) -> Result<String, String> {
    let object = root
        .as_object()
        .ok_or_else(|| format!("{label} is not an object"))?;
    object_str(object, key, label)
}

fn object_str(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    label: &str,
) -> Result<String, String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("{label} lacks {key}"))
}

fn option_asc(a: Option<f64>, b: Option<f64>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

fn push_key(keys: &mut Vec<String>, key: String) {
    if !key.is_empty() && !keys.contains(&key) {
        keys.push(key);
    }
}

fn model_keys(model: &str, aliases: &[PriceAlias]) -> Vec<String> {
    let trimmed = model.trim();
    let mut keys: Vec<String> = Vec::new();
    push_key(&mut keys, trimmed.to_string());
    if let Some(stripped) = trimmed.strip_prefix("synthetic/") {
        push_key(&mut keys, stripped.to_string());
    }
    for _ in 0..2 {
        let current = keys.clone();
        for key in current {
            if let Some(alias) = aliases.iter().find(|alias| alias.alias == key) {
                push_key(&mut keys, alias.resolves_to.clone());
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFERENCE_JSON: &str = include_str!("../../../plans/jev-routing.reference.json");

    fn raw(value: &str) -> serde_json::Value {
        serde_json::from_str(value).unwrap()
    }

    #[test]
    fn embedded_snapshots_parse_with_versions_and_metadata() {
        let data = parse_snapshots(ABILITIES_JSON, SYNTHETIC_PRICES_JSON).unwrap();
        assert_eq!(data.abilities_meta.snapshot_version, "aa-coding-agents-2026-12-18");
        assert_eq!(data.prices_meta.snapshot_version, "synthetic-prices-2026-12-18");
        assert_eq!(
            data.abilities_meta.source_url,
            "https://artificialanalysis.ai/agents/coding-agents"
        );
        assert_eq!(
            data.prices_meta.source_url,
            "https://synthetic.new/pricing/models"
        );
        assert!(data.abilities_meta.fetched_at.starts_with("2026-12-18"));
        assert!(data.prices_meta.fetched_at.starts_with("2026-12-18"));
        assert_eq!(data.abilities.rows().len(), 14);
        let usage_rows: Vec<_> = data
            .prices
            .rows()
            .iter()
            .filter(|row| row.billing_route == "usage")
            .collect();
        assert_eq!(usage_rows.len(), 9);
        assert!(data.prices.rows().iter().all(|row| row.origin == PriceOrigin::Snapshot));
    }

    #[test]
    fn every_snapshot_row_carries_a_source_url_and_fetched_date() {
        let abilities = raw(ABILITIES_JSON);
        let provenance = &abilities["provenance"];
        assert_eq!(abilities["schema"], 1);
        assert!(abilities["snapshot_version"].as_str().is_some_and(|v| !v.is_empty()));
        let source = provenance["source_url"].as_str().unwrap();
        let fetched = provenance["fetched_at"].as_str().unwrap();
        for key in [
            "source_url",
            "source_title",
            "index_version",
            "fetched_at",
            "extraction",
            "availability",
            "cost_basis",
            "harness_note",
            "caveats",
        ] {
            assert!(
                !provenance[key].is_null(),
                "abilities provenance lacks {key}"
            );
        }
        assert!(source.starts_with("https://"));
        assert!(fetched.starts_with("2026-12-18T"));
        for (index, row) in abilities["abilities"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                row["source_url"].as_str().unwrap(),
                source,
                "ability row {index} source"
            );
            assert_eq!(
                row["fetched_at"].as_str().unwrap(),
                fetched,
                "ability row {index} fetched_at"
            );
            assert!(
                row["coding_agent_index"]
                    .as_f64()
                    .is_some_and(|value| value.is_finite() && value > 0.0 && value <= 1.0),
                "ability row {index} lacks a measured index"
            );
            assert!(
                row["mean"]["wall_time_sec_per_task"]
                    .as_f64()
                    .is_some_and(|value| value.is_finite() && value > 0.0),
                "ability row {index} lacks measured wall time"
            );
        }
        let rows: Vec<&str> = abilities["abilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["model"].as_str().unwrap())
            .collect();
        for (model, display) in provenance["model_map_for_monkey"]
            .as_object()
            .unwrap()
        {
            let display = display.as_str().unwrap();
            assert!(
                rows.contains(&display),
                "model map {model} -> {display} must name a snapshotted ability row"
            );
        }

        let prices = raw(SYNTHETIC_PRICES_JSON);
        let provenance = &prices["provenance"];
        assert_eq!(prices["schema"], 1);
        assert!(prices["snapshot_version"].as_str().is_some_and(|v| !v.is_empty()));
        let source = provenance["source_url"].as_str().unwrap();
        let fetched = provenance["fetched_at"].as_str().unwrap();
        for key in [
            "source_url",
            "source_urls",
            "fetched_at",
            "extraction",
            "normalization",
            "caveats",
        ] {
            assert!(!provenance[key].is_null(), "prices provenance lacks {key}");
        }
        assert!(source.starts_with("https://"));
        assert!(fetched.starts_with("2026-12-18T"));
        for (index, row) in prices["model_prices"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                row["source_url"].as_str().unwrap(),
                source,
                "price row {index} source"
            );
            assert_eq!(
                row["fetched_at"].as_str().unwrap(),
                fetched,
                "price row {index} fetched_at"
            );
            assert!(
                row["model_id"].as_str().is_some_and(|value| !value.is_empty()),
                "price row {index} lacks a model id"
            );
            assert_eq!(row["engine_kind"], "*", "base row {index}");
            for route in ["usage_usd_per_mtok", "subscription_discounted_usd_per_mtok"] {
                for rate in ["input", "cached_input", "output"] {
                    assert!(
                        row[route][rate]
                            .as_f64()
                            .is_some_and(|value| value.is_finite() && value >= 0.0),
                        "price row {index} lacks {route}.{rate}"
                    );
                }
            }
        }
        for (index, row) in prices["aliases"].as_array().unwrap().iter().enumerate() {
            assert_eq!(row["source_url"].as_str().unwrap(), source, "alias row {index}");
            assert_eq!(row["fetched_at"].as_str().unwrap(), fetched, "alias row {index}");
        }
    }

    #[test]
    fn snapshot_values_match_the_reviewed_reference_without_invented_numbers() {
        let reference = raw(REFERENCE_JSON);
        let abilities = raw(ABILITIES_JSON);
        let reference_rows = reference["abilities"].as_array().unwrap();
        let snapshot_rows = abilities["abilities"].as_array().unwrap();
        assert_eq!(snapshot_rows.len(), reference_rows.len());
        for (index, (snap, reference)) in snapshot_rows
            .iter()
            .zip(reference_rows.iter())
            .enumerate()
        {
            for key in [
                "harness",
                "harness_slug",
                "model",
                "effort",
                "model_creator",
                "unavailable_at_fetch",
                "is_router",
                "coding_agent_index",
            ] {
                assert_eq!(snap[key], reference[key], "ability row {index} {key}");
            }
            assert_eq!(snap["eval_rewards"], reference["eval_rewards"], "ability row {index}");
            assert_eq!(snap["mean"], reference["mean"], "ability row {index}");
        }

        let prices = raw(SYNTHETIC_PRICES_JSON);
        let reference_prices = &reference["synthetic_prices"];
        assert_eq!(
            prices["model_prices"].as_array().unwrap().len(),
            reference_prices["model_prices"].as_array().unwrap().len()
        );
        for (index, (snap, reference)) in prices["model_prices"]
            .as_array()
            .unwrap()
            .iter()
            .zip(reference_prices["model_prices"].as_array().unwrap().iter())
            .enumerate()
        {
            for key in [
                "model_id",
                "pricing_page_name",
                "provider",
                "included_in_subscription",
                "context_tokens",
                "usage_usd_per_mtok",
                "subscription_discounted_usd_per_mtok",
            ] {
                assert_eq!(snap[key], reference[key], "price row {index} {key}");
            }
        }
        assert_eq!(
            prices["aliases"].as_array().unwrap().len(),
            reference_prices["aliases"].as_array().unwrap().len()
        );
        for (index, (snap, reference)) in prices["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .zip(reference_prices["aliases"].as_array().unwrap().iter())
            .enumerate()
        {
            for key in ["alias", "resolves_to", "category"] {
                assert_eq!(snap[key], reference[key], "alias row {index} {key}");
            }
        }
    }

    #[test]
    fn a_row_without_provenance_or_a_measured_value_fails_to_parse() {
        let mut abilities = raw(ABILITIES_JSON);
        abilities["abilities"][0]
            .as_object_mut()
            .unwrap()
            .remove("source_url");
        let error = parse_snapshots(&abilities.to_string(), SYNTHETIC_PRICES_JSON).unwrap_err();
        assert!(error.contains("source_url"), "{error}");

        let mut abilities = raw(ABILITIES_JSON);
        abilities["abilities"][0]["coding_agent_index"] = serde_json::Value::Null;
        let error = parse_snapshots(&abilities.to_string(), SYNTHETIC_PRICES_JSON).unwrap_err();
        assert!(error.contains("coding_agent_index"), "{error}");

        let mut prices = raw(SYNTHETIC_PRICES_JSON);
        prices["provenance"]
            .as_object_mut()
            .unwrap()
            .remove("fetched_at");
        let error = parse_snapshots(ABILITIES_JSON, &prices.to_string()).unwrap_err();
        assert!(error.contains("fetched_at"), "{error}");

        let mut prices = raw(SYNTHETIC_PRICES_JSON);
        prices["model_prices"][0]["usage_usd_per_mtok"]
            .as_object_mut()
            .unwrap()
            .remove("input");
        let error = parse_snapshots(ABILITIES_JSON, &prices.to_string()).unwrap_err();
        assert!(error.contains("usage"), "{error}");
    }

    #[test]
    fn ability_lookup_uses_the_harness_and_never_guesses_for_omp() {
        let data = snapshots();
        let on_claude = data
            .abilities
            .lookup(EngineKind::ClaudeCode, "synthetic/hf:zai-org/GLM-5.3-Flash")
            .expect("snapshot row for GLM-5.3-Flash on claude-code");
        assert!((on_claude.ability - 0.389472928206799).abs() < 1e-12);
        assert_eq!(on_claude.harness_slug, "claude-code");
        let on_codex = data
            .abilities
            .lookup(EngineKind::Codex, "hf:zai-org/GLM-5.3-Flash")
            .expect("snapshot row for GLM-5.3-Flash on codex");
        assert!((on_codex.ability - 0.277823055827088).abs() < 1e-12);
        assert!(
            data.abilities
                .lookup(EngineKind::Omp, "synthetic/hf:zai-org/GLM-5.3-Flash")
                .is_none(),
            "omp has no Artificial Analysis row and is never mapped to Pi or another harness"
        );
        assert!(
            data.abilities
                .lookup(EngineKind::ClaudeCode, "synthetic/unmeasured-model")
                .is_none()
        );
    }

    #[test]
    fn price_lookup_matches_by_model_and_engine_kind_and_resolves_aliases() {
        let data = snapshots();
        let base = data
            .prices
            .lookup("synthetic/hf:zai-org/GLM-5.3-Flash", EngineKind::Omp)
            .expect("snapshot base row");
        assert_eq!(base.row.origin, PriceOrigin::Snapshot);
        assert_eq!(base.source, "snapshot:base");
        assert_eq!(base.row.rates.input, 0.15);
        assert_eq!(base.row.rates.cached_input, 0.04);
        assert_eq!(base.row.rates.output, 0.5);
        assert_eq!(base.row.context_tokens, Some(512_000));

        let aliased = data
            .prices
            .lookup("synthetic/syn:large:text", EngineKind::Omp)
            .expect("syn: alias resolves to the DeepSeek price row");
        assert_eq!(aliased.row.model, "hf:deepseek-ai/DeepSeek-V4.1-Flash-1214");
        assert_eq!(aliased.row.rates.input, 0.6);
        assert!(
            data.prices
                .lookup("synthetic/unknown-model", EngineKind::Omp)
                .is_none()
        );
    }

    #[test]
    fn user_overrides_win_over_snapshot_rows_for_the_same_model() {
        let data = snapshots();
        let overrides = vec![
            PriceOverride {
                model: "hf:zai-org/GLM-5.3-Flash".to_string(),
                engine_kind: None,
                input_usd_per_mtok: 9.0,
                cached_input_usd_per_mtok: 1.0,
                output_usd_per_mtok: 20.0,
                context_tokens: Some(200_000),
                currency: "USD".to_string(),
                billing_route: "usage".to_string(),
            },
            PriceOverride {
                model: "hf:zai-org/GLM-5.3-Flash".to_string(),
                engine_kind: Some(EngineKind::ClaudeCode),
                input_usd_per_mtok: 1.5,
                cached_input_usd_per_mtok: 0.1,
                output_usd_per_mtok: 3.0,
                context_tokens: Some(100_000),
                currency: "USD".to_string(),
                billing_route: "usage".to_string(),
            },
        ];
        let table = data.prices.with_overrides(&overrides);
        let claude = table
            .lookup("synthetic/hf:zai-org/GLM-5.3-Flash", EngineKind::ClaudeCode)
            .unwrap();
        assert_eq!(claude.row.origin, PriceOrigin::Override);
        assert_eq!(claude.source, "override:claude-code");
        assert_eq!(claude.row.rates.input, 1.5);
        let omp = table
            .lookup("synthetic/hf:zai-org/GLM-5.3-Flash", EngineKind::Omp)
            .unwrap();
        assert_eq!(omp.row.origin, PriceOrigin::Override);
        assert_eq!(omp.source, "override:base");
        assert_eq!(omp.row.rates.input, 9.0);
    }
}
