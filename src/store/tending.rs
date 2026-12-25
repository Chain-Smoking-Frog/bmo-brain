//! What a tending keeps and reads (docs/design.md, 「Tending」): its runs, the rows still untied, the pairs close
//! enough to be one, and the check of whether a past ask still reaches what it needs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use bmo_brain_client::{Moment, Only, RecallAsk, RecallPart, SubjectKey, TendingCounts, TendingLeft};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};

use super::brains::brain_of;
use super::moves::Movable;
use super::readings::{ANSWER_FORM, Candidate, Question, head, listed, prompt};
use super::vectors::{dot, query_text, unit};
use super::{Fault, Held, Store, now};
use crate::base::ClassifierConfig;
use crate::classifier::{Model, number, numbers};

/// The answer's ceiling, over what the numbers of one question's rows take.
const ANSWER_TOKENS: i64 = 200;
/// What each row adds to the last question's ceiling, whose answer may name more rows than it asks for.
const TOKENS_A_ROW: i64 = 4;
/// How long one question of a check is waited for: nobody waits for a tending.
const PATIENCE: Duration = Duration::from_secs(900);

/// The rows a tending ties: what recall searches, less the instructions, which stand on their old road on every
/// turn until an administrator moves them, and less those judged to take no node.
const UNTIED: &str = "m.brain_id = $1 AND m.status IN ('active', 'pending') AND NOT m.node \
  AND m.held_by IS NULL AND m.type NOT IN ('persona', 'sheet', 'name', 'episode', 'rule', 'situation') \
  AND NOT EXISTS (SELECT 1 FROM memory_links l WHERE l.memory_id = m.id) \
  AND NOT EXISTS (SELECT 1 FROM node_moves v WHERE v.memory_id = m.id AND v.before->>'step' = 'none')";

/// The rows a tending may merge: live nodes, and rows that are no rule, situation, sheet or episode; none keyed,
/// held or fixed.
const COMPARABLE: &str = "brain_id = $1 AND status = 'active' AND key IS NULL AND held_by IS NULL AND NOT fixed \
  AND (node OR type NOT IN ('persona', 'sheet', 'name', 'episode', 'rule', 'situation'))";

/// One run under way.
pub(crate) struct Run {
  pub id: i64,
  pub counts: TendingCounts,
  pub error: Option<String>,
  /// The newest ask the run checks.
  through_ask: i64,
}

/// What stands of a brain's latest run.
pub(crate) struct Latest {
  pub started_at: i64,
  pub ended_at: Option<i64>,
  pub counts: TendingCounts,
  pub error: Option<String>,
}

/// Two rows close enough in meaning to be one, the older first.
pub(crate) struct Close {
  pub first: Movable,
  pub second: Movable,
  /// Each as the model is shown it: its type and words.
  pub shown: (String, String),
  /// Whether the two may be merged without the agent: the same persons, rooms, marks and conditions.
  pub mergeable: bool,
}

/// What checking one ask came to.
#[derive(Debug, Default)]
pub(crate) struct Checked {
  pub needed: i64,
  pub mended: i64,
  pub unreached: i64,
}

#[derive(sqlx::FromRow)]
struct Compared {
  id: i64,
  #[sqlx(rename = "type")]
  kind: String,
  text: String,
  node: bool,
  shared: bool,
  internal_only: bool,
  locked: bool,
  /// The persons and rooms it is about.
  whom: Vec<i64>,
  phrasings: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct PastAsk {
  words: String,
  moment: String,
  subject_ids: Vec<i64>,
  only_part: Option<String>,
  handed: Vec<i64>,
}

#[derive(Deserialize)]
struct Picked {
  needed: Vec<Value>,
}

/// What the readings of an ask's rows came to, by lineage.
struct Judgement {
  /// The rows a reading judged.
  examined: BTreeSet<i64>,
  /// Those the last reading picked of what both first readings need.
  needed: BTreeSet<i64>,
  /// Those neither first reading needs.
  unneeded: BTreeSet<i64>,
}

impl Compared {
  fn movable(&self) -> Movable {
    Movable {
      id: self.id,
      kind: self.kind.clone(),
      text: self.text.clone(),
      held: false,
      subjects: Vec::new(),
    }
  }

