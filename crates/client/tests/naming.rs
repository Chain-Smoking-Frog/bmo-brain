//! Which words name a person (docs/design.md, 「Moving memories onto nodes」).

use bmo_brain_client::naming::says;

#[test]
fn a_name_is_said_only_as_a_word_of_its_own() {
  let said = [
    ("가람이 왔다", "가람"),
    ("가람이형이", "가람"),
    ("가람이한테", "가람"),
    ("보리에게만", "보리"),
    ("보리형님께서는", "보리"),
    ("보리-hyung said", "보리"),
    ("Tester's", "tester"),
    ("Tester가", "tester"),
    ("@tester said", "Tester"),
    ("Ask tester.", "Tester"),
    ("Tester/보리", "Tester"),
  ];
  let unsaid = [
    ("앞보리", "보리"),
    ("보리밭", "보리"),
    ("tester/app-web", "tester"),
    ("~/repos/tester/x", "tester"),
    ("a@tester", "tester"),
    ("tester_bot", "tester"),
    ("GHSA-qa58-7h65", "QA"),
    ("8845QA", "QA"),
    ("QA-2024", "QA"),
    ("anything", " "),
  ];
  for (cases, expected) in [(&said[..], true), (&unsaid[..], false)] {
    for &(text, name) in cases {
      assert_eq!(says(text, name), expected, "{name} in {text}");
    }
  }
}
