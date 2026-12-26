"""compare.py [set]...: what round3 rings less and more than main and bcd8568, per set and in all."""
import collections, gzip, json, pathlib, sys

HERE = pathlib.Path(__file__).resolve().parent
VERSIONS = ("main", "bcd8568", "round2", "round3")


def packed(path):
    return {x["id"]: x for x in map(json.loads, gzip.open(path, "rt"))} if path.exists() else {}


found = collections.defaultdict(list)
total, sizes, incomplete = collections.Counter(), collections.Counter(), []
for name in sys.argv[1:] or sorted(p.name.split(".")[0] for p in (HERE / "histories").glob("*.gz")):
    histories = packed(HERE / "histories" / f"{name}.jsonl.gz")
    rang = {v: packed(HERE / "results" / v / f"{name}.jsonl.gz") for v in VERSIONS}
    harness = "n" if "promises" in next(iter(histories.values())) else "w"
    whole = {v: len(rang[v]) for v in VERSIONS}
    short = [v for v in VERSIONS if whole[v] != len(histories)]
    if short:
        incomplete.append((name, len(histories), whole))
    count = collections.Counter()
    for one, history in histories.items():
        got = {v: rang[v].get(one) for v in VERSIONS}
        if any(got[v] is None or "bad" in got[v] for v in ("main", "bcd8568", "round3")):
            count["left out"] += 1
            continue
        count["compared"] += 1
        refused = any(got[v].get("errors") for v in ("main", "bcd8568", "round3"))
        if harness == "w":
            same = got["round2"] is not None and got["round2"].get("rung") == got["round3"]["rung"]
            count["as round2" if same else "NOT as round2"] += 1
            if not same:
                found["NOT as round2"].append(f"{name} {one}")
            continue
        count["with a step some version refused"] += refused
        promises = history["promises"]
        near = {k for k, p in enumerate(promises) if any("near" in rule for rule in p["rules"])}
        turns = {v: collections.Counter((z[0], z[4]) for z in x["rung"]) for v, x in got.items() if x and "bad" not in x}
        for turn in set(turns["bcd8568"]) - set(turns["round3"]):
            both = turn in turns["main"]
            count[f"{'near' if turn[1] in near else 'other'} turn lost, {'both ring it' if both else 'only bcd8568 rings it'}"] += 1
            if both:
                found["turn lost, both ring it"].append(f"{name} {one}")
        count["near turn gained"] += sum(turn[1] in near for turn in set(turns["round3"]) - set(turns["main"]) - set(turns["bcd8568"]))
        for promise in near:
            rings = {v: sum(n for turn, n in turns[v].items() if turn[1] == promise) for v in turns}
            if rings["round3"] < rings["bcd8568"]:
                count["near promise rings less than bcd8568"] += 1
                found["near promise rings less than bcd8568"].append(f"{name} {one}")
            if refused:
                continue
            count["near promises, nothing refused"] += 1
            for version in ("bcd8568", "round2", "round3"):
                count[f"near promise rings less than main, nothing refused: {version}"] += rings.get(version, 0) < rings["main"]
            if rings["round3"] < rings["main"] and rings.get("round2", 0) >= rings["main"]:
                counted = any("count" in rule for rule in promises[promise]["rules"])
                key = f"less than main in round3 and not in round2, {'with' if counted else 'without'} a count of its own"
                count[key] += 1
                found[key].append(f"{name} {one}")
        signals = {v: {(z[4], s) for z in got[v]["rung"] for joined in z[2] for s in joined.split("+")} for v in ("bcd8568", "round3")}
        count["signal lost, bcd8568 rings it"] += len(signals["bcd8568"] - signals["round3"])
        count["one turn rung twice"] += sum(n > max(1, turns["main"][t], turns["bcd8568"][t]) for t, n in turns["round3"].items())
    total += count
    sizes[harness] += len(histories)
    print(f"{name} (harness {harness}, {len(histories)}):", ", ".join(f"{k} {v}" for k, v in sorted(count.items()) if v))
print("\nALL", dict(sizes))
for key, value in sorted(total.items()):
    print(f"{value:7} {key}")
for key, where in found.items():
    print(f"\n{key} (set, history):", ", ".join(where))
for name, size, whole in incomplete:
    print("not whole:", name, size, whole)