  fn shown(&self) -> String {
    let mut words = self.text.clone();
    for phrasing in &self.phrasings {
      words.push_str("; ");
      words.push_str(phrasing);
    }
    let words: String = words.chars().take(700).collect();
    format!("({}) {}", self.kind, words.replace('\n', " "))
  }

  fn one_with(&self, other: &Self) -> bool {
    self.whom == other.whom
      && (self.shared, self.internal_only, self.locked) == (other.shared, other.internal_only, other.locked)
  }
}

impl Store {
  /// The chat model the configuration names, if any.
  pub(crate) fn classifier(&self) -> Option<&ClassifierConfig> {
    self.readings.config()
  }

  /// The brain's unfinished run gone on with, or a new one.
  pub(crate) async fn open_run(&self, brain_id: i64) -> Held<Run> {
    let unfinished: Option<(i64, Value, i64)> = sqlx::query_as(
      "SELECT id, counts, through_ask FROM tendings WHERE brain_id = $1 AND ended_at IS NULL \
       ORDER BY id DESC LIMIT 1",
    )
    .bind(brain_id)
    .fetch_optional(&self.pool)
    .await?;
    let (id, counts, through_ask) = match unfinished {
      Some(row) => row,
      None => {
        sqlx::query_as(
          "INSERT INTO tendings (brain_id, started_at, through_ask) \
           VALUES ($1, $2, (SELECT COALESCE(MAX(id), 0) FROM asks WHERE brain_id = $1)) \
           RETURNING id, counts, through_ask",
        )
        .bind(brain_id)
        .bind(now())
        .fetch_one(&self.pool)
        .await?
      }
    };
    let error = counts["error"].as_str().map(str::to_owned);
    Ok(Run {
      id,
      counts: serde_json::from_value(counts).unwrap_or_default(),
      error,
      through_ask,
    })
  }

  pub(crate) async fn save_run(&self, run: &Run) -> Held<()> {
    let mut counts = serde_json::to_value(&run.counts).map_err(|why| Fault::Failed(why.to_string()))?;
    counts["error"] = json!(run.error);
    sqlx::query("UPDATE tendings SET counts = $2 WHERE id = $1")
      .bind(run.id)
      .bind(counts)
      .execute(&self.pool)
      .await?;
    Ok(())
  }

  pub(crate) async fn end_run(&self, run: &Run) -> Held<()> {
    self.save_run(run).await?;
    sqlx::query("UPDATE tendings SET ended_at = $2 WHERE id = $1")
      .bind(run.id)
      .bind(now())
      .execute(&self.pool)
      .await?;
    Ok(())
  }

