//! `bmo-brain holder declare <file>` (docs/boundary-api.md, 「Declarations and holders」): a holder's set read from
//! its TOML file into the body `POST /declarations` takes, the brain's reach read off the data root's env file, and
//! no declaration where no brain is reached, which passes, and a reach file that does not read or misses a value refused; a data root named by no variable is refused.

use bmo_brain::holder::{HolderFile, declare, reach};
use serde_json::json;

// A folder of the test's own under the system's temporary folder, made empty.
fn folder(name: &str) -> std::path::PathBuf {
  let at = std::env::temp_dir().join(format!("brain-holder-{name}-{}", std::process::id()));

  let _ = std::fs::remove_dir_all(&at);
  std::fs::create_dir_all(&at).unwrap();
  at
}

#[test]
fn a_holder_s_file_is_the_declaration_body() {
  let held: HolderFile = toml::from_str(
    r#"
held_by = "service-a"

[[memory]]
key = "when"
type = "tip"
situations = ["a situation of service a"]
always = true
text = "Use service a so."
importance = 7

[[memory]]
key = "tied"
type = "rule"
text = "Close what you open."
situations = ["A task was finished."]
matters = ["service a"]
always = true
"#,
  )
  .unwrap();

  assert_eq!(
    held.declaration(),
    json!({ "heldBy": "service-a", "memories": [
      { "key": "when", "type": "tip", "text": "Use service a so.", "situations": ["a situation of service a"], "always": true, "importance": 7 },
      { "key": "tied", "type": "rule", "text": "Close what you open.",
        "situations": ["A task was finished."], "matters": ["service a"], "always": true }
    ] })
  );
}

#[test]
fn the_reach_is_read_off_the_env_file_each_value_verbatim() {
  let root = folder("reach");

  assert!(reach(&root).unwrap().is_none(), "no file stands");

  std::fs::create_dir_all(root.join("env")).unwrap();
  std::fs::write(root.join("env/brain.env"), "BRAIN_ADDRESS=http://127.0.0.1:9/\nBRAIN_TOKEN=a=b#c\n")
    .unwrap();

  let reached = reach(&root).unwrap().unwrap();

  assert_eq!((reached.address.as_str(), reached.token.as_str()), ("http://127.0.0.1:9", "a=b#c"));
}

#[test]
fn an_env_file_that_does_not_read_or_misses_a_value_is_refused_naming_it() {
  let root = folder("unread");

  std::fs::create_dir_all(root.join("env/brain.env")).unwrap();

  let unread = reach(&root).err().expect("a file that does not read is refused");

  assert!(unread.contains("brain.env does not read"), "{unread}");

  let root = folder("missing");

  std::fs::create_dir_all(root.join("env")).unwrap();
  std::fs::write(root.join("env/brain.env"), "BRAIN_ADDRESS=http://127.0.0.1:9\n").unwrap();

  let missing = reach(&root).err().expect("a file naming no token is refused");

  assert!(missing.contains("names no BRAIN_TOKEN"), "{missing}");

  std::fs::write(root.join("env/brain.env"), "BRAIN_TOKEN=a\n").unwrap();

  let missing = reach(&root).err().expect("a file naming no address is refused");

  assert!(missing.contains("names no BRAIN_ADDRESS"), "{missing}");
}

#[tokio::test]
async fn no_brain_reached_declares_nothing_and_passes() {
  let root = folder("none");
  let file = root.join("holder.toml");

  std::fs::write(&file, "held_by = \"service-a\"\n").unwrap();
  // SAFETY: the test sets the variable before anything reads it, and no other test of this binary reads it.
  unsafe { std::env::set_var("BMO_DATA_DIR", &root) };

  let outcome = declare(&file).await;

  assert_eq!(outcome.code, 0, "{}", outcome.line);
  assert!(outcome.line.contains("nothing declared"), "{}", outcome.line);
}

#[test]
fn a_data_root_named_by_neither_variable_is_refused_naming_both() {
  let out = std::process::Command::new(env!("CARGO_BIN_EXE_bmo-brain"))
    .env_clear()
    .args(["holder", "withdraw", "service-a"])
    .output()
    .unwrap();
  let line = String::from_utf8_lossy(&out.stdout);

  assert_eq!(out.status.code(), Some(1), "{line}");
  assert!(line.contains("neither BMO_DATA_DIR nor HOME is set"), "{line}");
}

#[test]
fn a_holder_presents_the_key_of_its_own_unit_where_the_data_root_holds_one_else_the_token() {
  let root = folder("bearer");
  let reached = bmo_brain::holder::Reach {
    address: "http://127.0.0.1:9".to_owned(),
    token: "the-token".to_owned(),
  };

  assert_eq!(bmo_brain::holder::bearer(&root, "unit-a", &reached), "the-token");

  std::fs::create_dir_all(root.join("env/identity")).unwrap();
  std::fs::write(root.join("env/identity/unit-a.token"), "key-a\n").unwrap();

  assert_eq!(bmo_brain::holder::bearer(&root, "unit-a", &reached), "key-a");
  assert_eq!(bmo_brain::holder::bearer(&root, "unit-b", &reached), "the-token");
  assert_eq!(bmo_brain::holder::bearer(&root, "../unit-a", &reached), "the-token");
}
