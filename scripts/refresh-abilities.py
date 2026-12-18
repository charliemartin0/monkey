#!/usr/bin/env python3
"""Regenerate Monkey's embedded routing snapshots offline.

This is a deliberate manual refresh tool: it never makes network requests and
never runs from the daemon. A person saves the source page or JSON locally,
runs this script, reviews the diff, and commits the result.

Snapshots live under crates/monkey-app/data/ and are embedded at compile time:

  python3 scripts/refresh-abilities.py check
  python3 scripts/refresh-abilities.py abilities --from-page saved-aa.html
  python3 scripts/refresh-abilities.py prices --from-json saved-pricing.json

Every row is stamped with source_url and fetched_at; missing or unexpected
input fails without touching the committed snapshot.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import re
import sys
from pathlib import Path

ABILITIES_URL = "https://artificialanalysis.ai/agents/coding-agents"
PRICES_URL = "https://synthetic.new/pricing/models"
PRICE_SOURCE_URLS = [
    PRICES_URL,
    "https://synthetic.new/rate-limits",
    "https://dev.synthetic.new/docs/api/models",
    "https://dev.synthetic.new/docs/synthetic/quotas",
]
ABILITIES_VERSION_PREFIX = "aa-coding-agents"
PRICES_VERSION_PREFIX = "synthetic-prices"
DEFAULT_MODEL_MAP = {
    "hf:zai-org/GLM-5.3-Flash": "GLM-5.3-Flash",
    "hf:moonshotai/Kimi-K3.1-Pro": "Kimi K3.1 Pro",
    "hf:deepseek-ai/DeepSeek-V4.1-Flash-1214": "DeepSeek V4.1 Flash 1214",
}


def now_utc() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def to_json(value: object) -> str:
    return json.dumps(value, indent=2, sort_keys=True) + "\n"


def write_atomic(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_suffix(path.suffix + ".tmp")
    temp.write_text(text, encoding="utf-8")
    temp.replace(path)


def load_existing(path: Path) -> dict:
    if not path.is_file():
        return {}
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except Exception:
        return {}


def sniff_abilities(payload: str) -> list[dict]:
    """Extract objects carrying agentSlug, indexScore and mean from a saved AA page."""
    # Saved pages ship Next.js Flight chunks as self.__next_f.push([1, "..."]) strings.
    chunks: list[str] = []
    push_re = re.compile(
        r'self\.__next_f\.push\(\s*\[\s*1\s*,\s*("(?:[^"\\]|\\.)*")\s*\]\s*\)',
        re.DOTALL,
    )
    for match in push_re.finditer(payload):
        try:
            chunks.append(json.loads(match.group(1)))
        except Exception as exc:
            raise ValueError(f"cannot decode Flight chunk: {exc}") from exc
    text = "".join(chunks) if chunks else payload
    decoder = json.JSONDecoder()
    found: dict[tuple, dict] = {}
    for marker in re.finditer(r'"agentSlug"', text):
        start = marker.start()
        # Walk backwards to candidate object openings; the nearest valid object
        # that carries the required fields is the entry.
        cursor = text.rfind("{", 0, start)
        attempts = 0
        while cursor >= 0 and attempts < 200:
            try:
                obj, _ = decoder.raw_decode(text, cursor)
            except Exception:
                obj = None
            if isinstance(obj, dict) and "agentSlug" in obj and "indexScore" in obj and "mean" in obj:
                key = (
                    obj.get("agentSlug"),
                    (obj.get("model") or {}).get("name") if isinstance(obj.get("model"), dict) else obj.get("model"),
                    (obj.get("model") or {}).get("effort") if isinstance(obj.get("model"), dict) else obj.get("effort"),
                )
                found.setdefault(key, obj)
                break
            cursor = text.rfind("{", 0, cursor)
            attempts += 1
    if not found:
        raise ValueError("no ability entries with agentSlug/indexScore/mean found in saved page")
    return [found[key] for key in sorted(found, key=lambda item: tuple(str(part) for part in item))]


def nested(obj: dict, *keys: str):
    current = obj
    for key in keys:
        if not isinstance(current, dict) or key not in current:
            return None
        current = current[key]
    return current


def normalize_ability(raw: dict, source_url: str, fetched_at: str) -> dict:
    model = raw.get("model") if isinstance(raw.get("model"), dict) else {}
    harness = raw.get("agentName") or raw.get("harness")
    harness_slug = raw.get("agentSlug") or raw.get("harness_slug")
    display = model.get("name")
    if not display and isinstance(model.get("release"), dict):
        display = model["release"].get("shortName")
    if not display:
        display = raw.get("modelName")
    effort = model.get("effort", model.get("suffix"))
    index = raw.get("indexScore", raw.get("coding_agent_index"))
    mean_raw = raw.get("mean") or {}
    if not harness or not harness_slug or not display or index is None:
        raise ValueError(f"ability entry missing identity or index: {raw.get('agentSlug')!r}")
    if not isinstance(mean_raw, dict) or not mean_raw:
        raise ValueError(f"ability entry {display!r} lacks measured mean fields")
    mean = {
        "reward": mean_raw.get("reward"),
        "cost_usd_per_task": mean_raw.get("costUsd", mean_raw.get("cost_usd_per_task")),
        "wall_time_sec_per_task": mean_raw.get("agentWallTimeSec", mean_raw.get("wall_time_sec_per_task")),
        "steps_per_task": mean_raw.get("steps", mean_raw.get("steps_per_task")),
        "input_tokens_per_task": mean_raw.get("inputTokens", mean_raw.get("input_tokens_per_task")),
        "output_tokens_per_task": mean_raw.get("outputTokens", mean_raw.get("output_tokens_per_task")),
        "cache_tokens_per_task": mean_raw.get("cacheTokens", mean_raw.get("cache_tokens_per_task")),
        "cache_hit_rate": mean_raw.get("cacheHitRate", mean_raw.get("cache_hit_rate")),
        "total_tokens_per_task": mean_raw.get("totalTokens", mean_raw.get("total_tokens_per_task")),
    }
    if any(value is None for value in mean.values()):
        raise ValueError(f"ability entry {display!r} has incomplete measured mean fields")
    rewards = {}
    for item in raw.get("evals", []) or []:
        name = item.get("datasetIndexName")
        reward = nested(item, "mean", "reward")
        if name and reward is not None:
            rewards[name] = reward
    return {
        "harness": harness,
        "harness_slug": harness_slug,
        "model": display,
        "effort": effort,
        "model_creator": raw.get("provider", raw.get("model_creator")),
        "unavailable_at_fetch": raw.get("isUnavailable", raw.get("unavailable_at_fetch", False)),
        "is_router": raw.get("isRouter", raw.get("is_router", False)),
        "coding_agent_index": index,
        "eval_rewards": rewards,
        "mean": mean,
        "source_url": source_url,
        "fetched_at": fetched_at,
    }


def refresh_abilities(args: argparse.Namespace) -> int:
    out = Path(args.out) if args.out else repo_root() / "crates/monkey-app/data/abilities.json"
    fetched_at = args.fetched_at or now_utc()
    source_url = args.source_url or ABILITIES_URL
    try:
        page = Path(args.from_page).read_text(encoding="utf-8")
        raw_rows = sniff_abilities(page)
        rows = [normalize_ability(raw, source_url, fetched_at) for raw in raw_rows]
    except Exception as exc:
        print(f"refresh-abilities: {exc}; snapshot left unchanged", file=sys.stderr)
        return 1
    if not rows:
        print("refresh-abilities: no rows extracted; snapshot left unchanged", file=sys.stderr)
        return 1
    existing = load_existing(out)
    existing_provenance = existing.get("provenance", {}) if isinstance(existing.get("provenance"), dict) else {}
    model_map = existing_provenance.get("model_map_for_monkey") or DEFAULT_MODEL_MAP
    harness_map = existing_provenance.get(
        "harness_map_for_monkey",
        {"claude-code": "claude-code", "codex": "codex", "grok-build": "grok-build", "omp": None},
    )
    caveats = existing_provenance.get("caveats") or [
        "Snapshot only: refresh deliberately and review the diff.",
        "Values can change as the page updates; missing fields stay null, never estimated.",
    ]
    snapshot_version = f"{ABILITIES_VERSION_PREFIX}-{fetched_at[:10]}"
    snapshot = {
        "schema": 1,
        "snapshot_version": snapshot_version,
        "status": "runtime abilities snapshot embedded by monkey-app; refresh deliberately with scripts/refresh-abilities.py and review the diff",
        "provenance": {
            "source_url": source_url,
            "source_title": existing_provenance.get(
                "source_title", "Artificial Analysis Coding Agent Benchmarks"
            ),
            "index_version": existing_provenance.get(
                "index_version", "Artificial Analysis Coding Agent Index v2.1"
            ),
            "index_components": existing_provenance.get(
                "index_components",
                [
                    "FrontierCode-AA 2.0 (132 tasks)",
                    "Terminal-Bench 4.1 (66 tasks)",
                    "SWE-Atlas-QnA-AA (124 tasks)",
                ],
            ),
            "fetched_at": fetched_at,
            "extraction": "Extracted deterministically from saved page HTML self.__next_f.push Flight payload objects with agentSlug, indexScore and mean fields.",
            "availability": "No public API; the values come from the saved page's embedded Next.js Flight payload.",
            "cost_basis": existing_provenance.get(
                "cost_basis",
                "mean.costUsd is average pay-per-token API cost per task (USD), not a subscription plan price.",
            ),
            "harness_note": existing_provenance.get(
                "harness_note",
                "Artificial Analysis measures harness/model/effort variants; Pi is a separate harness and is never mapped to omp.",
            ),
            "harness_map_for_monkey": harness_map,
            "model_map_for_monkey": model_map,
            "model_map_provenance": "Explicit reviewed mapping from Synthetic hf: model ids to Artificial Analysis display names in this snapshot; unmapped model ids have unknown ability and are never fuzzy matched.",
            "caveats": caveats,
        },
        "abilities": sorted(rows, key=lambda row: (row["harness_slug"], row["model"], str(row["effort"] or ""))),
    }
    write_atomic(out, to_json(snapshot))
    print(f"wrote {out} ({len(rows)} ability rows, {snapshot_version})")
    return 0


def normalize_price_row(raw: dict, source_url: str, fetched_at: str) -> dict:
    model_id = raw.get("model_id")
    model_name = raw.get("model_name") or raw.get("pricing_page_name") or model_id
    if not model_id:
        raise ValueError("price row lacks model_id")
    usage = raw.get("usage_usd_per_mtok")
    discounted = raw.get("subscription_discounted_usd_per_mtok")
    for label, rates in (("usage", usage), ("subscription_discounted", discounted)):
        if not isinstance(rates, dict):
            raise ValueError(f"{model_id} lacks {label} rates")
        for key in ("input", "cached_input", "output"):
            value = rates.get(key)
            if not isinstance(value, (int, float)) or isinstance(value, bool) or value < 0:
                raise ValueError(f"{model_id} lacks numeric {label}.{key}")
    context = raw.get("context_tokens")
    if not isinstance(context, int) or isinstance(context, bool) or context <= 0:
        raise ValueError(f"{model_id} lacks context_tokens")
    return {
        "model_id": model_id,
        "pricing_page_name": model_name,
        "provider": raw.get("provider", "synthetic"),
        "included_in_subscription": bool(raw.get("included_in_subscription", True)),
        "context_tokens": context,
        "usage_usd_per_mtok": {
            "input": usage["input"],
            "cached_input": usage["cached_input"],
            "output": usage["output"],
        },
        "subscription_discounted_usd_per_mtok": {
            "input": discounted["input"],
            "cached_input": discounted["cached_input"],
            "output": discounted["output"],
        },
        "engine_kind": raw.get("engine_kind", "*"),
        "billing_route": raw.get("billing_route", "usage"),
        "currency": raw.get("currency", "USD"),
        "source_url": source_url,
        "fetched_at": fetched_at,
    }


def refresh_prices(args: argparse.Namespace) -> int:
    out = Path(args.out) if args.out else repo_root() / "crates/monkey-app/data/synthetic-prices.json"
    fetched_at = args.fetched_at or now_utc()
    source_url = args.source_url or PRICES_URL
    try:
        raw = json.loads(Path(args.from_json).read_text(encoding="utf-8"))
        if isinstance(raw, dict) and isinstance(raw.get("synthetic_prices"), dict):
            raw = raw["synthetic_prices"]
        if isinstance(raw, list):
            model_rows = raw
            alias_rows = []
        elif isinstance(raw, dict):
            model_rows = raw.get("model_prices")
            alias_rows = raw.get("aliases", [])
        else:
            raise ValueError("expected a JSON object or list of model rows")
        if not isinstance(model_rows, list) or not model_rows:
            raise ValueError("input has no model_prices rows")
        rows = [normalize_price_row(row, source_url, fetched_at) for row in model_rows]
        aliases = []
        for row in alias_rows or []:
            if not row.get("alias") or not row.get("resolves_to"):
                raise ValueError("alias row lacks alias or resolves_to")
            alias = {
                "alias": row["alias"],
                "resolves_to": row["resolves_to"],
                "category": row.get("category", ""),
                "source_url": source_url,
                "fetched_at": fetched_at,
            }
            aliases.append(alias)
    except Exception as exc:
        print(f"refresh-abilities: {exc}; snapshot left unchanged", file=sys.stderr)
        return 1
    existing = load_existing(out)
    existing_provenance = existing.get("provenance", {}) if isinstance(existing.get("provenance"), dict) else {}
    snapshot_version = f"{PRICES_VERSION_PREFIX}-{fetched_at[:10]}"
    snapshot = {
        "schema": 1,
        "snapshot_version": snapshot_version,
        "status": "runtime Synthetic price snapshot embedded by monkey-app; base (model, *) rows only, refresh deliberately with scripts/refresh-abilities.py and review the diff",
        "provenance": {
            "source_url": source_url,
            "source_urls": PRICE_SOURCE_URLS,
            "fetched_at": fetched_at,
            "extraction": "Model rows and aliases stamped from a saved pricing/api-docs JSON file; rates are USD per million tokens.",
            "normalization": existing_provenance.get(
                "normalization",
                "docs/api/models writes models with an hf: prefix and gives context lengths; pricing/models lists rates as USD per million tokens. Model ids are normalized to the hf: form.",
            ),
            "caveats": existing_provenance.get("caveats") or [
                "The subscription discounted rate is the rate at which a token draws from the weekly subscription credit limit.",
                "Pricing page does not list Anthropic or other provider-harness rows; harness-specific discounts stay config/price-table data, never invented here.",
                "Synthetic warns that pinned hf: model names can rotate to 404; syn: aliases resolve server-side.",
            ],
        },
        "model_prices": sorted(rows, key=lambda row: row["model_id"]),
        "aliases": sorted(aliases, key=lambda row: row["alias"]),
    }
    write_atomic(out, to_json(snapshot))
    print(f"wrote {out} ({len(rows)} price rows, {snapshot_version})")
    return 0


def check_snapshot(path: Path, key: str) -> list[str]:
    errors: list[str] = []
    if not path.is_file():
        return [f"{path}: missing"]
    try:
        root = json.loads(path.read_text(encoding="utf-8"))
    except Exception as exc:
        return [f"{path}: invalid JSON: {exc}"]
    if root.get("schema") != 1:
        errors.append(f"{path}: schema must be 1")
    if not root.get("snapshot_version"):
        errors.append(f"{path}: snapshot_version missing")
    provenance = root.get("provenance")
    if not isinstance(provenance, dict):
        errors.append(f"{path}: provenance missing")
        provenance = {}
    source = provenance.get("source_url")
    fetched = provenance.get("fetched_at")
    if not isinstance(source, str) or not source.startswith("https://"):
        errors.append(f"{path}: provenance.source_url missing")
    if not isinstance(fetched, str) or not re.match(r"^\d{4}-\d{2}-\d{2}T", fetched):
        errors.append(f"{path}: provenance.fetched_at missing")
    rows = root.get(key)
    if not isinstance(rows, list) or not rows:
        errors.append(f"{path}: {key} missing or empty")
        rows = []
    for index, row in enumerate(rows):
        if not isinstance(row, dict):
            errors.append(f"{path}: {key}[{index}] is not an object")
            continue
        if row.get("source_url") != source or row.get("fetched_at") != fetched:
            errors.append(f"{path}: {key}[{index}] lacks matching source_url/fetched_at")
        if key == "abilities":
            value = row.get("coding_agent_index")
            if not isinstance(value, (int, float)) or isinstance(value, bool) or not (0 < value <= 1):
                errors.append(f"{path}: abilities[{index}] coding_agent_index invalid")
        else:
            for route in ("usage_usd_per_mtok", "subscription_discounted_usd_per_mtok"):
                rates = row.get(route)
                if not isinstance(rates, dict):
                    errors.append(f"{path}: model_prices[{index}] lacks {route}")
                    continue
                for rate in ("input", "cached_input", "output"):
                    value = rates.get(rate)
                    if not isinstance(value, (int, float)) or isinstance(value, bool) or value < 0:
                        errors.append(f"{path}: model_prices[{index}] {route}.{rate} invalid")
    if key == "model_prices":
        aliases = root.get("aliases")
        if not isinstance(aliases, list):
            errors.append(f"{path}: aliases missing")
        else:
            for index, row in enumerate(aliases):
                if not isinstance(row, dict) or row.get("source_url") != source or row.get("fetched_at") != fetched:
                    errors.append(f"{path}: aliases[{index}] lacks matching source_url/fetched_at")
    return errors


def check(args: argparse.Namespace) -> int:
    data_dir = Path(args.data_dir) if args.data_dir else repo_root() / "crates/monkey-app/data"
    errors = []
    errors.extend(check_snapshot(data_dir / "abilities.json", "abilities"))
    errors.extend(check_snapshot(data_dir / "synthetic-prices.json", "model_prices"))
    if errors:
        for error in errors:
            print(f"refresh-abilities: {error}", file=sys.stderr)
        return 1
    print("routing snapshots carry provenance and valid rows")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_abilities = sub.add_parser("abilities", help="rebuild abilities.json from a saved AA page")
    p_abilities.add_argument("--from-page", required=True, help="locally saved AA coding-agents page HTML")
    p_abilities.add_argument("--out", help="output path (default crates/monkey-app/data/abilities.json)")
    p_abilities.add_argument("--fetched-at", help="ISO-8601 fetch timestamp to stamp (default now UTC)")
    p_abilities.add_argument("--source-url", help="source URL to stamp (default AA coding-agents page)")
    p_abilities.set_defaults(func=refresh_abilities)

    p_prices = sub.add_parser("prices", help="rebuild synthetic-prices.json from a saved pricing JSON")
    p_prices.add_argument("--from-json", required=True, help="locally saved Synthetic pricing JSON")
    p_prices.add_argument("--out", help="output path (default crates/monkey-app/data/synthetic-prices.json)")
    p_prices.add_argument("--fetched-at", help="ISO-8601 fetch timestamp to stamp (default now UTC)")
    p_prices.add_argument("--source-url", help="source URL to stamp (default Synthetic pricing page)")
    p_prices.set_defaults(func=refresh_prices)

    p_check = sub.add_parser("check", help="validate provenance and structure of committed snapshots")
    p_check.add_argument("--data-dir", help="snapshot directory (default crates/monkey-app/data)")
    p_check.set_defaults(func=check)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
