//! Who an agent may call what in a room, read from its people's `name` rows (docs/design.md, 「A person is a
//! subject」).

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use bmo_brain_client::naming::HONORIFICS;
use bmo_brain_client::{AddressLine, AddressedPerson, SubjectKey};
use regex::Regex;

use super::brains::brain_of;
use super::moves::named_as_agent;
use super::sheets::reaches;
use super::subjects::subject_id;
use super::{Held, Store};

/// The most people one reading answers.
const PEOPLE_MOST: usize = 500;

/// The longest a row that is a name and nothing more runs, in characters and in words.
const NAME_CHARS_MOST: usize = 40;
const NAME_WORDS_MOST: usize = 4;

/// The most words a quoted form of address runs.
const QUOTED_WORDS_MOST: usize = 2;

/// The common Korean family names of one syllable.
const SURNAMES: &str =
  "김이박최정강조윤장임한오서신권황안송전홍유고문양손배백허남심노하곽성차주우구민류나진지엄";

/// The words between quotation marks; an apostrophe within a word opens none.
static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
  Regex::new(r#""([^"]+)"|“([^”]+)”|‘([^’]+)’|「([^」]+)」|『([^』]+)』|(?:^|[^\p{L}\p{N}])'([^']+)'"#)
    .expect("the pattern reads")
});

/// One `name` row of one person.
#[derive(sqlx::FromRow)]
struct NameRow {
  subject: i64,
  key: String,
  id: i64,
  text: String,
  importance: i16,
  reached: bool,
}

/// A person as their rows are gathered.
#[derive(Default)]
struct Gathered {
  key: String,
  names: Vec<String>,
  lines: Vec<AddressLine>,
  importance: i16,
}

impl Gathered {
  fn call(&mut self, name: &str) {
    let folded = name.to_lowercase();
    if name.chars().count() > 1 && !self.names.iter().any(|known| known.to_lowercase() == folded) {
      self.names.push(name.to_owned());
    }
  }

  /// The forms a written name is called by: as written, without its honorifics, and the given name of a Korean
  /// one written in full.
  fn call_by(&mut self, written: &str) {
    let bare = without_honorifics(written);
    if bare.is_empty() {
      return;
    }
    self.call(written);
    self.call(bare);
    // Taken from the name as written: a given name may itself end as an honorific does.
    if let Some(given) = given_name(written).filter(|given| !without_honorifics(given).is_empty()) {
      self.call(given);
    }
  }

  fn read(&mut self, row: NameRow) {
    if is_name_alone(&row.text) {
      let first = row.text.split('/').next().unwrap_or_default();
      self.call_by(first.trim_matches(|c: char| !c.is_alphanumeric()));
      return;
    }
    for quoted in quoted(&row.text) {
      let fits = quoted.split_whitespace().count() <= QUOTED_WORDS_MOST
        && !quoted.contains(['.', ';', ':', ',', '!', '?', '…']);
      if fits {
        self.call_by(quoted.trim());
      }
    }
    self.importance = self.importance.max(row.importance);
    self.lines.push(AddressLine {
      id: row.id,
      text: row.text.trim().to_owned(),
    });
  }
}

fn quoted(text: &str) -> impl Iterator<Item = &str> {
  QUOTED
    .captures_iter(text)
    .filter_map(|found| found.iter().skip(1).flatten().next())
    .map(|words| words.as_str())
}

/// Whether a `name` row is a name and nothing more, rather than words on how someone is addressed.
fn is_name_alone(text: &str) -> bool {
  let text = text.trim();
  text.chars().count() <= NAME_CHARS_MOST
    && text.split_whitespace().count() <= NAME_WORDS_MOST
    && !text.contains(['.', ';', ':', '"', '“', '”', '‘', '「', '」', '『', '』'])
    && quoted(text).next().is_none()
}

/// The name less every honorific after it; empty where it is honorifics alone.
fn without_honorifics(name: &str) -> &str {
  let mut rest = name.trim();
  while let Some(shorter) = HONORIFICS
    .split('|')
    .filter_map(|honorific| rest.strip_suffix(honorific))
    .min_by_key(|left| left.len())
  {
    rest = shorter.trim_end();
  }
  rest
}

/// The two syllables after a common family name, written with a space between or without.
fn given_name(name: &str) -> Option<&str> {
  let surname = name.chars().next().filter(|first| SURNAMES.contains(*first))?;
  let given = name[surname.len_utf8()..].trim_start();
  (given.chars().count() == 2 && given.chars().all(|c| ('가'..='힣').contains(&c))).then_some(given)
}

impl Store {
  /// The people of a brain as words may name them in the room of this key, or outside any room: those with a
  /// line saying how they are addressed first, by that line's importance, then by how much is known of them.
  /// The agent itself is left out, and no row about another room is read.
  pub async fn addressed_people(&self, brain_id: i64, room: Option<&str>) -> Held<Vec<AddressedPerson>> {
    let mut conn = self.connection().await?;
    let brain = brain_of(&mut conn, brain_id).await?;
    let room = match room {
      Some(key) => {
        let named = SubjectKey {
          kind: "room".to_owned(),
          key: key.to_owned(),
        };
        subject_id(&mut conn, brain_id, &named).await?
      }
      None => None,
    };
    // Every room's rows are read, since the agent may be named in a row this room does not reach.
    let rows: Vec<NameRow> = sqlx::query_as(&format!(
      "SELECT s.id AS subject, s.key, m.id, m.text, m.importance, {} AS reached FROM subjects s \
       JOIN memory_subjects own ON own.subject_id = s.id JOIN memories m ON m.id = own.memory_id \
       WHERE s.brain_id = $1 AND m.brain_id = $1 AND s.type = 'person' AND m.type = 'name' \
       AND m.status = 'active' ORDER BY s.id, m.importance DESC, m.id DESC",
      reaches("$2")
    ))
    .bind(brain_id)
    .bind(room)
    .fetch_all(&mut *conn)
    .await?;
    let selves: HashSet<i64> =
      named_as_agent(&brain, rows.iter().map(|row| (row.subject, row.text.as_str())));

    let mut people: BTreeMap<i64, Gathered> = BTreeMap::new();
    for row in rows.into_iter().filter(|row| row.reached && !selves.contains(&row.subject)) {
      let person = people.entry(row.subject).or_default();
      person.key.clone_from(&row.key);
      person.read(row);
    }

    let ids: Vec<i64> = people.keys().copied().collect();
    let known: Vec<(i64, i64)> = sqlx::query_as(&format!(
      "SELECT own.subject_id, count(*) FROM memory_subjects own JOIN memories m ON m.id = own.memory_id \
       WHERE own.subject_id = ANY($1) AND m.status = 'active' AND {} GROUP BY own.subject_id",
      reaches("$2")
    ))
    .bind(&ids)
    .bind(room)
    .fetch_all(&mut *conn)
    .await?;
    let known: HashMap<i64, i64> = known.into_iter().collect();

    let mut people: Vec<(i64, Gathered)> = people
      .into_iter()
      .filter(|(_, person)| !person.names.is_empty() || !person.lines.is_empty())
      .collect();
    people.sort_by_key(|(id, person)| {
      (
        person.lines.is_empty(),
        Reverse(person.importance),
        Reverse(known.get(id).copied()),
        *id,
      )
    });
    Ok(
      people
        .into_iter()
        .take(PEOPLE_MOST)
        .map(|(_, person)| AddressedPerson {
          key: person.key,
          names: person.names,
          lines: person.lines,
        })
        .collect(),
    )
  }
}
