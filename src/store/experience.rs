//! What past asks teach (docs/design.md, 「Recall」): the vectors of each brain's newest asks read, held in the
//! process, how like a turn the past asks were that needed a row or had no need of it, and the rows of a lineage
//! followed where rows are merged or a merge is taken back.

use std::collections::{BTreeMap, HashMap};
use std::sync::RwLock;

use sqlx::PgConnection;

use super::vectors::dot;
use super::{Held, Store};

/// The vectors of the newest asks of each brain, by the ask's id, every piece's after the last.
#[derive(Debug, Default)]
pub(super) struct Experience {
  brains: RwLock<HashMap<i64, BTreeMap<i64, Vec<f32>>>>,
}

impl Experience {
  /// Whether any past ask of the brain is held.
  pub(super) fn holds(&self, brain_id: i64) -> bool {
    self
      .brains
      .read()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
      .contains_key(&brain_id)
  }

  /// The ask held, the brain's oldest given up past `most`.
  pub(super) fn keep(&self, brain_id: i64, ask_id: i64, vectors: Vec<f32>, most: i64) {
    let most = usize::try_from(most).unwrap_or(0);
    let mut brains = self.brains.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    let asks = brains.entry(brain_id).or_default();
    asks.insert(ask_id, vectors);
    while asks.len() > most {
      asks.pop_first();
    }
    if asks.is_empty() {
      brains.remove(&brain_id);
    }
  }

  /// The asks of the brain more like these pieces than `floor`, each with the greatest cosine of a piece of one
  /// with a piece of the other.
  fn like(&self, brain_id: i64, pieces: &[Vec<f32>], floor: f64) -> (Vec<i64>, Vec<f64>) {
    let width = pieces.first().map_or(0, Vec::len);
    let brains = self.brains.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(asks) = brains.get(&brain_id).filter(|_| width > 0) else {
      return Default::default();
    };
    asks
      .iter()
      .filter(|(_, mine)| mine.len() % width == 0)
      .filter_map(|(id, mine)| {
        let cosine = mine
          .chunks_exact(width)
          .flat_map(|past| pieces.iter().map(|piece| f64::from(dot(past, piece))))
          .reduce(f64::max)?;
        (cosine > floor).then_some((*id, cosine))
      })
      .unzip()
  }
}

/// How like a turn the most like past ask was that needed each lineage, and that had no need of it.
#[derive(Debug, Default)]
pub(super) struct Recollection {
  needed: HashMap<i64, f64>,
  passed: HashMap<i64, f64>,
}

impl Recollection {
  pub(super) fn needed(&self, lineage: i64) -> Option<f64> {
    self.needed.get(&lineage).copied()
  }

  pub(super) fn passed(&self, lineage: i64) -> Option<f64> {
    self.passed.get(&lineage).copied()
  }

  /// The lineages a past ask at least this like the turn needed.
  pub(super) fn needed_by_one_like(&self, floor: f64) -> HashMap<i64, f64> {
    self
      .needed
      .iter()
      .filter(|(_, cosine)| **cosine >= floor)
      .map(|(lineage, cosine)| (*lineage, *cosine))
      .collect()
  }
}

/// The lineages of `column` with each of those in `$2` given way to all of `$3`, each once, in order.
fn relined(column: &str) -> String {
  format!(
    "SELECT m FROM UNNEST({column}) WITH ORDINALITY AS a (n, place) CROSS JOIN LATERAL \
     UNNEST(CASE WHEN n = ANY($2) THEN $3::bigint[] ELSE ARRAY[n] END) AS b (m) GROUP BY m ORDER BY MIN(place)"
  )
}

