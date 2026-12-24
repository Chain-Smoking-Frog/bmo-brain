//! What a turn's recall searches by (docs/design.md, 「Recall」): the situation the turn names, its cues with how
//! many live memories each is linked to, and the order a search by them reads in.

use std::collections::{BTreeMap, BTreeSet};

use bmo_brain_client::{RecallAsk, SubjectKey};
use sqlx::PgConnection;

use super::Held;
use super::matching::UNTIED;
use super::ranking::Weighed;
use super::reading::Reading;
use super::rules::Rules;
use super::spread::Node;
use super::subjects::subject_id;
use super::words::stems;

/// The order a search by cues reads its candidates in before the cap cuts them: the sum of the weights of the
/// cues a row holds, its stems' and its subjects', highest first; then importance, then the id. Never the
/// latest use, so a row long unused is not the first the cap leaves out (docs/design.md, 「Recall」). The
/// arguments are the placeholders of the stem cues, their weights, the subject cues and theirs.
pub(crate) fn cue_order(stems: u8, stem_weights: u8, subjects: u8, subject_weights: u8) -> String {
  format!(
    "COALESCE((SELECT SUM(c.w) FROM UNNEST(${stems}::text[], ${stem_weights}::float8[]) AS c (s, w) \
     WHERE c.s = ANY(memories.words)), 0) \
     + COALESCE((SELECT SUM(c.w) FROM memory_subjects ms \
     JOIN UNNEST(${subjects}::bigint[], ${subject_weights}::float8[]) AS c (id, w) ON c.id = ms.subject_id \
     WHERE ms.memory_id = memories.id), 0) DESC, importance DESC, id DESC"
  )
}

/// The words of a text, lowercased, as a condition is matched by: runs of letters and digits.
pub(super) fn words(text: &str) -> BTreeSet<String> {
  text
    .split(|c: char| !c.is_alphanumeric())
    .filter(|word| word.chars().count() >= 2)
    .map(|word| word.to_lowercase())
    .collect()
}

/// Whether the turn's words hold a condition: at least `share` of the condition's words are among them.
pub(super) fn holds(condition: &str, asked: &BTreeSet<String>, share: f64) -> bool {
  let mine = words(condition);
  if mine.is_empty() {
    return false;
  }
  let held = mine.intersection(asked).count() as f64 / mine.len() as f64;
  held >= share
}

/// What a turn names and says, as its recall reads them.
pub(super) struct Situation {
  pub(super) room: Option<i64>,
  pub(super) speakers: Vec<i64>,
  /// The named subjects that are a person or a room, and the others, an episode aside.
  pub(super) people: BTreeSet<i64>,
  pub(super) others: BTreeSet<i64>,
  /// The standing subjects the turn names or is about: the room, the speakers, the ask's subjects and concepts,
  /// and the concepts whose every stem its words hold.
  pub(super) named: Vec<i64>,
  pub(super) asked: BTreeSet<String>,
  pub(super) stems: BTreeSet<String>,
}

impl Situation {
  pub(super) async fn read(conn: &mut PgConnection, brain_id: i64, ask: &RecallAsk) -> Held<Self> {
    let room = match &ask.room {
      Some(room) => subject_id(conn, brain_id, room).await?,
      None => None,
    };
    let mut speakers = Vec::new();
    for speaker in &ask.speakers {
      if let Some(id) = subject_id(conn, brain_id, speaker).await? {
        speakers.push(id);
      }
    }
    let asked = words(&ask.words);
    let turn_stems = stems(&ask.words);

    let mut named: Vec<i64> = room.into_iter().chain(speakers.iter().copied()).collect();
    let concepts = ask.concepts.iter().map(|phrase| SubjectKey {
      kind: "concept".to_owned(),
      key: stems(phrase).into_iter().collect::<Vec<_>>().join("-"),
    });
    for subject in ask.subjects.iter().cloned().chain(concepts) {
      named.extend(subject_id(conn, brain_id, &subject).await?);
    }
    let said: Vec<i64> = sqlx::query_scalar(
      "SELECT id FROM subjects WHERE brain_id = $1 AND type = 'concept' AND string_to_array(key, '-') <@ $2",
    )
    .bind(brain_id)
    .bind(turn_stems.iter().cloned().collect::<Vec<String>>())
    .fetch_all(&mut *conn)
    .await?;
    named.extend(said);
    named.sort_unstable();
    named.dedup();
    let kinds: Vec<(i64, String)> = sqlx::query_as("SELECT id, type FROM subjects WHERE id = ANY($1)")
      .bind(&named)
      .fetch_all(&mut *conn)
      .await?;
    let (people, others): (Vec<_>, Vec<_>) = kinds
      .into_iter()
      .filter(|(_, kind)| kind != "episode")
      .partition(|(_, kind)| kind == "person" || kind == "room");
    Ok(Self {
      room,
      speakers,
      people: people.into_iter().map(|(id, _)| id).collect(),
      others: others.into_iter().map(|(id, _)| id).collect(),
      named,
      asked,
      stems: turn_stems,
    })
  }
}

