//! The words recall reads by (docs/design.md, 「Recall」): a text's words lowercased, English stop words left
//! out, each reduced to its Snowball stem; the stems of a brain's rows kept on the rows; and the
//! Jaccard overlap of two rows' stems.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use rust_stemmers::{Algorithm, Stemmer};
use sqlx::PgConnection;

use super::Held;

/// The English stop words of the Snowball project's list, contractions among them.
const STOP_WORDS: [&str; 174] = [
  "i",
  "me",
  "my",
  "myself",
  "we",
  "our",
  "ours",
  "ourselves",
  "you",
  "your",
  "yours",
  "yourself",
  "yourselves",
  "he",
  "him",
  "his",
  "himself",
  "she",
  "her",
  "hers",
  "herself",
  "it",
  "its",
  "itself",
  "they",
  "them",
  "their",
  "theirs",
  "themselves",
  "what",
  "which",
  "who",
  "whom",
  "this",
  "that",
  "these",
  "those",
  "am",
  "is",
  "are",
  "was",
  "were",
  "be",
  "been",
  "being",
  "have",
  "has",
  "had",
  "having",
  "do",
  "does",
  "did",
  "doing",
  "would",
  "should",
  "could",
  "ought",
  "i'm",
  "you're",
  "he's",
  "she's",
  "it's",
  "we're",
  "they're",
  "i've",
  "you've",
  "we've",
  "they've",
  "i'd",
  "you'd",
  "he'd",
  "she'd",
  "we'd",
  "they'd",
  "i'll",
  "you'll",
  "he'll",
  "she'll",
  "we'll",
  "they'll",
  "isn't",
  "aren't",
  "wasn't",
  "weren't",
  "hasn't",
  "haven't",
  "hadn't",
  "doesn't",
  "don't",
  "didn't",
  "won't",
  "wouldn't",
  "shan't",
  "shouldn't",
  "can't",
  "cannot",
  "couldn't",
  "mustn't",
  "let's",
  "that's",
  "who's",
  "what's",
  "here's",
  "there's",
  "when's",
  "where's",
  "why's",
  "how's",
  "a",
  "an",
  "the",
  "and",
  "but",
  "if",
  "or",
  "because",
  "as",
  "until",
  "while",
  "of",
  "at",
  "by",
  "for",
  "with",
  "about",
  "against",
  "between",
  "into",
  "through",
  "during",
  "before",
  "after",
  "above",
  "below",
  "to",
  "from",
  "up",
  "down",
  "in",
  "out",
  "on",
  "off",
  "over",
  "under",
  "again",
  "further",
  "then",
  "once",
  "here",
  "there",
  "when",
  "where",
  "why",
  "how",
  "all",
  "any",
  "both",
  "each",
  "few",
  "more",
  "most",
  "other",
  "some",
  "such",
  "no",
  "nor",
  "not",
  "only",
  "own",
  "same",
  "so",
  "than",
  "too",
  "very",
];

static STOPPED: LazyLock<BTreeSet<&'static str>> = LazyLock::new(|| STOP_WORDS.into_iter().collect());

static STEMMER: LazyLock<Stemmer> = LazyLock::new(|| Stemmer::create(Algorithm::English));

/// The stems of a text: its runs of letters, digits and inner apostrophes, lowercased, the stop words and the
/// one-character words left out, each reduced to its Snowball stem, each once.
pub fn stems(text: &str) -> BTreeSet<String> {
  text
    .to_lowercase()
    .replace('\u{2019}', "'")
    .split(|c: char| !(c.is_alphanumeric() || c == '\''))
    .map(|word| word.trim_matches('\''))
    .filter(|word| word.chars().count() >= 2 && !STOPPED.contains(word))
    .map(|word| STEMMER.stem(word).replace('\'', ""))
    .filter(|stem| !stem.is_empty())
    .collect()
}

