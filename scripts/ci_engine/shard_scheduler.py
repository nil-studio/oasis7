"""Pure-stdlib deterministic shard scheduler and partition planner."""

from __future__ import annotations
from collections.abc import Mapping, Sequence, Set
from math import isfinite

FULL_TARGETED_ARTIFACT_PARTITIONS = ("controls", "native-0", "native-1", "native-2", "native-3")
COMPACT_TARGETED_ARTIFACT_PARTITIONS = ("controls", "native-0", "native-1")


def compute_inline_partitions(selected_packages: Sequence[str], dedicated_partition_packages: Set[str]) -> tuple[str, ...]:
    unique = tuple(sorted(set(selected_packages)))
    return unique if len(unique) >= 2 and set(unique) <= set(dedicated_partition_packages) else ("all",)


def supports_universal_v2(selected: Set[str], *, anchor_packages: Set[str], harnesses: Sequence[Mapping[str, object]] = (), min_harnesses: int = 4) -> bool:
    return bool(selected) and (
        bool(selected & set(anchor_packages))
        or sum(1 for r in harnesses if r.get("package") in selected and r.get("variant") != "required-full") >= min_harnesses
    )


def compute_artifact_partitions(
    selected_packages: Sequence[str], *, compact_excluded_packages: Set[str], anchor_packages: Set[str] = frozenset(),
    harnesses: Sequence[Mapping[str, object]] = (), dynamic_enabled: bool = False, strip_controls: bool = False, compact_budget_ms: int = 60000,
) -> tuple[str, ...]:
    selected = set(selected_packages)
    if not selected:
        return ()
    parts = FULL_TARGETED_ARTIFACT_PARTITIONS
    if dynamic_enabled and not (selected & set(compact_excluded_packages)):
        batch_targets = {
            (r.get("package"), r.get("target_kind"), r.get("target_name"), r.get("variant"))
            for r in harnesses
            if r.get("variant") != "required-full" and r.get("mode") == "batch"
        }
        non_anchor_ms = sum(
            int(r["elapsed_ms"]) for r in harnesses
            if r.get("package") in selected
            and r.get("variant") != "required-full"
            and not (r.get("package") in anchor_packages and r.get("target_kind") == "lib")
            and not (r.get("mode") != "batch"
                     and (r.get("package"), r.get("target_kind"), r.get("target_name"), r.get("variant")) in batch_targets)
        )
        if non_anchor_ms <= compact_budget_ms:
            parts = COMPACT_TARGETED_ARTIFACT_PARTITIONS
    return tuple(p for p in parts if p != "controls") if strip_controls else parts


def assign_lpt_shards(item_costs: Mapping[str, int | float], shard_count: int) -> list[list[str]]:
    if shard_count < 1:
        raise ValueError("shard_count must be >= 1")
    buckets, loads = [[] for _ in range(shard_count)], [0.0] * shard_count
    for name, cost in sorted(item_costs.items(), key=lambda pair: (-float(pair[1]), pair[0])):
        if float(cost) < 0:
            raise ValueError(f"negative cost for {name!r}")
        best = min(range(shard_count), key=lambda idx: (loads[idx], idx))
        buckets[best].append(name)
        loads[best] += float(cost)
    return buckets


def assign_environment_shards(
    item_costs: Mapping[str, int | float],
    requires_host: Mapping[str, bool],
    partitions: Sequence[str],
    host_partitions: Set[str],
    *, initial_loads: Mapping[str, int | float] | None = None,
) -> dict[str, list[str]]:
    """Deterministic placement with complete, explicit environment evidence.

    This pure helper has no authority to infer a test's environment from its name.
    The caller must supply a verified classification for every execution item.
    An incomplete or unplaceable input fails rather than losing coverage.
    """
    owners = tuple(partitions)
    if (not owners or len(owners) != len(set(owners))
            or not set(host_partitions) <= set(owners)
            or set(item_costs) != set(requires_host)):
        raise ValueError("invalid environment placement inventory")
    if any(type(flag) is not bool for flag in requires_host.values()):
        raise ValueError("unproven test environment")
    if any(type(cost) not in (int, float) or not isfinite(cost) or cost < 0
           for cost in item_costs.values()):
        raise ValueError("invalid environment placement cost")
    buckets = {owner: [] for owner in owners}
    if initial_loads is not None and (set(initial_loads) != set(owners)
            or any(type(cost) not in (int, float) or not isfinite(cost) or cost < 0
                   for cost in initial_loads.values())):
        raise ValueError("invalid environment initial loads")
    loads = dict.fromkeys(owners, 0.0) if initial_loads is None else dict(initial_loads)
    # Required host work first; reserve normal capacity for the rest. If
    # there is no image lane, host lanes may execute ordinary work as well.
    image_owners = tuple(owner for owner in owners if owner not in host_partitions)
    host_owners = tuple(owner for owner in owners if owner in host_partitions)
    for item in sorted(item_costs, key=lambda name: (not requires_host[name], -item_costs[name], name)):
        allowed = host_owners if requires_host[item] else (image_owners or owners)
        if not allowed:
            raise ValueError("required host test has no host partition")
        best = min(allowed, key=lambda owner: (loads[owner], owners.index(owner)))
        buckets[best].append(item)
        loads[best] += item_costs[item]
    return buckets


def compute_support_partitions(selected_profiles: Sequence[str], profile_specs: Mapping[str, Mapping[str, object]]) -> dict[str, object]:
    partitions: dict[str, list[str]] = {"custody": [], "other": []}
    host_profiles, image_profiles = [], []
    for pid in sorted(set(selected_profiles)):
        spec = profile_specs.get(pid)
        if spec is None or spec.get("partition") not in partitions:
            raise ValueError(f"invalid or unknown support profile: {pid!r}")
        partitions[str(spec["partition"])].append(pid)
        (host_profiles if spec.get("requires_host_runner") else image_profiles).append(pid)
    return {"partitions": partitions, "host_profiles": host_profiles, "image_profiles": image_profiles}
