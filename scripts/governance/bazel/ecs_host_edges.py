"""Offline checks of the local Linux production graph for #11317.

Cargo declarations are already projected by ecs.production_graph. The BUILD
nodes contain the actual local library dependencies shared by lib and bin.
This does not infer Rust usage, non-Linux edges or action timings.
"""
from collections import deque
from graphlib import CycleError, TopologicalSorter


# Stop at the first concrete client. Its internal dependency on the gateway
# and the launcher's composition edges belong to the outer application.
SDK = {"client_gateway", "game_client", "game_client_dev_test", "game_client_identity", "game_client_sdk"}
HOSTS = {"chain_runtime", "runtime_host", "world_service"}
# Only current routes to the first SDK are reviewed. Empty entries
# identify the issue responsible for a layer that has already cut over.
REVIEWED = {
    "#11319": {
        "agent_harness": set(),
        "chain_node_ops": set(),
        "provider_decision": set(),
    },
    "#11320": {"world_service": set()},
    "#11321": {
        "runtime_agent_host": set(),
        "runtime_host": set(),
        "runtime_world_host": set(),
    },
    "#11322": {
        "chain_execution_bridge": set(),
        "chain_node_lifecycle": set(),
        "chain_http_host": set(),
        "chain_runtime": set(),
        "chain_host_services": set(),
        "chain_live_services": set(),
    },
}
# Keep independent execution and authoring layers free of the shared
# protocol/metering package. Follow helpers as well as direct crate aliases.
PROTOCOL_FREE = {
    "agent_api", "agent_harness", "model_provider", "simulator", "domain_types",
    "wasm_build", "wasm_executor", "wasm_orchestrator", "wasm_router", "wasm_store",
}
ISOLATED = (
    ({"task_read_api"}, SDK | {"chain_runtime", "runtime_host", "world_service"}, "#11322"),
    ({"provider_decision"}, {"agent_harness", "runtime", "runtime_kernel", "world_service", "world_state"}, "#11319"),
    ({"runtime_world_host"}, {"agent_harness", "model_provider", "provider_decision", "runtime_agent_host"}, "#11321"),
    ({"runtime", "world_gameplay_projection", "game_client_formal", "game_client_formal_verifier", "client_api"}, SDK, "#11319"),
)


def first_violation(edges, roots, targets, reviewed=()):
    """Find a shortest path with an unreviewed edge, even after a join.

    A node may be reached both on a reviewed path and on a path introducing
    new coupling. Visit each state once instead of enumerating all paths.
    """
    queue = deque()
    seen = set()
    for root in sorted(roots):
        queue.append(((root,), False))
        seen.add((root, False))
    while queue:
        path, changed = queue.popleft()
        parent = path[-1]
        if parent in targets:
            if changed:
                return path
            continue
        for child in sorted(edges[parent]):
            state = (child, changed or (parent, child) not in reviewed)
            if state not in seen:
                seen.add(state)
                queue.append((path + (child,), state[1]))
    return None


def dependencies(nodes):
    """Follow resolved package paths, never extern crate aliases."""
    names = {}
    for path, node in nodes.items():
        name = node["name"]
        # Only a canonical workspace package can consume a reviewed edge.
        # Leave vendor paths and unknown intermediates distinct.
        names[path] = (name.removeprefix("oasis7_") if name.startswith("oasis7_")
                       and path == "crates/" + name else path)
    if len(names) != len(set(names.values())):
        raise AssertionError("ambiguous local ECS package identity")
    edges = {}
    order = TopologicalSorter()
    for path in sorted(nodes):
        source = names[path]
        edges[source] = set()
        for alias, dep in sorted(nodes[path]["local"].items()):
            if dep not in names:
                raise AssertionError(
                    f"#11317 missing ECS dependency: {source} -> {dep} (alias {alias})")
            edges[source].add(names[dep])
        order.add(source, *sorted(edges[source]))
    try:
        order.prepare()
    except CycleError as error:
        # graphlib reports prerequisite -> dependent, starting anywhere on the cycle.
        # Print caller -> dependency with a reproducible starting package.
        cycle = list(reversed(error.args[1][:-1]))
        first = cycle.index(min(cycle))
        route = " -> ".join(cycle[first:] + cycle[:first + 1])
        raise AssertionError(f"#11317 ECS dependency cycle: {route}") from error
    return edges


def check(nodes):
    edges = dependencies(nodes)
    # Retire entries as the owning issues cut over. A smaller graph passes
    # without requiring a replacement edge or a fixed number of paths.
    owners = {source: issue for issue, group in REVIEWED.items() for source in group}
    reviewed = {(source, dep) for group in REVIEWED.values()
                for source, deps in group.items() for dep in deps}
    for roots, targets, owner in ISOLATED:
        missing = (roots | targets) - edges.keys()
        if missing:
            raise AssertionError(f"{owner} missing ECS boundary nodes {sorted(missing)}")
        path = first_violation(edges, roots, targets)
        if path:
            raise AssertionError(f"{owner} forbidden host dependency: {' -> '.join(path)}")

    missing = HOSTS - edges.keys()
    if missing:
        raise AssertionError(f"#11317 missing ECS hosts {sorted(missing)}")
    path = first_violation(edges, HOSTS, SDK, reviewed)
    if path:
        # An existing host -> helper edge may become part of an SDK route
        # when only the helper changes. The snapshot cannot tell which edge
        # was added, so include every responsible layer along this path.
        issues = dict.fromkeys(owners.get(node, "#11317") for node in path[:-1])
        raise AssertionError(
            f"{', '.join(issues)} unreviewed SDK route: {' -> '.join(path)}")

    # A new local dependency of proto would flow to every protocol reader.
    # Permit removal of an existing edge and retirement of optional roots.
    if "proto" not in edges:
        raise AssertionError("#11244 missing ECS protocol root")
    path = first_violation(edges, {"proto"}, edges.keys() - {"proto", "wasm_abi"})
    if path:
        raise AssertionError(f"#11244 unreviewed protocol dependency: {' -> '.join(path)}")
    path = first_violation(edges, PROTOCOL_FREE & edges.keys(), {"proto"})
    if path:
        raise AssertionError(f"#11244 protocol reached independent component: {' -> '.join(path)}")
