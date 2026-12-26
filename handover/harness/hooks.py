"""hooks.py <checkout> <n|w> [--main]: a settable clock, a record of every ring, and the replay as the only test."""
import pathlib, shutil, sys

root, kind, old_main = pathlib.Path(sys.argv[1]), sys.argv[2], "--main" in sys.argv


def edit(path, pairs):
    text = (root / path).read_text()
    for old, new in pairs:
        assert text.count(old) == 1, (path, text.count(old), old)
        text = text.replace(old, new)
    (root / path).write_text(text)


edit("src/store/mod.rs", [("pub fn now() -> i64 {\n", """thread_local! {
  pub static CLOCK: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
  pub static RUNG: std::cell::RefCell<Vec<(i64, i64, i64, Vec<String>, Vec<usize>, i64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn now() -> i64 {
  let set = CLOCK.with(|clock| clock.get());
  if set != 0 {
    return set;
  }
""")])
ids = "due.names.clone()" if old_main else "due.signals.iter().map(|(_, id)| id.clone()).collect::<Vec<_>>()"
mark = "    // What a chain counts its next turn from, were this one told now.\n"
edit("src/store/waking.rs", [(mark, "    super::RUNG.with(|rung| rung.borrow_mut().push((due.at, super::now(), lineage, " + ids
                              + ", due.rules.iter().copied().collect(), after)));\n" + mark)])
if old_main:
    edit("src/schedule/mod.rs", [
        ("  pub rules: BTreeSet<usize>,\n", "  pub rules: BTreeSet<usize>,\n  pub names: Vec<String>,\n"),
        ("  name: Name,\n  rules: BTreeSet<usize>,\n", "  name: Name,\n  rules: BTreeSet<usize>,\n  names: Vec<String>,\n"),
        ("          rules: BTreeSet::new(),\n          unconfirmed,\n",
         "          rules: BTreeSet::new(),\n          names: Vec::new(),\n          unconfirmed,\n"),
        ("        entry.name = entry.name.clone().min(turn.name);",
         "        if let Name::Signal(id) = &turn.name {\n          entry.names.push(id.clone());\n        }\n"
         "        entry.name = entry.name.clone().min(turn.name);"),
        ("          rules: turn.rules.clone(),\n", "          rules: turn.rules.clone(),\n          names: turn.names.clone(),\n")])
(root / "tests/main.rs").write_text("#![allow(dead_code, unused_imports)]\nmod replay;\nmod support;\n")
shutil.copy(pathlib.Path(__file__).parent / f"replay-{kind}.rs", root / "tests/replay.rs")