impl Store {
  /// The newest asks of each brain that hold a judgement and vectors of the current model, read into the
  /// process.
  pub(super) async fn load_experience(&self) -> Held<()> {
    let Some(model) = self.vectors.model() else {
      return Ok(());
    };
    let asks: Vec<(i64, i64, Vec<f32>)> = sqlx::query_as(
      "SELECT brain_id, id, vectors FROM (SELECT brain_id, id, vectors, \
       ROW_NUMBER() OVER (PARTITION BY brain_id ORDER BY id DESC) AS place FROM asks \
       WHERE model = $1 AND vectors IS NOT NULL AND (needed <> '{}' OR passed <> '{}')) AS newest \
       WHERE place <= $2",
    )
    .bind(model)
    .bind(self.rules.asks_kept)
    .fetch_all(&self.pool)
    .await?;
    for (brain_id, id, vectors) in asks {
      self.experience.keep(brain_id, id, vectors, self.rules.asks_kept);
    }
    Ok(())
  }

  /// What the past asks like a turn of these pieces needed and had no need of.
  pub(super) async fn recollect(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    pieces: &[Vec<f32>],
  ) -> Held<Recollection> {
    let mut recollection = Recollection::default();
    let (ids, cosines) = self.experience.like(brain_id, pieces, self.rules.past_floor);
    if ids.is_empty() {
      return Ok(recollection);
    }
    let rows: Vec<(i64, bool, f64)> = sqlx::query_as(
      "SELECT judged.lineage, judged.needed, MAX(alike.cosine) FROM UNNEST($2::bigint[], $3::float8[]) \
       AS alike (id, cosine) JOIN asks ON asks.id = alike.id AND asks.brain_id = $1 CROSS JOIN LATERAL \
       (SELECT n, TRUE FROM UNNEST(asks.needed) AS n UNION ALL SELECT p, FALSE FROM UNNEST(asks.passed) AS p) \
       AS judged (lineage, needed) GROUP BY judged.lineage, judged.needed",
    )
    .bind(brain_id)
    .bind(ids)
    .bind(cosines)
    .fetch_all(conn)
    .await?;
    for (lineage, needed, cosine) in rows {
      let side = if needed { &mut recollection.needed } else { &mut recollection.passed };
      side.insert(lineage, cosine);
    }
    Ok(recollection)
  }

  /// The asks that name one of these rows held to this transaction, ahead of the rows themselves: a recall takes
  /// its asks before its rows.
  pub(super) async fn hold_asks(&self, conn: &mut PgConnection, brain_id: i64, ids: &[i64]) -> Held<()> {
    sqlx::query(
      "SELECT asks.id FROM asks, (SELECT ARRAY_AGG(lineage_id) AS lineages FROM memories WHERE id = ANY($2)) \
       AS named WHERE brain_id = $1 AND (needed && lineages OR passed && lineages OR handed && lineages \
       OR waiting && lineages OR verified && lineages) ORDER BY asks.id FOR UPDATE OF asks",
    )
    .bind(brain_id)
    .bind(ids)
    .execute(conn)
    .await?;
    Ok(())
  }

  /// What the asks say of the lineages `from` said of the lineages `into`, a row needed by an ask not also
  /// passed over by it, and an ask still being read left so.
  pub(super) async fn follow_lineages(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    from: &[i64],
    into: &[i64],
  ) -> Held<()> {
    let (needed, passed) = (relined("needed"), relined("passed"));
    let (handed, waiting) = (relined("handed"), relined("waiting"));
    let verified = relined("verified");
    sqlx::query(&format!(
      "UPDATE asks SET needed = ARRAY({needed}), \
       passed = ARRAY(SELECT kept.m FROM ({passed}) AS kept WHERE kept.m NOT IN ({needed})), \
       handed = ARRAY({handed}), waiting = CASE WHEN waiting IS NULL THEN NULL ELSE ARRAY({waiting}) END, \
       verified = ARRAY({verified}) WHERE brain_id = $1 AND (needed && $2 OR passed && $2 OR handed && $2 \
       OR waiting && $2 OR verified && $2)"
    ))
    .bind(brain_id)
    .bind(from)
    .bind(into)
    .execute(conn)
    .await?;
    Ok(())
  }
}
