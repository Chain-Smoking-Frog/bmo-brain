"""show.py <set> <history id>... [--out <directory of your own run>]: the history, and what each version rang."""
import datetime, glob, gzip, json, pathlib, sys

HERE = pathlib.Path(__file__).resolve().parent.parent
args = sys.argv[1:]
own = None
if "--out" in args:
    at = args.index("--out")
    own, args = args[at + 1], args[:at] + args[at + 2:]
name, wanted = args[0], {int(one) for one in args[1:]}
KST = datetime.timezone(datetime.timedelta(hours=9))


def said(at):
    return datetime.datetime.fromtimestamp(at / 1000, KST).strftime("%a %m-%d %H:%M:%S")


def packed(path):
    return {x["id"]: x for x in map(json.loads, gzip.open(path, "rt"))} if path.exists() else {}


rang = {v: packed(HERE / "results" / v / f"{name}.jsonl.gz") for v in ("main", "bcd8568", "round2", "round3")}
if own:
    rang["yours"] = {x["id"]: x for f in glob.glob(f"{own}/{name}.[0-9]*") for x in map(json.loads, open(f))}
for one, history in packed(HERE / "histories" / f"{name}.jsonl.gz").items():
    if one not in wanted:
        continue
    print(f"--- {name} {one} {history.get('name', '')}")
    for promise in history.get("promises") or [history.get("source"), history["schedule"]]:
        if promise:
            print("  promise", json.dumps({k: v for k, v in promise.items() if k not in ("zone", "country")}))
    for op in history["ops"]:
        rest = {k: said(v) if k in ("happened", "turn", "to", "until") and isinstance(v, int) else v for k, v in op.items() if k != "t"}
        print("  ", said(op["t"]), rest)
    for version, results in rang.items():
        x = results.get(one)
        if x is None:
            print(f"  {version:8} no result")
        elif "bad" in x:
            print(f"  {version:8} refused: {x['bad'][:160]}")
        else:
            print(f"  {version:8}", "; ".join(f"[{z[4]}] {said(z[0])}" + (f" at {said(z[1])}" if z[1] - z[0] > 60000 else "") for z in x["rung"]))
