"""Dependency-kind impact candidates, independent of repository I/O.

dark: #8397 — the caller must establish each terminal dev edge against
the actual build invocation and all other input obligations before routing.
"""

from __future__ import annotations


def dependency_impact_candidates(roots, edges, *, proven_terminal_dev=()):
    """Return (all_edge_closure, propagating, terminal_test_consumers).

    Edges are (dependency, consumer, kind) triples for one comparison graph.
    Unknown kinds and unproven dev edges propagate conservatively. A proof
    applies only to the exact dev edge; parallel normal/build edges or
    independent roots still propagate. A terminal consumer's own tests must
    execute. It cannot forward impact merely because its tests are affected.

    This is a graph primitive, not proof of feature or input independence.
    """
    roots = frozenset(roots)
    edges = frozenset(edges)
    terminal = frozenset(proven_terminal_dev)
    if (not terminal.issubset(edges)
            or any(kind != 'dev' for _, _, kind in terminal)):
        raise ValueError('terminal proof must identify an existing dev edge')
    reverse = {}
    for dependency, consumer, kind in edges:
        reverse.setdefault(dependency, set()).add((dependency, consumer, kind))

    def closure(stop_at_terminal):
        reached = set(roots)
        pending = list(roots)
        tests = set()
        while pending:
            for edge in reverse.get(pending.pop(), ()):
                consumer = edge[1]
                if stop_at_terminal and edge in terminal:
                    tests.add(consumer)
                elif consumer not in reached:
                    reached.add(consumer)
                    pending.append(consumer)
        return frozenset(reached), frozenset(tests - reached)

    conservative, _ = closure(False)
    propagating, tests = closure(True)
    return conservative, propagating, tests