  pub(crate) async fn latest_run(&self, brain_id: i64) -> Held<Option<Latest>> {
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let row: Option<(i64, Option<i64>, Value)> = sqlx::query_as(
      "SELECT started_at, ended_at, counts FROM tendings WHERE brain_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(brain_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(started_at, ended_at, counts)| Latest {
      started_at,
      ended_at,
      error: counts["error"].as_str().map(str::to_owned),
      counts: serde_json::from_value(counts).unwrap_or_default(),
    }))
  }

  pub(crate) async fn tending_left(&self, brain_id: i64) -> Held<TendingLeft> {
    let (untied, uncompared, unchecked): (i64, i64, i64) = sqlx::query_as(&format!(
      "SELECT (SELECT COUNT(*) FROM memories m WHERE {UNTIED}), \
       (SELECT COUNT(*) FROM memories WHERE {COMPARABLE} AND id > \
         (SELECT COALESCE(MAX(compared_through), 0) FROM tendings WHERE brain_id = $1)), \
       (SELECT COUNT(*) FROM asks WHERE brain_id = $1 AND checked_at IS NULL AND id <= \
         (SELECT through_ask FROM tendings WHERE brain_id = $1 ORDER BY id DESC LIMIT 1))"
    ))
    .bind(brain_id)
    .fetch_one(&self.pool)
    .await?;
    Ok(TendingLeft {
      untied,
      uncompared,
      unchecked,
    })
  }

  /// The ids of the next untied rows past `after`.
  pub(crate) async fn untied(&self, brain_id: i64, after: i64, most: i64) -> Held<Vec<i64>> {
    Ok(
      sqlx::query_scalar(&format!(
        "SELECT m.id FROM memories m WHERE {UNTIED} AND m.id > $2 ORDER BY m.id LIMIT $3"
      ))
      .bind(brain_id)
      .bind(after)
      .bind(most)
      .fetch_all(&self.pool)
      .await?,
    )
  }

  /// Those of these rows that stand tied to nothing noted as judged to take no node, so no run asks again.
  pub(crate) async fn note_untiable(&self, run: &str, ids: &[i64]) -> Held<u64> {
    let noted = sqlx::query(
      "INSERT INTO node_moves (run_id, memory_id, before, at) SELECT $1, m.id, '{\"step\": \"none\"}', $3 \
       FROM memories m WHERE m.id = ANY($2) \
       AND NOT EXISTS (SELECT 1 FROM memory_links l WHERE l.memory_id = m.id)",
    )
    .bind(run)
    .bind(ids)
    .bind(now())
    .execute(&self.pool)
    .await?;
    Ok(noted.rows_affected())
  }

  /// The pairs of a row newer than every one compared before with an older row, close in meaning and not judged
  /// yet, and how far the comparison reaches once each of them is settled.
  pub(crate) async fn close_rows(&self, brain_id: i64) -> Held<(Vec<Close>, i64)> {
    let through: i64 =
      sqlx::query_scalar("SELECT COALESCE(MAX(compared_through), 0) FROM tendings WHERE brain_id = $1")
        .bind(brain_id)
        .fetch_one(&self.pool)
        .await?;
    let model = self.vectors.model().unwrap_or_default().to_owned();
    let rows: Vec<Compared> = sqlx::query_as(&format!(
      "SELECT id, type, text, node, shared, internal_only, locked, \
       ARRAY(SELECT s.id FROM memory_subjects ms JOIN subjects s ON s.id = ms.subject_id \
         WHERE ms.memory_id = memories.id AND s.type IN ('person', 'room') ORDER BY s.id) AS whom, \
       ARRAY(SELECT p.text FROM node_phrasings p WHERE p.node_id = memories.id AND p.text <> memories.text \
         ORDER BY p.text) AS phrasings \
       FROM memories WHERE {COMPARABLE} ORDER BY id"
    ))
    .bind(brain_id)
    .fetch_all(&self.pool)
    .await?;
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    let mut units: HashMap<i64, Vec<Vec<f32>>> =
      self.units_of(&ids).into_iter().map(|(id, unit)| (id, vec![unit])).collect();
    let phrasings: Vec<(i64, Vec<f32>)> = sqlx::query_as(
      "SELECT node_id, vector FROM node_phrasings WHERE node_id = ANY($1) AND model = $2 AND vector IS NOT NULL",
    )
    .bind(&ids)
    .bind(&model)
    .fetch_all(&self.pool)
    .await?;
    for (node, vector) in phrasings {
      if let Some(unit) = unit(&vector) {
        units.entry(node).or_default().push(unit);
      }
    }
    let lacking: Option<i64> = sqlx::query_scalar(
      "SELECT MIN(m.id) FROM memories m WHERE m.id = ANY($1) AND NOT m.node \
       AND NOT EXISTS (SELECT 1 FROM memory_vectors v WHERE v.memory_id = m.id AND v.model = $2) \
       AND NOT EXISTS (SELECT 1 FROM memory_vector_rejections r WHERE r.memory_id = m.id AND r.model = $2)",
    )
    .bind(&ids)
    .bind(&model)
    .fetch_one(&self.pool)
    .await?;
    let reach = ids.last().copied().unwrap_or(0).min(lacking.map_or(i64::MAX, |id| id - 1)).max(through);
    let judged: BTreeSet<(i64, i64)> = sqlx::query_as(
      "SELECT first_id, second_id FROM pair_verdicts WHERE second_id = ANY($1) OR first_id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(&self.pool)
    .await?
    .into_iter()
    .collect();
    let (row_at, node_at) = (self.rules.duplicate_similarity, self.rules.node_merge_similarity);
    // Every new row against every older one is far past what an async thread is held for.
    let found = tokio::task::spawn_blocking(move || {
      let mut found = Vec::new();
      let new_from = rows.partition_point(|row| row.id <= through);
      for at in new_from..rows.len() {
        let second = &rows[at];
        let Some(mine) = units.get(&second.id) else {
          continue;
        };
        let least = if second.node { node_at } else { row_at };
        for first in &rows[..at] {
          if first.node != second.node || first.node && first.kind != second.kind {
            continue;
          }
          let close = units.get(&first.id).is_some_and(|theirs| {
            theirs.iter().any(|a| mine.iter().any(|b| f64::from(dot(a, b)) >= least))
          });
          if close && !judged.contains(&(first.id, second.id)) {
            found.push(Close {
              first: first.movable(),
              second: second.movable(),
              shown: (first.shown(), second.shown()),
              mergeable: first.one_with(second),
            });
          }
        }
      }
      found
    })
    .await
    .map_err(|why| Fault::Failed(why.to_string()))?;
    Ok((found, reach))
  }

  /// Every new row up to here has been compared and its pairs settled.
  pub(crate) async fn compared_through(&self, run: &Run, id: i64) -> Held<()> {
    sqlx::query("UPDATE tendings SET compared_through = $2 WHERE id = $1")
      .bind(run.id)
      .bind(id)
      .execute(&self.pool)
      .await?;
    Ok(())
  }

  pub(crate) async fn judge_pair(&self, first: i64, second: i64, verdict: &str) -> Held<()> {
    sqlx::query(
      "INSERT INTO pair_verdicts (first_id, second_id, verdict) VALUES ($1, $2, $3) \
       ON CONFLICT (first_id, second_id) DO UPDATE SET verdict = $3",
    )
    .bind(first.min(second))
    .bind(first.max(second))
    .bind(verdict)
    .execute(&self.pool)
    .await?;
    Ok(())
  }

  /// The asks the run checks, newest first: of those not yet checked, the newest of each words and subjects, at
  /// most `check_asks`; the rest are passed by.
  pub(crate) async fn asks_to_check(&self, brain_id: i64, run: &Run) -> Held<Vec<i64>> {
    let ids: Vec<i64> = sqlx::query_scalar(
      "SELECT MAX(id) AS newest FROM asks WHERE brain_id = $1 AND checked_at IS NULL AND id <= $2 \
       GROUP BY words, subject_ids ORDER BY newest DESC LIMIT $3",
    )
    .bind(brain_id)
    .bind(run.through_ask)
    .bind(self.rules.check_asks)
    .fetch_all(&self.pool)
    .await?;
    sqlx::query(
      "UPDATE asks SET checked_at = $4 WHERE brain_id = $1 AND checked_at IS NULL AND id <= $2 \
       AND (words, subject_ids) NOT IN (SELECT words, subject_ids FROM asks WHERE id = ANY($3))",
    )
    .bind(brain_id)
    .bind(run.through_ask)
    .bind(&ids)
    .bind(now())
    .execute(&self.pool)
    .await?;
    Ok(ids)
  }

  /// The ask and those of the same words and subjects marked checked.
  pub(crate) async fn checked(&self, ask_id: i64) -> Held<()> {
    sqlx::query(
      "UPDATE asks SET checked_at = $2 FROM asks AS one WHERE one.id = $1 AND asks.brain_id = one.brain_id \
       AND asks.words = one.words AND asks.subject_ids = one.subject_ids AND asks.id <= one.id \
       AND asks.checked_at IS NULL",
    )
    .bind(ask_id)
    .bind(now())
    .execute(&self.pool)
    .await?;
    Ok(())
  }

  /// One past ask checked: the rows it could need are gathered apart from any ranking and read twice, a last
  /// reading picks among what both need, the picks are kept as verified and needed, what was handed and neither
  /// needs as passed over, and the ask is asked again to see whether what it was not handed is now within reach.
  /// Why not, where any part failed.
  pub(crate) async fn check_ask(&self, brain_id: i64, ask_id: i64) -> Result<Checked, String> {
    let failed = |why: Fault| why.to_string();
    let ask: PastAsk =
      sqlx::query_as("SELECT words, moment, subject_ids, only_part, handed FROM asks WHERE id = $1")
        .bind(ask_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|why| why.to_string())?;
    let replay = self.replayed(&ask).await.map_err(failed)?;

    // Every row the words or nodes match, at most `check_nearest` places for the others a recall would score, so
    // a busy room is not read whole, and the nearest under each way of embedding the words.
    let mut rules = self.rules.clone();
    rules.recall_nearest = rules.check_nearest;
    rules.score_candidates = rules.check_nearest;
    let (wide, mut apart) = self.reached_by(brain_id, rules, &replay, true).await?;
    let mut pool: BTreeSet<i64> = wide.into_iter().collect();
    pool.extend(self.nearest_by_each(brain_id, &ask.words).await?);
    let handed: Vec<i64> = self.lineages_live(brain_id, &ask.handed).await?;
    pool.extend(handed);
    pool.retain(|id| !apart.remove(id));

    let pool: Vec<i64> = pool.into_iter().collect();
    let rows: Vec<(i64, i64, String, i64, String)> = sqlx::query_as(
      "SELECT id, lineage_id, type, created_at, text FROM memories WHERE brain_id = $1 \
       AND id = ANY($2) AND status = 'active' AND NOT node AND type NOT IN ('persona', 'episode') ORDER BY id",
    )
    .bind(brain_id)
    .bind(&pool)
    .fetch_all(&self.pool)
    .await
    .map_err(|why| why.to_string())?;
    let candidates: Vec<Candidate> = rows
      .into_iter()
      .map(|(_, lineage, kind, created_at, text)| Candidate {
        lineage,
        kind,
        created_at,
        text,
      })
      .collect();
    let judged = self.judge(brain_id, &ask, &replay, candidates).await?;

    let passed: Vec<i64> = ask.handed.iter().copied().filter(|one| judged.unneeded.contains(one)).collect();
    let dropped: Vec<i64> = judged.examined.difference(&judged.needed).copied().collect();
    let needed: Vec<i64> = judged.needed.into_iter().collect();
    let vectors: Option<Vec<f32>> = sqlx::query_scalar(
      "UPDATE asks SET verified = $2, \
       needed = ARRAY(SELECT n FROM UNNEST(needed || $2) AS n WHERE n <> ALL($3) GROUP BY n ORDER BY n), \
       passed = ARRAY(SELECT n FROM UNNEST(passed || $4) AS n WHERE n <> ALL($2) GROUP BY n ORDER BY n) \
       WHERE id = $1 RETURNING CASE WHEN model = $5 THEN vectors END",
    )
    .bind(ask_id)
    .bind(&needed)
    .bind(&dropped)
    .bind(&passed)
    .bind(self.vectors.model())
    .fetch_one(&self.pool)
    .await
    .map_err(|why| why.to_string())?;
    let vectors = match vectors {
      Some(vectors) => vectors,
      None => {
        let vectors = self.piece_vectors(&ask.words).await.concat();
        if vectors.is_empty() {
          return Err("the words of an ask were not embedded".to_owned());
        }
        sqlx::query("UPDATE asks SET model = $2, vectors = $3 WHERE id = $1")
          .bind(ask_id)
          .bind(self.vectors.model())
          .bind(&vectors)
          .execute(&self.pool)
          .await
          .map_err(|why| why.to_string())?;
        vectors
      }
    };
    if !needed.is_empty() {
      self.experience.keep_checked(brain_id, ask_id, vectors.clone(), self.rules.checks_kept);
    }
    self.experience.keep(brain_id, ask_id, vectors, self.rules.asks_kept);

    let missing: Vec<i64> = needed.iter().copied().filter(|one| !ask.handed.contains(one)).collect();
    let mut checked = Checked {
      needed: needed.len() as i64,
      ..Checked::default()
    };
    if missing.is_empty() {
      return Ok(checked);
    }
    let (top, _) = self.reached_by(brain_id, self.rules.clone(), &replay, false).await?;
    let top: BTreeSet<i64> = sqlx::query_scalar("SELECT lineage_id FROM memories WHERE id = ANY($1)")
      .bind(top)
      .fetch_all(&self.pool)
      .await
      .map_err(|why| why.to_string())?
      .into_iter()
      .collect();
    let unreached: Vec<i64> = missing.iter().copied().filter(|one| !top.contains(one)).collect();
    if !unreached.is_empty() {
      eprintln!("bmo-brain: ask {ask_id} does not reach the lineages {unreached:?}");
    }
    checked.unreached = unreached.len() as i64;
    checked.mended = missing.len() as i64 - checked.unreached;
    Ok(checked)
  }

  /// The ask as a recall is asked it again, writing nothing.
  async fn replayed(&self, ask: &PastAsk) -> Held<RecallAsk> {
    let subjects: Vec<(String, String)> =
      sqlx::query_as("SELECT type, key FROM subjects WHERE id = ANY($1) ORDER BY array_position($1, id)")
        .bind(&ask.subject_ids)
        .fetch_all(&self.pool)
        .await?;
    let mut replay = RecallAsk {
      words: ask.words.clone(),
      record: Some(false),
      explain: Some(true),
      moment: Some(if ask.moment == "message" { Moment::Message } else { Moment::Step }),
      only: match ask.only_part.as_deref() {
        Some("instructions") => Some(Only::Instructions),
        Some("memories") => Some(Only::Memories),
        _ => None,
      },
      ..RecallAsk::default()
    };
    for (kind, key) in subjects {
      let subject = SubjectKey { kind, key };
      match subject.kind.as_str() {
        "room" if replay.room.is_none() => replay.room = Some(subject),
        "person" => replay.speakers.push(subject),
        _ => replay.subjects.push(subject),
      }
    }
    Ok(replay)
  }

  /// The searched rows a recall by these rules reaches for this ask, and the rows it hands whatever their score.
  /// `gathering` reads every row the words or nodes match, under no floor, and asks no reranker; otherwise the
  /// rows are those a reading would judge while another ask waits.
  async fn reached_by(
    &self,
    brain_id: i64,
    mut rules: super::Rules,
    ask: &RecallAsk,
    gathering: bool,
  ) -> Result<(Vec<i64>, BTreeSet<i64>), String> {
    // A check reads all a recall would reach, however long that takes.
    rules.recall_ms = 60_000;
    if gathering {
      rules.recall_floor = f64::MIN;
      rules.recall_rows = i64::MAX;
    }
    let mut store = self.clone();
    store.rules = rules;
    store.readings = Arc::default();
    store.gathering = gathering;
    store.measuring = !gathering;
    if gathering {
      store.reranker = Arc::new(super::rerank::Reranker::new(None));
    }
    let ask = RecallAsk {
      budget_tokens: Some(i64::MAX / 4),
      ..ask.clone()
    };
    let recall = store.recall(brain_id, &ask).await.map_err(|why| why.to_string())?;
    let (searched, apart): (Vec<_>, Vec<_>) = recall
      .chosen
      .iter()
      .partition(|choice| choice.part == RecallPart::Searched && !choice.must);
    // A recall whose words had no vector went by another road, and says nothing of what this one reaches.
    if !searched.is_empty() && searched.iter().all(|choice| choice.vector_similarity.is_none()) {
      return Err("the words of an ask were not embedded".to_owned());
    }
    Ok((
      searched.into_iter().map(|choice| choice.memory_id).collect(),
      apart.into_iter().map(|choice| choice.memory_id).collect(),
    ))
  }

  /// The rows nearest the words, as many as a check reads, under each way of embedding them.
  async fn nearest_by_each(&self, brain_id: i64, words: &str) -> Result<Vec<i64>, String> {
    let Some(config) = &self.vectors.config else {
      return Ok(Vec::new());
    };
    let most = config.max_tokens as f64;
    let asked = [
      query_text(words, &config.query_instruction, most),
      query_text(words, &config.recall_instruction, most),
      query_text(words, "", most),
    ];
    let vectors = self.embed_texts(&asked).await?;
    let kept = usize::try_from(self.rules.check_nearest).unwrap_or(0);
    let mut conn = self.connection().await.map_err(|why| why.to_string())?;
    let mut ids = Vec::new();
    for unit in vectors.iter().filter_map(|vector| unit(vector)) {
      let near = self
        .nearest_live(&mut conn, brain_id, &[unit], kept)
        .await
        .map_err(|why| why.to_string())?;
      ids.extend(near.into_iter().take(kept).map(|(id, _)| id));
    }
    Ok(ids)
  }

  /// The live rows of these lineages.
  async fn lineages_live(&self, brain_id: i64, lineages: &[i64]) -> Result<Vec<i64>, String> {
    sqlx::query_scalar(
      "SELECT id FROM memories WHERE brain_id = $1 AND lineage_id = ANY($2) AND status = 'active'",
    )
    .bind(brain_id)
    .bind(lineages)
    .fetch_all(&self.pool)
    .await
    .map_err(|why| why.to_string())
  }

  /// The rows read twice in different companies, and what both readings need read once more, all together.
  async fn judge(
    &self,
    brain_id: i64,
    ask: &PastAsk,
    replay: &RecallAsk,
    candidates: Vec<Candidate>,
  ) -> Result<Judgement, String> {
    let config = self.classifier().ok_or("no classifier is named")?;
    let model = Model::new(config.clone(), PATIENCE)?;
    let mut people = Vec::new();
    for speaker in &replay.speakers {
      let mut conn = self.connection().await.map_err(|why| why.to_string())?;
      people.extend(
        super::subjects::subject_id(&mut conn, brain_id, speaker)
          .await
          .map_err(|why| why.to_string())?,
      );
    }
    let question = Question {
      brain_id,
      words: ask.words.clone(),
      moment: replay.moment.unwrap_or(Moment::Step),
      people,
      room: None,
      repository: replay
        .subjects
        .iter()
        .find(|subject| subject.kind == "repository")
        .map(|subject| subject.key.clone()),
      candidates,
    };
    let (name, speaker) = self.names(&question).await.map_err(|why| why.to_string())?;
    let head = head(&question, &name, speaker.as_deref());
    let size = usize::try_from(self.rules.read_batch).unwrap_or(1).max(1);
    let most_chars = usize::try_from(self.rules.read_chars).unwrap_or(0);
    let count = question.candidates.len().div_ceil(size);
    // The first reading spreads the order over its questions, the second takes it in runs from the far end.
    let spread = (0..count).map(|first| question.candidates.iter().skip(first).step_by(count).collect());
    let reversed: Vec<&Candidate> = question.candidates.iter().rev().collect();
    let runs = reversed.chunks(size).map(<[_]>::to_vec);
    let readings: [Vec<Vec<&Candidate>>; 2] = [spread.collect(), runs.collect()];

    let mut said: BTreeMap<i64, u8> = BTreeMap::new();
    for reading in readings {
      let mut asks = Vec::new();
      for rows in reading {
        let words = prompt(&head, &name, &rows, most_chars);
        let model = &model;
        asks.push(async move {
          model.ask::<Picked>(None, &words, ANSWER_TOKENS).await.map(|picked| (rows, picked))
        });
      }
      let mut answered = futures_util::stream::iter(asks).buffer_unordered(config.concurrency.max(1));
      while let Some(answer) = answered.next().await {
        let (rows, picked) = answer?;
        // The rows of a question are numbered from one.
        let named = numbers(&picked.needed, rows.len() + 1).filter(|named| !named.contains(&0));
        let named = named.ok_or("an answer named no row it was asked of")?;
        for (row, number) in rows.iter().zip(1..) {
          *said.entry(row.lineage).or_default() += u8::from(named.contains(&number));
        }
      }
    }
    let of = |times: u8| -> BTreeSet<i64> {
      said.iter().filter(|(_, said)| **said == times).map(|(lineage, _)| *lineage).collect()
    };
    let twice = of(2);
    let both: Vec<&Candidate> =
      question.candidates.iter().filter(|row| twice.contains(&row.lineage)).collect();
    Ok(Judgement {
      needed: self.last_reading(&model, &head, both).await?,
      unneeded: of(0),
      examined: said.into_keys().collect(),
    })
  }

  /// The rows the last reading picks, at most as many as one answer hands over: all of them put into one
  /// question, asked twice, the second time in reverse order, and a row picked where both answers name it.
  async fn last_reading(
    &self,
    model: &Model,
    head: &str,
    rows: Vec<&Candidate>,
  ) -> Result<BTreeSet<i64>, String> {
    let rules = &self.rules;
    let most = rules.recall_rows.min(rules.read_rows_quiet).min(rules.read_rows_busy);
    let most = usize::try_from(most).unwrap_or(0);
    if rows.is_empty() || most == 0 {
      return Ok(BTreeSet::new());
    }
    let most_chars = usize::try_from(rules.read_chars).unwrap_or(0);
    let ceiling = ANSWER_TOKENS + TOKENS_A_ROW * rows.len() as i64;
    let picks = async |rows: &[&Candidate]| {
      let words = format!(
        "{head}\nFor each the question is: do the words above themselves show the exact situation the memory is \
         about, so that knowing it changes this very step? A memory about the same tool or topic in general, about \
         an earlier or later step, or about a trouble the words do not show, does not count. Name those that \
         count, the most useful first, at most {most}; often none does.\n{}\n{ANSWER_FORM}",
        listed(rows, most_chars)
      );
      let picked = model.ask::<Picked>(None, &words, ceiling).await?;
      // The rows of a question are numbered from one, and the answer's order says which count.
      let named = picked.needed.iter().map(|one| {
        let at = number(one, rows.len() + 1)?.checked_sub(1)?;
        Some(rows[at].lineage)
      });
      let named: Option<Vec<i64>> = named.collect();
      let mut named = named.ok_or("an answer named no row it was asked of")?;
      let mut seen = BTreeSet::new();
      named.retain(|lineage| seen.insert(*lineage));
      named.truncate(most);
      Ok::<_, String>(named.into_iter().collect::<BTreeSet<i64>>())
    };
    let reversed: Vec<&Candidate> = rows.iter().rev().copied().collect();
    let (first, second) = futures_util::future::try_join(picks(&rows), picks(&reversed)).await?;
    Ok(first.intersection(&second).copied().collect())
  }
}