/// A turn's cues and how many live memories of the brain each is linked to (docs/design.md, 「Recall」): the
/// subjects it names that stand and the stems its words hold, read once for a recall or a similar ask, with
/// the number of the brain's live memories and their mean number of stems.
pub(crate) struct Cues {
  subjects: BTreeMap<i64, i64>,
  stems: BTreeMap<String, i64>,
  pub(super) live: i64,
  mean_length: f64,
}

impl Cues {
  /// The cues and their fans as a recall's reading of the brain holds them.
  pub(super) fn over(reading: &Reading, subjects: &[i64], stems: &BTreeSet<String>) -> Self {
    let (live, mean_length) = reading.size();
    Self {
      subjects: subjects.iter().map(|id| (*id, reading.subject_fan(*id))).collect(),
      stems: reading.stem_fans(stems),
      live,
      mean_length,
    }
  }

  /// The cues and their fans: for a subject the live rows about it, for a stem the live rows holding it.
  pub(crate) async fn read(
    conn: &mut PgConnection,
    brain_id: i64,
    subjects: &[i64],
    stems: &BTreeSet<String>,
  ) -> Held<Self> {
    let mut by_subject: BTreeMap<i64, i64> = subjects.iter().map(|id| (*id, 0)).collect();
    let fans: Vec<(i64, i64)> = sqlx::query_as(
      "SELECT ms.subject_id, COUNT(*) FROM memory_subjects ms JOIN memories m ON m.id = ms.memory_id \
       WHERE ms.subject_id = ANY($1) AND m.brain_id = $2 AND m.status IN ('active', 'pending') \
       GROUP BY ms.subject_id",
    )
    .bind(subjects)
    .bind(brain_id)
    .fetch_all(&mut *conn)
    .await?;
    by_subject.extend(fans);
    let asked: Vec<String> = stems.iter().cloned().collect();
    let mut by_stem: BTreeMap<String, i64> = asked.iter().map(|stem| (stem.clone(), 0)).collect();
    let fans: Vec<(String, i64)> = sqlx::query_as(
      "SELECT stem, COUNT(*) FROM memories, UNNEST(words) AS stem WHERE brain_id = $1 \
       AND NOT node AND status IN ('active', 'pending') AND words && $2 AND stem = ANY($2) GROUP BY stem",
    )
    .bind(brain_id)
    .bind(&asked)
    .fetch_all(&mut *conn)
    .await?;
    by_stem.extend(fans);
    let (live, mean_length): (i64, f64) = sqlx::query_as(
      "SELECT COUNT(*), COALESCE(AVG(COALESCE(cardinality(words), 0)), 0)::float8 FROM memories \
       WHERE brain_id = $1 AND NOT node AND status IN ('active', 'pending')",
    )
    .bind(brain_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(Self {
      subjects: by_subject,
      stems: by_stem,
      live,
      mean_length,
    })
  }

  /// Whether every stem cue such a row holds is a common one: held by more than three live rows and by more
  /// than `share` of them; false where it holds none.
  pub(super) fn only_common(&self, stems: &BTreeSet<String>, share: f64) -> bool {
    let most = (self.live as f64 * share).max(3.0);
    let mut fans = self.stem_fans(stems).peekable();
    fans.peek().is_some() && fans.all(|fan| fan as f64 > most)
  }

  /// The most a cue set gives a row: the log of the brain's live memories, as though every cue reached that
  /// row alone.
  pub(crate) fn most(&self) -> f64 {
    (self.live.max(1) as f64).ln()
  }

  /// What the turn's walk restarts at from its subjects and rows (「Recall」): each subject cue some live row
  /// is about, by ln((N + 1) / fan); each row the cues reach, by its relevance and ln((N + 1) / N), so that a
  /// cue every row holds still seeds; and each row near in meaning, by its cosine times ln(N + 1).
  pub(super) fn seeds(&self, standing: &[Weighed]) -> BTreeMap<Node, f64> {
    let live = self.live.max(1) as f64;
    let mut seeds: BTreeMap<Node, f64> = self
      .subjects
      .iter()
      .filter(|(_, fan)| **fan > 0)
      .map(|(id, fan)| (Node::Subject(*id), ((live + 1.0) / *fan as f64).ln()))
      .collect();
    for weighed in standing {
      let by_cues = if weighed.reached { weighed.relevance + ((live + 1.0) / live).ln() } else { 0.0 };
      let by_meaning = weighed.vector.unwrap_or(0.0).max(0.0) * (live + 1.0).ln();
      // A row a node leads to seeds the walk too, the less the more steps away it is.
      let by_nodes = match weighed.hops {
        UNTIED => 0.0,
        hops => (live + 1.0).ln() * 0.5_f64.powi(i32::from(hops)),
      };
      *seeds.entry(Node::Memory(weighed.memory.id)).or_default() += by_cues + by_meaning + by_nodes;
    }
    seeds
  }

  /// A cue's weight before the share of the attention: the log of the brain's live memories over its fan.
  fn weight(&self, fan: i64) -> f64 {
    let live = self.live.max(1);
    (live as f64 / fan.clamp(1, live) as f64).ln()
  }

  /// The stem cues and their weights, in one order.
  pub(crate) fn stem_weights(&self) -> (Vec<String>, Vec<f64>) {
    self.stems.iter().map(|(stem, fan)| (stem.clone(), self.weight(*fan))).unzip()
  }

  /// The subject cues and their weights, in one order.
  pub(crate) fn subject_weights(&self) -> (Vec<i64>, Vec<f64>) {
    self.subjects.iter().map(|(id, fan)| (*id, self.weight(*fan))).unzip()
  }

  /// The fans of the subject cues a memory about these subjects is linked to.
  fn subject_fans<'a>(&'a self, subjects: &'a [i64]) -> impl Iterator<Item = i64> + 'a {
    subjects.iter().filter_map(|id| self.subjects.get(id).copied())
  }

  /// The fans of the stem cues a memory holding these stems is linked to.
  fn stem_fans<'a>(&'a self, stems: &'a BTreeSet<String>) -> impl Iterator<Item = i64> + 'a {
    stems.iter().filter_map(|stem| self.stems.get(stem).copied())
  }

  /// Whether a memory holding these stems holds a stem cue.
  pub(crate) fn holds_stem(&self, stems: &BTreeSet<String>) -> bool {
    self.stem_fans(stems).next().is_some()
  }

  /// Whether any cue reaches such a memory.
  pub(crate) fn reaches(&self, subjects: &[i64], stems: &BTreeSet<String>) -> bool {
    self.subject_fans(subjects).next().is_some() || self.holds_stem(stems)
  }

  /// The relevance of such a memory: each cue linked to it gives its share of the attention times the log of
  /// the brain's live memories over its fan, never below zero; a stem's weighed by BM25's length term for a
  /// row of this many stems against the brain's mean.
  pub(crate) fn relevance(&self, rules: &Rules, subjects: &[i64], stems: &BTreeSet<String>) -> f64 {
    let count = self.subjects.len() + self.stems.len();
    if count == 0 {
      return 0.0;
    }
    let share = 1.0 / count as f64;
    let weight = |fan: i64| share * self.weight(fan);
    let relative = if self.mean_length > 0.0 { stems.len() as f64 / self.mean_length } else { 1.0 };
    let length =
      (rules.bm25_k1 + 1.0) / (1.0 + rules.bm25_k1 * (1.0 - rules.bm25_b + rules.bm25_b * relative));
    self.subject_fans(subjects).map(weight).sum::<f64>()
      + self.stem_fans(stems).map(|fan| weight(fan) * length).sum::<f64>()
  }
}
