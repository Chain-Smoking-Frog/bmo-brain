//! The write judgement's material and its mechanics (docs/design.md, 「Writing」 and 「Consolidation」): the
//! live memories like a candidate, a learning applied whole, the unconsolidated episodes and their marks.

use bmo_brain_client::{
  Brain, Learned, Learning, Memory, MemoryMove, MemoryStatus, MemoryVersion, NewMemory, NodeRef, NodeWant,
  Probed, Relation, Similar, SimilarAsk, Source, SubjectKey,
};
use std::collections::BTreeSet;

use sqlx::PgConnection;

use super::brains::{brain_of, given};
use super::conflicts::reopen_as;
use super::cues::{Cues, cue_order};
use super::filter::HELD_AT;
use super::misses::Asked;
use super::nodes::{Embedded, Link, MATTER, Resolved, SITUATION, categories, hold_brain, standing_node};
use super::orgs::{PROPOSAL, heads_only, judged_by_keys, proposes};
use super::shared;
use super::sheets::written_type;
use super::subjects::subject_id;
use super::uses::mark;
use super::vectors::{Asking, fuse};
use super::versions::{MEMORY_COLUMNS, MemoryRow};
use super::words::{index_words, row_stems, stems, widened};
use super::{Fault, Held, Store, UNCOMPARED, limit_within, now};

/// How many likes the judgement reads where the ask names no limit, and at most.
const SIMILAR: i64 = 10;
const SIMILAR_MOST: i64 = 50;

/// The most rows a candidate's words read before scoring.
const ALIKE_MOST: i64 = 500;

/// The ids of the subjects these keys name, where they stand.
async fn standing_subjects(conn: &mut PgConnection, brain_id: i64, named: &[SubjectKey]) -> Held<Vec<i64>> {
  let mut ids = Vec::new();
  for subject in named {
    ids.extend(subject_id(conn, brain_id, subject).await?);
  }
  Ok(ids)
}

impl Store {
  /// The live memories most like a candidate: about one of its subjects or holding one of its stems, ordered by
  /// the relevance recall reckons with the candidate's stems and subjects as the cues, at most the limit.
  pub async fn similar(&self, brain_id: i64, ask: &SimilarAsk) -> Held<Similar> {
    let (memories, nodes) = self.similar_in(brain_id, ask, None).await?;
    Ok(Similar { memories, nodes })
  }

  /// The likes among the rows this brain shares in `room`, the ask counted nowhere.
  pub async fn shared_similar(
    &self,
    brain_id: i64,
    ask: &SimilarAsk,
    room: Option<&str>,
  ) -> Held<Vec<Memory>> {
    if ask.as_of.is_some() {
      return Err(Fault::BadRequest("A shared reading takes no asOf.".to_owned()));
    }
    let (mut memories, _) = self.similar_in(brain_id, ask, Some(room.unwrap_or(""))).await?;
    // A node's words may come from a row that is not shared.
    memories.iter_mut().for_each(|memory| memory.nodes.clear());
    Ok(memories)
  }