/// The stems a row is reached and compared by: its text's and its recall condition's.
pub fn row_stems(text: &str, condition: Option<&str>) -> BTreeSet<String> {
  let mut all = stems(text);
  all.extend(condition.into_iter().flat_map(stems));
  all
}

/// The Jaccard overlap of two stem sets: what they share over what either holds; nothing where both are empty.
pub fn overlap(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
  let shared = a.intersection(b).count();
  let union = a.len() + b.len() - shared;
  if union == 0 {
    return 0.0;
  }
  shared as f64 / union as f64
}

/// The stems of every row of a brain not indexed yet, kept on the rows: the live ones a recall reaches, and the
/// closed ones a reading as of a past moment reaches.
pub(crate) async fn index_words(conn: &mut PgConnection, brain_id: i64) -> Held<()> {
  let rows: Vec<(i64, String, Option<String>)> =
    sqlx::query_as("SELECT id, text, recall_condition FROM memories WHERE brain_id = $1 AND words IS NULL")
      .bind(brain_id)
      .fetch_all(&mut *conn)
      .await?;
  if rows.is_empty() {
    return Ok(());
  }
  let ids: Vec<i64> = rows.iter().map(|(id, _, _)| *id).collect();
  let joined: Vec<String> = rows
    .iter()
    .map(|(_, text, condition)| {
      row_stems(text, condition.as_deref()).into_iter().collect::<Vec<_>>().join(" ")
    })
    .collect();
  sqlx::query(
    "UPDATE memories m SET words = string_to_array(stemmed.joined, ' ') \
     FROM UNNEST($1::bigint[], $2::text[]) AS stemmed (id, joined) WHERE m.id = stemmed.id",
  )
  .bind(&ids)
  .bind(&joined)
  .execute(&mut *conn)
  .await?;
  Ok(())
}

/// The fewest characters two stems share at their beginning for a search to be widened from one to the other:
/// two where a stem holds a letter beyond ASCII, whose scripts carry a word in few characters and join their
/// endings and particles to it, four where it is ASCII alone, whose short beginnings begin too many words.
fn least(stem: &str) -> usize {
  if stem.is_ascii() { 4 } else { 2 }
}

/// Whether a search by one stem widens to another: the two share a beginning of at least the least for their
/// script, which leaves out at most the last two characters of the shorter, the ending its form adds.
fn widens_to(asked: &str, other: &str) -> bool {
  let shared = asked.chars().zip(other.chars()).take_while(|(a, b)| a == b).count();
  let shorter = asked.chars().count().min(other.chars().count());
  shared >= least(asked).max(shorter.saturating_sub(2))
}

/// The stems of a brain's rows a search that found nothing is widened to (docs/design.md, 「Recall」): each one
/// that shares its beginning with one of the asked stems as `widens_to` says, the asked stems themselves left
/// out.
pub(crate) async fn widened(
  conn: &mut PgConnection,
  brain_id: i64,
  asked: &BTreeSet<String>,
) -> Held<BTreeSet<String>> {
  // A stem holds letters and digits alone, so no character of it means anything to LIKE.
  let beginnings: Vec<String> = asked
    .iter()
    .filter_map(|stem| {
      let least = least(stem);
      (stem.chars().count() >= least).then(|| format!("{}%", stem.chars().take(least).collect::<String>()))
    })
    .collect();
  if beginnings.is_empty() {
    return Ok(BTreeSet::new());
  }
  let found: Vec<String> = sqlx::query_scalar(
    "SELECT DISTINCT stem FROM memories, UNNEST(words) AS stem WHERE brain_id = $1 AND NOT node AND stem LIKE ANY($2)",
  )
  .bind(brain_id)
  .bind(&beginnings)
  .fetch_all(&mut *conn)
  .await?;
  Ok(
    found
      .into_iter()
      .filter(|stem| !asked.contains(stem) && asked.iter().any(|one| widens_to(one, stem)))
      .collect(),
  )
}