  /// The likes of a candidate, held to the sharing condition in the room given where one is.
  async fn similar_in(
    &self,
    brain_id: i64,
    ask: &SimilarAsk,
    sharing: Option<&str>,
  ) -> Held<(Vec<Memory>, Vec<NodeRef>)> {
    let limit = limit_within(ask.limit, SIMILAR, SIMILAR_MOST)?;
    let asked = stems(&ask.text);
    // The candidate's text embedded before anything of the brain is held; a reading as of a past moment is by
    // words alone, the vectors being the live rows'.
    let query = if ask.as_of.is_none() {
      self.query_vector(&ask.text, Asking::Search).await
    } else {
      None
    };
    let mut conn = self.begin().await?;
    brain_of(&mut conn, brain_id).await?;
    let mut subject_ids = standing_subjects(&mut conn, brain_id, &ask.subjects).await?;
    subject_ids.sort_unstable();
    subject_ids.dedup();
    if asked.is_empty() && subject_ids.is_empty() && query.is_none() {
      if sharing.is_none() {
        self.count_ask(&mut conn, brain_id, Asked::Similar, &ask.text, false).await?;
      }
      self.commit(conn).await?;
      return Ok((vec![], vec![]));
    }
    index_words(&mut conn, brain_id).await?;
    // The live rows, or those that held at the moment asked for.
    let held = match ask.as_of {
      Some(at) => HELD_AT.replace("$AT", &at.to_string()),
      None => "status = 'active'".to_owned(),
    };
    let scored = self.alike_by_words(&mut conn, brain_id, &held, sharing, &subject_ids, &asked).await?;
    let mut word_list: Vec<(i64, f64)> =
      scored.iter().map(|(relevance, memory)| (memory.id, *relevance)).collect();
    let mut rows_by_id: std::collections::HashMap<i64, Memory> =
      scored.into_iter().map(|(_, memory)| (memory.id, memory)).collect();

    // The live rows nearest the candidate's text in meaning, fused with the word list by Reciprocal Rank Fusion.
    let mut vector_list: Vec<(i64, f64)> = Vec::new();
    if let Some(query) = &query {
      let kept = usize::try_from(self.rules.vector_candidates.max(0)).unwrap_or(0);
      let near = self.nearest_live(&mut conn, brain_id, std::slice::from_ref(&query.unit), kept).await?;
      let ids: Vec<i64> = near.iter().map(|(id, _)| *id).collect();
      let held_to = sharing.map(|_| format!(" AND {}", shared::condition("$4"))).unwrap_or_default();
      let sql = format!(
        "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND id = ANY($2) AND status = 'active' \
         AND NOT node AND NOT (type = ANY($3)){held_to}"
      );
      let mut read = sqlx::query_as(&sql)
        .bind(brain_id)
        .bind(&ids)
        .bind(UNCOMPARED.map(str::to_owned).to_vec());
      if let Some(room) = sharing {
        read = read.bind(room);
      }
      let rows: Vec<MemoryRow> = read.fetch_all(&mut *conn).await?;
      let found = self.members(&mut conn, rows).await?;
      let mut found: std::collections::HashMap<i64, Memory> =
        found.into_iter().map(|memory| (memory.id, memory)).collect();
      for (id, cosine) in near {
        if vector_list.len() >= kept {
          break;
        }
        if let Some(memory) = found.remove(&id) {
          vector_list.push((id, cosine));
          rows_by_id.entry(id).or_insert(memory);
        }
      }
    }
    // Where neither words nor meaning found a row, the stems are widened to the brain's stems that share their
    // beginning, and the words are asked once more (「Recall」).
    if rows_by_id.is_empty() {
      let wider = widened(&mut conn, brain_id, &asked).await?;
      if !wider.is_empty() {
        let cue_stems: BTreeSet<String> = asked.iter().cloned().chain(wider).collect();
        let scored = self
          .alike_by_words(&mut conn, brain_id, &held, sharing, &subject_ids, &cue_stems)
          .await?;
        word_list = scored.iter().map(|(relevance, memory)| (memory.id, *relevance)).collect();
        rows_by_id = scored.into_iter().map(|(_, memory)| (memory.id, memory)).collect();
      }
    }
    let fused = fuse(&[&word_list, &vector_list], self.rules.rrf_k);
    let mut ranked: Vec<(f64, Memory)> = rows_by_id
      .into_values()
      .map(|memory| (fused.get(&memory.id).copied().unwrap_or(0.0), memory))
      .collect();
    ranked
      .sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(b.1.id.cmp(&a.1.id)));
    let found: Vec<Memory> = ranked.into_iter().take(limit as usize).map(|(_, memory)| memory).collect();
    if sharing.is_none() {
      self
        .count_ask(&mut conn, brain_id, Asked::Similar, &ask.text, !found.is_empty())
        .await?;
    }
    let nodes = if sharing.is_none() && ask.as_of.is_none() {
      let vector = query.as_ref().map(|query| query.unit.as_slice());
      self.offered_nodes(&mut conn, brain_id, &ask.text, vector).await?
    } else {
      vec![]
    };
    self.commit(conn).await?;
    Ok((found, nodes))
  }

  /// The rows a candidate's stems and subjects reach among those the reading holds, with the relevance recall
  /// reckons with them as the cues, highest first: read in the cues' order up to the cap, never by age.
  async fn alike_by_words(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
    held: &str,
    sharing: Option<&str>,
    subject_ids: &[i64],
    asked: &BTreeSet<String>,
  ) -> Held<Vec<(f64, Memory)>> {
    let cues = Cues::read(conn, brain_id, subject_ids, asked).await?;
    let (cue_stems, stem_weights) = cues.stem_weights();
    let (cue_subjects, subject_weights) = cues.subject_weights();
    let held_to = sharing.map(|_| format!(" AND {}", shared::condition("$7"))).unwrap_or_default();
    let sql = format!(
      "SELECT {MEMORY_COLUMNS} FROM memories WHERE brain_id = $1 AND {held} AND NOT node AND NOT (type = ANY($2)) \
       AND (words && $3 OR id IN (SELECT memory_id FROM memory_subjects WHERE subject_id = ANY($4))){held_to} \
       ORDER BY {} LIMIT {ALIKE_MOST}",
      cue_order(3, 5, 4, 6)
    );
    let mut read = sqlx::query_as(&sql)
      .bind(brain_id)
      .bind(UNCOMPARED.map(str::to_owned).to_vec())
      .bind(&cue_stems)
      .bind(&cue_subjects)
      .bind(&stem_weights)
      .bind(&subject_weights);
    if let Some(room) = sharing {
      read = read.bind(room);
    }
    let rows: Vec<MemoryRow> = read.fetch_all(&mut *conn).await?;
    let members = self.members(conn, rows).await?;
    let mut scored: Vec<(f64, Memory)> = members
      .into_iter()
      .filter_map(|memory| {
        let mine = row_stems(&memory.text, memory.recall_condition.as_deref());
        let subjects: Vec<i64> = memory.subjects.iter().map(|subject| subject.id).collect();
        cues
          .reaches(&subjects, &mine)
          .then(|| (cues.relevance(&self.rules, &subjects, &mine), memory))
      })
      .collect();
    scored
      .sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(b.1.id.cmp(&a.1.id)));
    Ok(scored)
  }

  /// A learning applied whole: the memories it confirms confirmed; the one it strengthens given a new
  /// version; the ones it replaces closed, unless it is heard; and the row written as a fact or, heard, as a
  /// rumor. A member's learning in an org brain is a proposal: heard, written as a rumor whatever its type,
  /// and strengthening nothing. One transaction, so a judgement is never half applied. The row written is
  /// marked for the session named, and once it stands the orders beside one of the owner's are read and the
  /// probe is asked.
  pub async fn learn(&self, brain_id: i64, body: &Learning) -> Held<Learned> {
    given("actorName", &body.actor_name)?;
    written_type(&body.kind)?;
    let at = now();
    if let Some(phrase) = body.concepts.iter().find(|phrase| stems(phrase).is_empty()) {
      return Err(Fault::BadRequest(format!(
        "concepts names {phrase:?}, which holds no word to key it by."
      )));
    }
    // The words of the nodes it may make, embedded before anything of the brain is held.
    let concepts: Vec<NodeWant> = body
      .concepts
      .iter()
      .map(|phrase| NodeWant {
        text: Some(phrase.trim().to_owned()),
        ..Default::default()
      })
      .collect();
    let wanted: [(&str, Relation, Vec<&NodeWant>); 3] = [
      (SITUATION, Relation::Calls, body.situations.iter().collect()),
      (MATTER, Relation::Calls, body.matters.iter().chain(&concepts).collect()),
      (SITUATION, Relation::Ends, body.ends.iter().collect()),
    ];
    let words: std::collections::BTreeSet<String> = wanted
      .iter()
      .flat_map(|(.., wants)| wants.iter())
      .flat_map(|want| want.text.iter().chain(&want.phrasings))
      .cloned()
      .collect();
    let embedded = self.embed_words(words.into_iter().collect()).await;
    let mut tx = self.begin().await?;
    let brain = brain_of(&mut tx, brain_id).await?;
    // Held before anything is locked or published, the order every writer of a node, a standing row or a schedule
    // takes its locks in.
    let makes_nodes = wanted.iter().any(|(.., wants)| !wants.is_empty());
    if makes_nodes || body.strengthens.is_some() || !body.replaces.is_empty() || body.schedule.is_some() {
      hold_brain(&mut tx, brain_id).await?;
    }
    let standing = judged_by_keys(&mut tx, brain_id, body.standing, &body.subjects, body.shared).await?;
    let proposal = proposes(&brain, standing);
    if body.strengthens.is_some() {
      heads_only(&brain, standing, "learning that strengthens a memory")?;
    }
    let heard = proposal || body.source.is_heard();
    let mut learned = Learned {
      confirmed_count: 0,
      invalidated_ids: vec![],
      written: None,
      versioned: false,
      probe: None,
      related_orders: vec![],
    };
    let mut confirms = body.confirms.clone();
    confirms.sort_unstable();
    confirms.dedup();
    if !confirms.is_empty() {
      learned.confirmed_count = self.confirm_in(&mut tx, brain_id, &confirms, at).await?;
    }
    let text = body.text.trim();
    let only_confirms =
      text.is_empty() || (!confirms.is_empty() && body.strengthens.is_none() && body.replaces.is_empty());
    if only_confirms {
      if body.schedule.is_some() {
        return Err(Fault::BadRequest(
          "A learning that only confirms writes no schedule; strengthen the memory, or change its schedule."
            .to_owned(),
        ));
      }
      self.commit(tx).await?;
      return Ok(learned);
    }
    let mut subjects = body.subjects.clone();
    for ground in &body.grounds {
      let is_episode: Option<i64> =
        sqlx::query_scalar("SELECT id FROM memories WHERE brain_id = $1 AND id = $2 AND type = 'episode'")
          .bind(brain_id)
          .bind(ground)
          .fetch_optional(&mut *tx)
          .await?;
      if is_episode.is_none() {
        return Err(Fault::BadRequest(format!(
          "grounds names {ground}, which is no episode of brain {brain_id}."
        )));
      }
      subjects.push(SubjectKey {
        kind: "episode".to_owned(),
        key: ground.to_string(),
      });
    }
    let links = self.wanted_links(&mut tx, &brain, &wanted, &embedded, &body.actor_name, at).await?;
    let kind = if proposal || (heard && body.kind == "fact") {
      PROPOSAL.to_owned()
    } else {
      body.kind.clone()
    };
    let mut labels = body.labels.clone();
    labels.insert(
      "source".to_owned(),
      serde_json::to_value(body.source)
        .and_then(serde_json::from_value)
        .unwrap_or_else(|_| "unknown".to_owned()),
    );

    // The owner's word over a held-back row would be a version held back with it, and followed by nobody.
    if body.source == Source::Owner
      && let Some(id) = body.strengthens
      && self.row_of(&mut tx, brain_id, id, true).await?.held_back()
    {
      return Err(Fault::Conflict(format!(
        "Memory {id} is held back; learn what the owner said anew, with {id} under replaces."
      )));
    }

    // A learning that began earlier than every live row it would close closes none: it is written behind the
    // one of them that began first (docs/design.md, 「Versions」).
    let began = body.valid_from.unwrap_or(at);
    let closing: Vec<i64> = match body.strengthens {
      Some(id) => vec![id],
      None if !heard => body.replaces.clone(),
      None => vec![],
    };
    let mut behind: Option<i64> = None;
    if !closing.is_empty() {
      let spans: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, valid_from FROM memories WHERE brain_id = $1 AND id = ANY($2) \
         AND status IN ('active', 'pending') ORDER BY valid_from, id",
      )
      .bind(brain_id)
      .bind(&closing)
      .fetch_all(&mut *tx)
      .await?;
      let all_live = spans.len() == closing.iter().collect::<std::collections::BTreeSet<_>>().len();
      if all_live && spans.iter().all(|(_, since)| began < *since) {
        behind = spans.first().map(|(id, _)| *id);
      }
    }

    // A heard learning closes nothing, yet naming a fixed row among what it replaces is refused all the same.
    if behind.is_none() {
      let fixed: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM memories WHERE brain_id = $1 AND id = ANY($2) AND fixed ORDER BY id LIMIT 1",
      )
      .bind(brain_id)
      .bind(&body.replaces)
      .fetch_optional(&mut *tx)
      .await?;
      if let Some(id) = fixed {
        super::held::fixed(&self.row_of(&mut tx, brain_id, id, false).await?, "learning")?;
      }
    }

    let memory = if let Some(id) = body.strengthens.filter(|_| behind.is_none()) {
      // The version keeps the row's subjects where the learning names none, and its ties to each kind of node
      // the learning names none of.
      let carried: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT s.id, s.type = 'concept' FROM memory_subjects ms JOIN subjects s ON s.id = ms.subject_id \
         WHERE ms.memory_id = $1 AND s.brain_id = $2",
      )
      .bind(id)
      .bind(brain_id)
      .fetch_all(&mut *tx)
      .await?;
      let kept = carried
        .into_iter()
        .filter(|(_, concept)| if *concept { body.concepts.is_empty() } else { subjects.is_empty() })
        .map(|(subject, _)| subject)
        .collect();
      let dropped =
        categories(&wanted.each_ref().map(|(kind, relation, wants)| (*kind, *relation, !wants.is_empty())));
      learned.versioned = true;
      self
        .version_in(
          &mut tx,
          brain_id,
          id,
          &MemoryVersion {
            text: Some(text.to_owned()),
            kind: Some(kind),
            layer_id: body.layer_id.map(Some),
            position: None,
            subject_ids: Some(kept),
            subjects: Some(subjects),
            importance: body.importance,
            valid_from: body.valid_from,
            recall_condition: body.recall_condition.clone().map(Some),
            release_condition: body.release_condition.clone().map(Some),
            schedule: body.schedule.clone().map(Some),
            actor_name: body.actor_name.clone(),
            labels: Some(labels),
            locked: body.locked,
            internal_only: body.internal_only,
            shared: body.shared,
            standing: body.standing,
          },
          at,
          body.fixed.unwrap_or(false),
          &links,
          &dropped,
        )
        .await?
    } else {
      if !heard && behind.is_none() {
        let mut replaces = body.replaces.clone();
        replaces.sort_unstable();
        replaces.dedup();
        for id in replaces {
          let moved = self
            .move_in(
              &mut tx,
              brain_id,
              id,
              &MemoryMove {
                status: MemoryStatus::Invalidated,
                at: Some(at),
                actor_name: body.actor_name.clone(),
                reason: None,
                text: None,
                standing: body.standing,
              },
            )
            .await?;
          if moved.status == MemoryStatus::Invalidated {
            learned.invalidated_ids.push(id);
          }
        }
      }
      self
        .write_in(
          &mut tx,
          brain_id,
          &NewMemory {
            key: body.key.clone(),
            kind,
            text: text.to_owned(),
            layer_id: body.layer_id,
            position: None,
            subject_ids: vec![],
            subjects,
            importance: body.importance,
            valid_from: body.valid_from,
            recall_condition: body.recall_condition.clone(),
            release_condition: body.release_condition.clone(),
            schedule: body.schedule.clone(),
            status: None,
            actor_name: body.actor_name.clone(),
            labels,
            locked: body.locked,
            internal_only: body.internal_only,
            shared: body.shared,
            standing: body.standing,
            fixed: body.fixed,
          },
          at,
          behind,
          // A learning writes the brain's own rows; only a declaration leaves a row held.
          None,
          &links,
        )
        .await?
    };
    reopen_as(&mut tx, &learned.invalidated_ids, memory.id).await?;
    if let Some(session) = &body.session_key {
      mark(&mut tx, brain_id, session, &[memory.id], at).await?;
    }
    let written = memory.id;
    self.commit(tx).await?;
    // The row stands from here on, so neither reading below fails the learning.
    let judged: Vec<i64> =
      confirms.iter().chain(&body.strengthens).chain(&body.replaces).copied().collect();
    learned.related_orders =
      self.related_orders(&memory, body.source, &judged).await.unwrap_or_else(|why| {
        eprintln!("bmo-brain: the orders beside memory {written} could not be read: {why}");
        vec![]
      });
    learned.written = Some(memory);
    if let Some(probe) = &body.probe {
      learned.probe = Some(self.probe(brain_id, probe, written).await.unwrap_or_else(|why| {
        eprintln!("bmo-brain: the probe of memory {written} failed: {why}");
        Probed {
          found: false,
          rank: None,
          error: Some(why.to_string()),
        }
      }));
    }
    Ok(learned)
  }

  /// The links a learning's nodes come to, each node found or made; refused whole, naming the near ones, where
  /// a node it would make is near one that stands.
  async fn wanted_links(
    &self,
    tx: &mut PgConnection,
    brain: &Brain,
    wanted: &[(&str, Relation, Vec<&NodeWant>)],
    embedded: &Embedded,
    actor: &str,
    at: i64,
  ) -> Held<Vec<Link>> {
    // Every want is held against the nodes that stood before this learning, so a refusal names no node it rolls
    // back.
    let mut found = Vec::new();
    let mut near: Vec<NodeRef> = Vec::new();
    for (kind, relation, wants) in wanted {
      for want in wants {
        match self.resolve(tx, brain.id, kind, want, embedded).await? {
          Resolved::Stands(node) => found.push((*kind, *relation, *want, Some(node))),
          Resolved::New => found.push((*kind, *relation, *want, None)),
          Resolved::Near(likes) => {
            for node in likes {
              if !near.iter().any(|seen| seen.id == node.id) {
                near.push(node);
              }
            }
          }
        }
      }
    }
    if !near.is_empty() {
      let listed: Vec<String> =
        near.iter().map(|node| format!("#{} {} {:?}", node.id, node.kind, node.text)).collect();
      return Err(Fault::SimilarNode(
        format!(
          "Nodes near the ones named stand already: {}. Name one by its id, or say `new` for another.",
          listed.join("; ")
        ),
        near,
      ));
    }
    let mut links = Vec::with_capacity(found.len());
    for (kind, relation, want, stands) in found {
      let node = match stands {
        Some(node) => node,
        None => {
          let text = want.text.as_deref().unwrap_or_default();
          let words: Vec<&str> =
            std::iter::once(text).chain(want.phrasings.iter().map(String::as_str)).collect();
          // One made for an earlier want of this learning serves a later one saying the same.
          match standing_node(tx, brain.id, kind, &words).await? {
            Some(node) => node,
            None => {
              self
                .create_node(tx, brain, kind, text, &want.phrasings, embedded, actor, None, at)
                .await?
            }
          }
        }
      };
      links.push(Link {
        node,
        relation,
        declared: None,
        moved: false,
      });
    }
    Ok(links)
  }

  /// Whether a consolidation is due, as a recall says it: the same sum and threshold, read alone, nothing
  /// recorded.
  pub async fn consolidation(
    &self,
    brain_id: i64,
    since: Option<i64>,
  ) -> Held<bmo_brain_client::ConsolidationState> {
    let mut conn = self.connection().await?;
    brain_of(&mut conn, brain_id).await?;
    let written_since = match since {
      None => None,
      Some(since) => Some(
        sqlx::query_scalar::<_, i64>(
          "SELECT COUNT(*) FROM memories WHERE brain_id = $1 AND NOT node AND created_at > $2",
        )
        .bind(brain_id)
        .bind(since)
        .fetch_one(&mut *conn)
        .await?,
      ),
    };
    let unconsolidated_importance = self.unconsolidated_importance(&mut conn, brain_id).await?;
    let unconsolidated_count: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM memories WHERE brain_id = $1 AND type = 'episode' AND status = 'active' \
       AND consolidated_at IS NULL",
    )
    .bind(brain_id)
    .fetch_one(&mut *conn)
    .await?;
    let threshold = self.rules.consolidation_threshold;
    Ok(bmo_brain_client::ConsolidationState {
      unconsolidated_importance,
      unconsolidated_count,
      threshold,
      consolidation_due: unconsolidated_importance >= threshold,
      written_since,
    })
  }

  /// The sum of the importance of a brain's unconsolidated episodes, read within a transaction.
  pub(crate) async fn unconsolidated_importance(
    &self,
    conn: &mut PgConnection,
    brain_id: i64,
  ) -> Held<i64> {
    let sum: Option<i64> = sqlx::query_scalar(
      "SELECT SUM(importance)::bigint FROM memories WHERE brain_id = $1 AND type = 'episode' AND status = 'active' \
       AND consolidated_at IS NULL",
    )
    .bind(brain_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(sum.unwrap_or(0))
  }

  /// Episodes marked consolidated; how many the ids reached.
  pub async fn consolidated(&self, brain_id: i64, episode_ids: &[i64]) -> Held<i64> {
    if episode_ids.is_empty() {
      return Err(Fault::BadRequest("episodeIds names no row.".to_owned()));
    }
    let mut tx = self.begin().await?;
    brain_of(&mut tx, brain_id).await?;
    let marked: Vec<i64> = sqlx::query_scalar(
      "UPDATE memories SET consolidated_at = $3 WHERE brain_id = $1 AND id = ANY($2) AND type = 'episode' \
       AND consolidated_at IS NULL RETURNING id",
    )
    .bind(brain_id)
    .bind(episode_ids)
    .bind(now())
    .fetch_all(&mut *tx)
    .await?;
    self.commit(tx).await?;
    Ok(marked.len() as i64)
  }
}
