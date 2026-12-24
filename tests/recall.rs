//! Recall (docs/design.md, 「Recall」): a turn's words reach a row by their stems and never by a stop word, a
//! cue few rows share gives more than one many share, the situation's subjects and concepts reach rows the
//! words never name, a row under the activation threshold is left out unless it is owed to a named subject, the
//! order goes by activation, then importance, then the latest use, and Maximal Marginal Relevance puts a
//! near-double behind a row unlike the ones in.

use crate::support;
use crate::vectors::Gateway;

use bmo_brain::clock::pass;
use bmo_brain::store::now;
use bmo_brain::store::ranking::{Offered, diverse};
use bmo_brain::store::words::{overlap, stems};
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use bmo_brain_client::{
  BrainClient, BrainsQuery, Health, Hits, MemoryMove, MemoryStatus, NewMemory, NewNode, NodeLinking,
  Recall, RecallAsk, RecallPart, RecallState, Relation, Rules, SimilarAsk, SubjectKey,
};
use sqlx::PgPool;
use support::{Served, TOKEN, brain_of, later, subject};

fn memory(text: &str, importance: i64, subjects: &[SubjectKey]) -> NewMemory {
  NewMemory {
    kind: "note".to_owned(),
    text: text.to_owned(),
    subjects: subjects.to_vec(),
    importance: Some(importance),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  }
}

fn ask(speakers: &[SubjectKey], words: &str, budget: Option<i64>) -> RecallAsk {
  RecallAsk {
    room: None,
    speakers: speakers.to_vec(),
    words: words.to_owned(),
    subjects: vec![],
    concepts: vec![],
    session_key: None,
    session_opened_at: None,
    budget_tokens: budget,
    record: Some(false),
    step: None,
    only: None,
    explain: None,
    moment: None,
  }
}

fn searched(recall: &Recall) -> Vec<i64> {
  recall
    .chosen
    .iter()
    .filter(|c| c.part == RecallPart::Searched)
    .map(|c| c.memory_id)
    .collect()
}

#[test]
fn a_texts_stems_leave_the_stop_words_out_and_meet_by_their_jaccard_overlap() {
  let said = stems("The kiln fires at dawn, and the member's kilns are firing.");
  assert_eq!(said.into_iter().collect::<Vec<_>>(), ["dawn", "fire", "kiln", "member"]);
  assert!(stems("what is it that was there").is_empty());
  assert_eq!(overlap(&stems("orchard ladder barn"), &stems("orchard ladder loft")), 2.0 / 4.0);
  assert_eq!(overlap(&stems(""), &stems("the")), 0.0);
}

#[tokio::test]
async fn a_word_reaches_a_row_by_its_stem_and_a_stop_word_reaches_none() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let kiln = client.memory_add(brain, &memory("The kiln fires at dawn.", 5, &[])).await.unwrap();
  let well = client.memory_add(brain, &memory("The well is deep.", 5, &[])).await.unwrap();
  let stemmed = client.recall(brain, &ask(&[], "firing kilns", None)).await.unwrap();
  assert_eq!(searched(&stemmed), [kiln.id], "{:?}", stemmed.chosen);
  let stopped = client.recall(brain, &ask(&[], "what is it that was there", None)).await.unwrap();
  assert!(searched(&stopped).is_empty(), "{:?}", stopped.chosen);
  // The likes of a candidate are found by the same stems.
  let likes = client
    .similar(
      brain,
      &SimilarAsk {
        text: "Is the kiln firing yet?".to_owned(),
        subjects: vec![],
        limit: None,
        as_of: None,
      },
    )
    .await
    .unwrap()
    .memories;
  assert_eq!(likes.iter().map(|m| m.id).collect::<Vec<_>>(), [kiln.id]);
  let _ = well;
}

#[tokio::test]
async fn a_subject_few_rows_share_outranks_one_many_share() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let common = subject("person", "person:common");
  let rare = subject("person", "person:rare");
  for n in 0..4 {
    client
      .memory_add(brain, &memory(&format!("Common note {n}."), 5, std::slice::from_ref(&common)))
      .await
      .unwrap();
  }
  let alone = client
    .memory_add(brain, &memory("The only rare note.", 5, std::slice::from_ref(&rare)))
    .await
    .unwrap();
  let recall = client.recall(brain, &ask(&[common.clone(), rare.clone()], "", None)).await.unwrap();
  let chosen = searched(&recall);
  assert_eq!(chosen.first(), Some(&alone.id), "{:?}", recall.chosen);
  // Two cues among five live rows: the rare subject's fan is one, the common one's four.
  let alone_score = recall.chosen.iter().find(|c| c.memory_id == alone.id).unwrap().score;
  assert!((alone_score - 5_f64.ln() / 2.0).abs() < 1e-9, "{alone_score}");
  let common_score = recall.chosen.iter().find(|c| c.memory_id != alone.id).unwrap().score;
  let expected = (5.0_f64 / 4.0).ln() / 2.0;
  assert!((common_score - expected).abs() < 1e-9, "{common_score} against {expected}");
  // The common subject's rows stand too, no cap a subject cutting them.
  assert_eq!(chosen.len(), 5, "{:?}", recall.chosen);
}

#[tokio::test]
async fn a_row_matching_two_cues_outranks_one_matching_one_of_them_at_hundreds_of_rows_a_cue() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  // Six hundred live rows: three hundred about home, two hundred about the desktop, a hundred about neither,
  // every row of the brain four stems long, so no row's length weighs on its stems.
  for (stem, count) in [("Home", 300), ("Desktop", 200), ("Spare", 100)] {
    sqlx::query(
      "INSERT INTO memories (brain_id, type, text, status, lineage_id, valid_from, importance, actor_name, \
       labels, created_at) SELECT $1, 'note', $2 || ' note filler words.', 'active', 0, 1, 5, 'writer-a', '{}', \
       (extract(epoch FROM now()) * 1000)::bigint FROM generate_series(1, $3) AS n",
    )
    .bind(brain)
    .bind(stem)
    .bind(count)
    .execute(&served.store.pool)
    .await
    .unwrap();
  }
  let both = client
    .memory_add(brain, &memory("The home desktop sleeps nightly.", 3, &[]))
    .await
    .unwrap();
  let one = client
    .memory_add(brain, &memory("Home is where the garden grows tall.", 10, &[]))
    .await
    .unwrap();
  let recall = client.recall(brain, &ask(&[], "home desktop", None)).await.unwrap();
  let chosen = searched(&recall);
  assert_eq!(chosen.first(), Some(&both.id), "{:?}", recall.chosen);
  // Each cue gives half the log of the live rows over its fan: 602 rows, home in 302, desktop in 201. The row
  // matching both stands above every row matching one, the best of which match the rarer desktop alone.
  let live = 602.0_f64;
  let home = (live / 302.0).ln() / 2.0;
  let desktop = (live / 201.0).ln() / 2.0;
  assert!((recall.chosen[0].score - (home + desktop)).abs() < 1e-9, "{:?}", recall.chosen[0]);
  assert!((recall.chosen[1].score - desktop).abs() < 1e-9, "{:?}", recall.chosen[1]);
  assert!(recall.chosen.iter().skip(1).all(|c| c.score < home + desktop && c.score >= 0.0));
  let _ = one;
}

#[tokio::test]
async fn a_short_row_matching_two_cues_outranks_a_long_one_matching_three_common_ones() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  // Six hundred rows of ten stems or so, each holding one of three common words, two hundred a word.
  sqlx::query(
    "INSERT INTO memories (brain_id, type, text, status, lineage_id, valid_from, importance, actor_name, labels, \
     created_at) SELECT $1, 'note', 'Filler row ' || n || ' alpha bravo charlie delta echo foxtrot ' || \
     (ARRAY['home', 'pc', 'rule'])[n % 3 + 1] || '.', 'active', 0, 1, 5, 'writer-a', '{}', 1 \
     FROM generate_series(1, 600) AS n",
  )
  .bind(brain)
  .execute(&served.store.pool)
  .await
  .unwrap();
  // A document of a hundred and fifty topic words that holds all three, and a short rule that holds two.
  let topics: Vec<String> = (0..150).map(|n| format!("topic{n:03}")).collect();
  let long = client
    .memory_add(brain, &memory(&format!("{} home pc rule.", topics.join(" ")), 5, &[]))
    .await
    .unwrap();
  let short = client.memory_add(brain, &memory("Home pc reboots.", 5, &[])).await.unwrap();
  let recall = client.recall(brain, &ask(&[], "home pc rule", None)).await.unwrap();
  let chosen = searched(&recall);
  assert_eq!(chosen.first(), Some(&short.id), "{:?}", recall.chosen);
  let score_of = |id: i64| recall.chosen.iter().find(|c| c.memory_id == id).map(|c| c.score);
  if let Some(long_score) = score_of(long.id) {
    assert!(long_score < score_of(short.id).unwrap(), "{:?}", recall.chosen);
  }
  // The short row's relevance: two of three cues, each ln(602 / 202), weighed by BM25's length term for three
  // stems against the brain's mean, 591 rows of ten stems, nine of nine, the document's 153 and the rule's 3.
  let rules = Rules::default();
  let mean = (591.0 * 10.0 + 9.0 * 9.0 + 153.0 + 3.0) / 602.0;
  let length =
    (rules.bm25_k1 + 1.0) / (1.0 + rules.bm25_k1 * (1.0 - rules.bm25_b + rules.bm25_b * 3.0 / mean));
  let expected = 2.0 * (602.0_f64 / 202.0).ln() * length / 3.0;
  let short_score = score_of(short.id).unwrap();
  assert!((short_score - expected).abs() < 1e-9, "{short_score} against {expected}");
}

#[tokio::test]
async fn activation_orders_the_used_rows_first_and_then_importance_and_the_latest_use() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let low = client.memory_add(brain, &memory("Tomatoes grow by the gate.", 3, &[])).await.unwrap();
  let high = client
    .memory_add(brain, &memory("Tomatoes ripen near the shed.", 7, &[]))
    .await
    .unwrap();
  let also = client.memory_add(brain, &memory("Tomatoes sold on market.", 3, &[])).await.unwrap();
  let idle = client.memory_add(brain, &memory("Tomatoes need stakes.", 3, &[])).await.unwrap();
  // Two less important rows used, the later of them last: a use outweighs importance, the latest use orders
  // the two equally active, and importance orders the two never used.
  for (n, row) in [low.id, also.id].into_iter().enumerate() {
    client
      .hits_record(
        brain,
        &Hits {
          memory_ids: vec![row],
          session_key: None,
          actor_name: "agent-session".to_owned(),
          at: Some(also.created_at + 1_000 * (n as i64 + 1)),
        },
      )
      .await
      .unwrap();
  }
  let recall = client.recall(brain, &ask(&[], "tomatoes", None)).await.unwrap();
  assert_eq!(searched(&recall), [also.id, low.id, high.id, idle.id], "{:?}", recall.chosen);
}

#[tokio::test]
async fn maximal_marginal_relevance_puts_a_near_double_behind_a_row_unlike_the_ones_in() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let first = client
    .memory_add(brain, &memory("The orchard ladder is stored in the barn loft.", 5, &[]))
    .await
    .unwrap();
  let double = client
    .memory_add(brain, &memory("The orchard ladder is stored in the barn loft now.", 5, &[]))
    .await
    .unwrap();
  let unlike = client
    .memory_add(brain, &memory("Orchard ladder rungs need fixing before harvest.", 5, &[]))
    .await
    .unwrap();
  let words = "where is the orchard ladder";
  let whole = client.recall(brain, &ask(&[], words, None)).await.unwrap();
  // The three are equally relevant, so the order alone would put the double second.
  assert_eq!(searched(&whole), [first.id, unlike.id, double.id], "{:?}", whole.chosen);
  // A budget with room for two lines leaves the near-double out.
  let room: i64 = whole.chosen.iter().take(2).map(|c| c.token_count).sum();
  let tight = client.recall(brain, &ask(&[], words, Some(room))).await.unwrap();
  assert_eq!(searched(&tight), [first.id, unlike.id], "{:?}", tight.chosen);
}

#[tokio::test]
async fn a_word_of_a_recall_condition_reaches_its_row_below_the_condition_share() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let row = client
    .memory_add(
      brain,
      &NewMemory {
        recall_condition: Some("deploying the orchard service after midnight".to_owned()),
        ..memory("Ring the night keeper first.", 5, &[])
      },
    )
    .await
    .unwrap();
  let recall = client.recall(brain, &ask(&[], "the orchard", None)).await.unwrap();
  assert_eq!(searched(&recall), [row.id], "{:?}", recall.chosen);
}

/// Maximal Marginal Relevance as plainly as it is stated: every row left weighed anew against every row taken,
/// a row whose line does not fit dropped when it is reached.
fn plain_mmr(offered: &[Offered<'_>], taken: &[&BTreeSet<String>], lambda: f64, room: i64) -> Vec<usize> {
  let values = || offered.iter().filter_map(|row| row.relevance);
  let (least, most) = (values().fold(f64::INFINITY, f64::min), values().fold(f64::NEG_INFINITY, f64::max));
  let rescaled = |value: Option<f64>| match value {
    Some(value) if most > least => (value - least) / (most - least),
    _ => 1.0,
  };
  let mut held = taken.to_vec();
  let mut left: Vec<usize> = (0..offered.len()).collect();
  let (mut spent, mut picked) = (0, Vec::new());
  while !left.is_empty() && spent < room {
    let values: Vec<f64> = left
      .iter()
      .map(|at| {
        let row = &offered[*at];
        let likest = held.iter().map(|stems| overlap(row.stems, stems)).fold(0.0, f64::max);
        lambda * rescaled(row.relevance) - (1.0 - lambda) * likest
      })
      .collect();
    let best = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let at = left.remove(values.iter().position(|value| *value == best).unwrap());
    if spent + offered[at].cost <= room {
      spent += offered[at].cost;
      held.push(offered[at].stems);
      picked.push(at);
    }
  }
  picked
}

#[test]
fn the_selection_takes_the_rows_a_plain_maximal_marginal_relevance_takes_in_its_order() {
  // A fixed seed: a small vocabulary and few relevances, so rows tie and overlap often.
  let mut seed = 0x5328_u64;
  let mut below = move |bound: u64| {
    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    (seed >> 33) % bound
  };
  let mut some_stems =
    || -> BTreeSet<String> { (0..below(9)).map(|_| format!("s{}", below(30))).collect() };
  let sets: Vec<BTreeSet<String>> = (0..3_000).map(|_| some_stems()).collect();
  let taken: Vec<BTreeSet<String>> = (0..4).map(|_| some_stems()).collect();
  let taken: Vec<&BTreeSet<String>> = taken.iter().collect();
  let offered: Vec<Offered<'_>> = sets
    .iter()
    .enumerate()
    .map(|(n, stems)| Offered {
      relevance: (n % 17 != 0).then(|| below(50) as f64 / 7.0),
      stems,
      cost: 5 + below(200) as i64,
    })
    .collect();
  for (lambda, room) in [(0.7, 2_000), (0.3, 900), (1.0, 400), (0.7, 3), (0.7, -5)] {
    let picked = diverse(&offered, &taken, lambda, room);
    assert_eq!(picked, plain_mmr(&offered, &taken, lambda, room), "{lambda} {room}");
    assert_eq!(picked.is_empty(), room < 5, "{lambda} {room}");
  }
}

#[tokio::test]
async fn a_row_written_relinked_or_closed_stands_so_in_the_next_recall() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let repository = subject("repository", "orchard");
  let by_subject = RecallAsk {
    subjects: vec![repository.clone()],
    ..ask(&[], "ladder", None)
  };
  let first = client.memory_add(brain, &memory("The ladder is in the loft.", 5, &[])).await.unwrap();
  assert_eq!(searched(&client.recall(brain, &by_subject).await.unwrap()), [first.id]);

  let second = client
    .memory_add(brain, &memory("Ring the night keeper.", 5, std::slice::from_ref(&repository)))
    .await
    .unwrap();
  let mut both = searched(&client.recall(brain, &by_subject).await.unwrap());
  both.sort_unstable();
  assert_eq!(both, [first.id, second.id]);

  sqlx::query("DELETE FROM memory_subjects WHERE memory_id = $1")
    .bind(second.id)
    .execute(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(searched(&client.recall(brain, &by_subject).await.unwrap()), [first.id]);

  let closed = MemoryMove {
    status: MemoryStatus::Invalidated,
    at: None,
    actor_name: "writer-a".to_owned(),
    reason: None,
    text: None,
    standing: None,
  };
  client.memory_move(brain, first.id, &closed).await.unwrap();
  let after = client.recall(brain, &by_subject).await.unwrap();
  assert!(searched(&after).is_empty(), "{:?}", after.chosen);

  // A change the service did not make, by another connection.
  sqlx::query("UPDATE memories SET status = 'active' WHERE id = $1")
    .bind(first.id)
    .execute(&served.store.pool)
    .await
    .unwrap();
  assert_eq!(searched(&client.recall(brain, &by_subject).await.unwrap()), [first.id]);

  // A change written before a recall and committed after it, a later change committed between them.
  let mut late = served.store.pool.begin().await.unwrap();
  sqlx::query(
    "INSERT INTO memory_subjects (memory_id, subject_id) SELECT $1, id FROM subjects WHERE key = 'orchard'",
  )
  .bind(second.id)
  .execute(&mut *late)
  .await
  .unwrap();
  sqlx::query("UPDATE memories SET status = 'invalidated' WHERE id = $1")
    .bind(first.id)
    .execute(&served.store.pool)
    .await
    .unwrap();
  let between = client.recall(brain, &by_subject).await.unwrap();
  assert!(searched(&between).is_empty(), "{:?}", between.chosen);
  late.commit().await.unwrap();
  assert_eq!(searched(&client.recall(brain, &by_subject).await.unwrap()), [second.id]);
}

#[tokio::test]
async fn the_clock_lets_go_of_old_changes_and_times_and_of_nothing_a_held_brain_still_needs() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let row = client.memory_add(brain, &memory("The ladder is in the loft.", 5, &[])).await.unwrap();
  let said = ask(&[], "ladder", None);
  let handed = async || searched(&client.recall(brain, &said).await.unwrap());
  assert_eq!(handed().await, [row.id]);

  let pool = &served.store.pool;
  let mut late = pool.begin().await.unwrap();
  sqlx::query("UPDATE memories SET status = 'invalidated' WHERE id = $1")
    .bind(row.id)
    .execute(&mut *late)
    .await
    .unwrap();
  // Committed after the late change began, so the pass may not take it either.
  let after = client
    .memory_add(brain, &memory("A second ladder leans outside.", 5, &[]))
    .await
    .unwrap();
  sqlx::query("INSERT INTO recall_changes (xid, brain_id, row_id) VALUES ('1', $1, 0)")
    .bind(brain)
    .execute(pool)
    .await
    .unwrap();
  let at = now();
  for days in [31, 29] {
    sqlx::query(
      "INSERT INTO recall_times (brain_id, at, purpose, total_ms, reading_ms, embedding_ms, ranking_ms, \
       choosing_ms, to_rank, ranked, outcome) VALUES ($1, $2, 'turn', 1, 1, 0, 0, 0, 0, 0, 'whole')",
    )
    .bind(brain)
    .bind(at - days * 24 * 60 * 60 * 1_000)
    .execute(pool)
    .await
    .unwrap();
  }

  pass(&served.store, at).await.unwrap();
  let noted = async |id: i64| -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM recall_changes WHERE row_id = $1")
      .bind(id)
      .fetch_one(pool)
      .await
      .unwrap()
  };
  assert_eq!(noted(0).await, 0);
  assert!(noted(after.id).await > 0);
  // The recalls above leave rows of their own, of the last minutes.
  let times: Vec<i64> = sqlx::query_scalar("SELECT at FROM recall_times WHERE at < $1")
    .bind(at - 24 * 60 * 60 * 1_000)
    .fetch_all(pool)
    .await
    .unwrap();
  assert_eq!(times, [at - 29 * 24 * 60 * 60 * 1_000]);

  late.commit().await.unwrap();
  assert_eq!(handed().await, [after.id]);
}

#[tokio::test]
async fn a_recall_tells_no_reader_of_a_change() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let mut moved = served.store.moved();
  client.memory_add(brain, &memory("The ladder is in the loft.", 5, &[])).await.unwrap();
  assert!(moved.has_changed().unwrap());
  moved.mark_unchanged();
  client.recall(brain, &ask(&[], "ladder", None)).await.unwrap();
  assert!(!moved.has_changed().unwrap());
}

#[tokio::test]
async fn a_node_phrased_untied_or_closed_stands_so_in_the_next_recall() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let matter = NewNode {
    kind: "matter".to_owned(),
    text: "Painting the fence.".to_owned(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  let node = client.node_add(brain, &matter).await.unwrap();
  let row = client.memory_add(brain, &memory("The brushes are in the loft.", 5, &[])).await.unwrap();
  let calls = NodeLinking {
    node_id: node.id,
    relation: Relation::Calls,
    standing: None,
  };
  client.node_link(brain, row.id, &calls).await.unwrap();
  let said = ask(&[], "whitewash the shed", None);
  let handed = async || searched(&client.recall(brain, &said).await.unwrap());
  let run = async |sql: &str| {
    sqlx::query(sql).bind(node.id).execute(&served.store.pool).await.unwrap();
  };
  assert!(handed().await.is_empty());

  run("INSERT INTO node_phrasings (node_id, text) VALUES ($1, 'whitewash the shed')").await;
  assert_eq!(handed().await, [row.id]);
  run("UPDATE memories SET status = 'invalidated' WHERE id = $1").await;
  assert!(handed().await.is_empty());
  run("UPDATE memories SET status = 'active' WHERE id = $1").await;
  assert_eq!(handed().await, [row.id]);
  run("DELETE FROM memory_links WHERE node_id = $1").await;
  assert!(handed().await.is_empty());
}

#[tokio::test]
async fn a_held_brains_changed_listing_mark_holds_at_once() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let row = client.memory_add(brain, &memory("The ladder is in the loft.", 5, &[])).await.unwrap();
  let asked = ask(&[], "ladder", None);
  assert_eq!(searched(&client.recall(brain, &asked).await.unwrap()), [row.id]);

  sqlx::query("UPDATE brains SET listed = false WHERE id = $1")
    .bind(brain)
    .execute(&served.store.pool)
    .await
    .unwrap();
  assert!(!client.brain(brain).await.unwrap().listed);
  assert!(client.brains(&BrainsQuery::default()).await.unwrap().items.is_empty());
  assert_eq!(searched(&client.recall(brain, &asked).await.unwrap()), [row.id]);
}

/// A row's writing moved back by this many days.
async fn age(served: &Served, id: i64, days: i64) {
  sqlx::query(
    "UPDATE memories SET created_at = created_at - $2, valid_from = valid_from - $2 WHERE id = $1",
  )
  .bind(id)
  .bind(days * 24 * 60 * 60 * 1_000)
  .execute(&served.store.pool)
  .await
  .unwrap();
}

#[tokio::test]
async fn the_situations_subjects_and_concepts_reach_rows_the_words_never_name() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let repository = subject("repository", "orchard");
  let keeper = client
    .memory_add(brain, &memory("Ring the night keeper first.", 5, std::slice::from_ref(&repository)))
    .await
    .unwrap();
  let shed = client
    .memory_add(brain, &memory("Writer-b holds the spare key.", 5, &[subject("concept", "check-live")]))
    .await
    .unwrap();
  let by_subject = RecallAsk {
    subjects: vec![repository],
    ..ask(&[], "", None)
  };
  assert_eq!(searched(&client.recall(brain, &by_subject).await.unwrap()), [keeper.id]);
  let by_concept = RecallAsk {
    concepts: vec!["Live checks".to_owned()],
    ..ask(&[], "", None)
  };
  assert_eq!(searched(&client.recall(brain, &by_concept).await.unwrap()), [shed.id]);
  // Words holding every stem of a concept name it; one of its stems alone does not.
  let said = client.recall(brain, &ask(&[], "checking it live", None)).await.unwrap();
  assert_eq!(searched(&said), [shed.id], "{:?}", said.chosen);
  let half = client.recall(brain, &ask(&[], "checking it", None)).await.unwrap();
  assert!(searched(&half).is_empty(), "{:?}", half.chosen);
}

#[tokio::test]
async fn what_is_owed_to_a_named_item_is_handed_out_past_the_threshold_and_the_budget() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let item = subject("item", "7");
  let mut owed = Vec::new();
  for kind in ["followup", "promise", "check", "state"] {
    let row = client
      .memory_add(
        brain,
        &NewMemory {
          kind: kind.to_owned(),
          ..memory(&format!("Owed as a {kind}."), 5, std::slice::from_ref(&item))
        },
      )
      .await
      .unwrap();
    age(&served, row.id, 400).await;
    owed.push(row.id);
  }
  let note = client
    .memory_add(brain, &memory("A plain note.", 5, std::slice::from_ref(&item)))
    .await
    .unwrap();
  age(&served, note.id, 400).await;
  let named = RecallAsk {
    subjects: vec![item],
    ..ask(&[], "", Some(1))
  };
  let recall = client.recall(brain, &named).await.unwrap();
  let mut handed = searched(&recall);
  handed.sort_unstable();
  assert_eq!(handed, owed, "{:?}", recall.chosen);
  assert!(recall.chosen.iter().all(|c| c.must), "{:?}", recall.chosen);
  assert!(recall.token_count > recall.budget_tokens);
  // Without the item named, its rows are candidates like any other.
  let unnamed = client.recall(brain, &ask(&[], "owed", None)).await.unwrap();
  assert!(searched(&unnamed).is_empty(), "{:?}", unnamed.chosen);
}

#[tokio::test]
async fn the_rules_of_a_named_room_and_person_are_owed_and_a_step_hands_them_once() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let room = subject("room", "room:a");
  let other = subject("room", "room:b");
  let person = subject("person", "writer-b");
  let rule = |text: &str, subjects: &[SubjectKey]| NewMemory {
    kind: "rule".to_owned(),
    ..memory(text, 5, subjects)
  };
  let mut ids = Vec::new();
  for body in [
    rule("Members of this room may ask about the orchard.", std::slice::from_ref(&room)),
    rule("Writer-b sends the report.", std::slice::from_ref(&person)),
    rule("Writer-b may open the shed here.", &[other.clone(), person.clone()]),
  ] {
    let row = client.memory_add(brain, &body).await.unwrap();
    age(&served, row.id, 400).await;
    ids.push(row.id);
  }
  let [of_room, of_person, elsewhere] = ids[..] else {
    panic!("three rules");
  };
  let standing = NewMemory {
    kind: "situation".to_owned(),
    ..memory("Answer briefly here.", 9, std::slice::from_ref(&room))
  };
  let standing = client.memory_add(brain, &standing).await.unwrap().id;
  let handed = |recall: &Recall| {
    let mut ids = searched(recall);
    ids.sort_unstable();
    ids
  };

  let turn = RecallAsk {
    room: Some(room.clone()),
    subjects: vec![person.clone()],
    ..ask(&[], "", Some(20))
  };
  let recall = client.recall(brain, &turn).await.unwrap();
  assert_eq!(recall.chosen[0].memory_id, standing, "{:?}", recall.chosen);
  assert_eq!(handed(&recall), [of_room, of_person], "{:?}", recall.chosen);
  assert!(recall.chosen.iter().filter(|c| c.part == RecallPart::Searched).all(|c| c.must));
  assert!(recall.token_count > recall.budget_tokens);

  let step = RecallAsk {
    subjects: vec![room, person.clone()],
    session_key: Some("run-a".to_owned()),
    record: None,
    step: Some(true),
    ..ask(&[], "", Some(1))
  };
  assert_eq!(handed(&client.recall(brain, &step).await.unwrap()), [of_room, of_person]);
  assert!(client.recall(brain, &step).await.unwrap().chosen.is_empty());

  let there = RecallAsk {
    subjects: vec![other, person],
    ..ask(&[], "", Some(1))
  };
  assert_eq!(handed(&client.recall(brain, &there).await.unwrap()), [of_person, elsewhere]);
}

#[tokio::test]
async fn the_names_of_a_named_person_are_owed_in_their_rooms_and_a_step_hands_them_once() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let room = subject("room", "room:a");
  let other = subject("room", "room:b");
  let person = subject("person", "writer-b");
  let unnamed = subject("person", "writer-c");
  let mut ids = Vec::new();
  for (text, subjects) in [
    ("nickname-a", vec![person.clone()]),
    ("nickname-b", vec![person.clone(), room.clone()]),
    ("nickname-c", vec![person.clone(), other]),
    ("nickname-d", vec![unnamed, room.clone()]),
  ] {
    let name = NewMemory {
      kind: "name".to_owned(),
      ..memory(text, 5, &subjects)
    };
    let row = client.memory_add(brain, &name).await.unwrap();
    age(&served, row.id, 400).await;
    ids.push(row.id);
  }
  let handed = |recall: &Recall| {
    let mut ids = searched(recall);
    ids.sort_unstable();
    ids
  };

  let turn = RecallAsk {
    room: Some(room),
    subjects: vec![person],
    ..ask(&[], "", Some(1))
  };
  assert_eq!(handed(&client.recall(brain, &turn).await.unwrap()), ids[..2]);

  let step = RecallAsk {
    session_key: Some("run-a".to_owned()),
    record: None,
    step: Some(true),
    ..turn
  };
  assert_eq!(handed(&client.recall(brain, &step).await.unwrap()), ids[..2]);
  assert!(client.recall(brain, &step).await.unwrap().chosen.is_empty());
}

#[tokio::test]
async fn a_step_hands_a_session_only_what_it_was_not_handed_and_no_core_row() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let room = subject("room", "room:a");
  let rule = NewMemory {
    kind: "situation".to_owned(),
    ..memory("Answer briefly here.", 9, std::slice::from_ref(&room))
  };
  client.memory_add(brain, &rule).await.unwrap();
  let ending = NewMemory {
    release_condition: Some("orchard fence painted".to_owned()),
    schedule: None,
    ..memory("Paint the orchard fence.", 5, &[])
  };
  let ending = client.memory_add(brain, &ending).await.unwrap();

  let step = RecallAsk {
    room: Some(room),
    session_key: Some("run-a".to_owned()),
    record: None,
    step: Some(true),
    ..ask(&[], "orchard fence painted", None)
  };
  let first = client.recall(brain, &step).await.unwrap();
  assert_eq!(first.chosen.iter().map(|c| c.memory_id).collect::<Vec<_>>(), [ending.id]);
  assert_eq!(searched(&first), [ending.id]);
  assert!(first.ending.is_empty());
  assert_eq!(client.memory(brain, ending.id).await.unwrap().status, MemoryStatus::Active);

  let fresh = client.memory_add(brain, &memory("The orchard ladder broke.", 5, &[])).await.unwrap();
  let second = client.recall(brain, &step).await.unwrap();
  assert_eq!(searched(&second), [fresh.id]);
  assert_eq!(second.block.lines().count(), 1, "{}", second.block);
}

#[tokio::test]
async fn steps_of_one_session_run_at_once_hand_each_row_once() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let room = subject("room", "room:a");
  let mut rules = Vec::new();
  for text in ["Answer briefly.", "Name the sources.", "Greet first.", "Keep to the topic."] {
    let rule = NewMemory {
      kind: "rule".to_owned(),
      ..memory(text, 5, std::slice::from_ref(&room))
    };
    rules.push(client.memory_add(brain, &rule).await.unwrap().id);
  }

  // Session after session, so all but the first start on open connections, where their steps overlap.
  for session in ["session-a", "session-b", "session-c", "session-d"] {
    let step = RecallAsk {
      room: Some(room.clone()),
      session_key: Some(session.to_owned()),
      record: None,
      step: Some(true),
      ..ask(&[], "hello", None)
    };
    let mut steps = tokio::task::JoinSet::new();
    for _ in 0..8 {
      let (client, step) = (client.clone(), step.clone());
      steps.spawn(async move { client.recall(brain, &step).await.unwrap() });
    }
    let mut handed: Vec<i64> = steps.join_all().await.iter().flat_map(searched).collect();
    handed.sort_unstable();

    assert_eq!(handed, rules, "{session}");
  }
}

#[tokio::test]
async fn the_searched_part_keeps_its_share_past_a_core_and_owed_rows_that_spend_the_budget() {
  let mut answers = Vec::new();
  for searched_share in [0.0, Rules::default().searched_share] {
    let served = Served::ruled(Rules {
      searched_share,
      recall_ms: 60_000,
      ..Rules::default()
    })
    .await;
    let client = &served.client;
    let brain = brain_of(client).await;
    let room = subject("room", "room:a");
    let standing = NewMemory {
      kind: "situation".to_owned(),
      ..memory("Answer briefly and name the orchard row first.", 9, std::slice::from_ref(&room))
    };
    let standing = client.memory_add(brain, &standing).await.unwrap().id;
    let mut rules = Vec::new();
    for text in ["shed", "well", "barn", "gate"].map(|place| format!("Members may ask about the {place}."))
    {
      let rule = NewMemory {
        kind: "rule".to_owned(),
        ..memory(&text, 5, std::slice::from_ref(&room))
      };
      rules.push(client.memory_add(brain, &rule).await.unwrap().id);
    }
    for n in 0..6 {
      let note = memory(&format!("The kiln log {n} is kept by the door."), 5, &[]);
      client.memory_add(brain, &note).await.unwrap();
    }
    let turn = RecallAsk {
      room: Some(room),
      ..ask(&[], "kiln", Some(90))
    };
    let recall = client.recall(brain, &turn).await.unwrap();
    assert_eq!(recall.chosen[0].memory_id, standing, "{:?}", recall.chosen);
    let owed: Vec<i64> = recall.chosen.iter().filter(|c| c.must).map(|c| c.memory_id).collect();
    assert_eq!(owed, rules, "{:?}", recall.chosen);
    answers.push(recall);
  }
  let [without, with] = &answers[..] else {
    panic!("two answers");
  };
  let found = |recall: &Recall| {
    let found = recall.chosen.iter().filter(|c| c.part == RecallPart::Searched && !c.must);
    found.map(|c| c.token_count).collect::<Vec<_>>()
  };
  assert!(without.token_count > without.budget_tokens, "{:?}", without.chosen);
  assert!(found(without).is_empty(), "{:?}", without.chosen);
  assert!(!found(with).is_empty(), "{:?}", with.chosen);
  assert!(found(with).iter().sum::<i64>() <= 30, "{:?}", with.chosen);
  assert_eq!(with.chosen[..without.chosen.len()], without.chosen[..]);
}

/// The service searching by meaning over a gateway that answers nothing, reading by these rules.
async fn unanswered(rules: Rules) -> (Gateway, Served) {
  let gateway = Gateway::new().await;
  gateway.gate.hanging.store(true, Ordering::SeqCst);
  let served = Served::embedding_by(gateway.config("stand-in"), rules).await;
  (gateway, served)
}

async fn room_rule(client: &BrainClient, brain: i64) -> i64 {
  let rule = NewMemory {
    kind: "rule".to_owned(),
    ..memory("Answer briefly here.", 9, &[subject("room", "room:a")])
  };
  client.memory_add(brain, &rule).await.unwrap().id
}

fn in_the_room(words: &str) -> RecallAsk {
  RecallAsk {
    room: Some(subject("room", "room:a")),
    ..ask(&[], words, None)
  }
}

#[tokio::test]
async fn an_embedder_that_does_not_answer_still_leaves_the_owed_row_within_the_time() {
  let (_gateway, served) = unanswered(Rules {
    recall_ms: 2_000,
    answer_reserve_ms: 1_500,
    ..Rules::default()
  })
  .await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let rule = room_rule(client, brain).await;

  let recall = client.recall(brain, &in_the_room("orchard")).await.unwrap();

  assert_eq!(searched(&recall), [rule], "{:?}", recall.chosen);
  let health = client.health().await.unwrap().recall.unwrap();
  assert_eq!((health.late, health.words_only), (0, 1), "{health:?}");
}

#[tokio::test]
async fn five_short_answers_say_late_until_a_quarter_hour_has_passed() {
  // The words' vector is waited for past the moment the answer is sent.
  let (_gateway, served) = unanswered(Rules {
    recall_ms: 300,
    answer_reserve_ms: 0,
    short_before_ms: 250,
    answer_before_ms: 200,
    ..Rules::default()
  })
  .await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let health = async || client.health().await.unwrap().recall.unwrap();
  for _ in 0..5 {
    client.recall(brain, &ask(&[], "orchard", None)).await.unwrap();
  }
  let five = health().await;
  assert_eq!((five.state, five.recalls, five.late), (RecallState::Late, 5, 5), "{five:?}");
  assert!(five.longest.is_some_and(|longest| !longest.cut));

  later(15 * 60 + 1).await;
  let after = health().await;
  assert_eq!((after.state, after.recalls, after.longest), (RecallState::Well, 0, None));
}

/// How many backends of the test's database stand in this state.
async fn backends(pool: &PgPool, holding: &str) -> i64 {
  sqlx::query_scalar(&format!(
    "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() \
     AND {holding}"
  ))
  .fetch_one(pool)
  .await
  .unwrap()
}

async fn until_backends(pool: &PgPool, holding: &str, held: impl Fn(i64) -> bool) {
  let from = std::time::Instant::now();
  while !held(backends(pool, holding).await) {
    assert!(from.elapsed().as_secs() < 60, "{holding}");
    tokio::task::yield_now().await;
  }
}

async fn counted(pool: &PgPool, sql: &str) -> i64 {
  sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn a_short_answer_holds_the_owed_row_and_records_nothing() {
  // The short answer is begun at once.
  let served = Served::ruled(Rules {
    recall_ms: 2_000,
    short_before_ms: 2_000,
    ..Rules::default()
  })
  .await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let rule = room_rule(client, brain).await;
  let note = client.memory_add(brain, &memory("The ladder is in the loft.", 5, &[])).await.unwrap();
  let pool = &served.store.pool;
  sqlx::query(
    "INSERT INTO asks (brain_id, at, words, subject_ids, session_key, handed, waiting) \
     VALUES ($1, $2, 'ladder', '{}', 'run-a', '{}', ARRAY[$3::bigint])",
  )
  .bind(brain)
  .bind(now())
  .bind(note.id)
  .execute(pool)
  .await
  .unwrap();
  // The recall's own road indexes the new rows' words and waits here; the short one only reads.
  let mut holder = pool.begin().await.unwrap();
  sqlx::query("SELECT 1 FROM memories WHERE id = $1 FOR UPDATE")
    .bind(rule)
    .execute(&mut *holder)
    .await
    .unwrap();

  let turn = RecallAsk {
    session_key: Some("run-a".to_owned()),
    record: None,
    ..in_the_room("ladder")
  };
  let recall = client.recall(brain, &turn).await.unwrap();

  assert_eq!(searched(&recall), [rule], "{:?}", recall.chosen);
  let health = client.health().await.unwrap().recall.unwrap();
  assert_eq!((health.recalls, health.late), (1, 1), "{health:?}");
  holder.commit().await.unwrap();
  until_backends(pool, "state <> 'idle'", |busy| busy == 0).await;
  assert_eq!(counted(pool, "SELECT count(*) FROM handouts").await, 0);
  assert_eq!(counted(pool, "SELECT sum(hits)::bigint FROM memories").await, 0);
  assert_eq!(counted(pool, "SELECT count(*) FROM asks").await, 1);
  assert_eq!(counted(pool, "SELECT waiting[1] FROM asks").await, note.id);
}

#[tokio::test]
async fn an_answer_leaves_in_time_while_its_record_waits_and_the_use_is_recorded_after() {
  let served = Served::ruled(Rules {
    recall_ms: 30_000,
    ..Rules::default()
  })
  .await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let row = client.memory_add(brain, &memory("The ladder is in the loft.", 5, &[])).await.unwrap();
  let said = ask(&[], "ladder", None);
  client.recall(brain, &said).await.unwrap();
  let pool = &served.store.pool;
  let mut holder = pool.begin().await.unwrap();
  sqlx::query("SELECT 1 FROM memories WHERE id = $1 FOR UPDATE")
    .bind(row.id)
    .execute(&mut *holder)
    .await
    .unwrap();

  let recorded = RecallAsk {
    record: None,
    ..said
  };
  let (recall, ()) = tokio::join!(client.recall(brain, &recorded), async {
    until_backends(pool, "wait_event_type = 'Lock'", |waiting| waiting > 0).await;
    later(30).await;
  });

  assert_eq!(searched(&recall.unwrap()), [row.id]);
  let hits = "SELECT sum(hits)::bigint FROM memories";
  assert_eq!(counted(pool, hits).await, 0);
  holder.commit().await.unwrap();
  until_backends(pool, "state <> 'idle'", |busy| busy == 0).await;
  assert_eq!(counted(pool, hits).await, 1);
}

#[tokio::test]
async fn the_health_answer_carries_no_rule_an_earlier_client_does_not_know() {
  let served = Served::new().await;
  let health: serde_json::Value = reqwest::Client::new()
    .get(format!("{}/health", served.base))
    .bearer_auth(TOKEN)
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
  let rules = health["rules"].as_object().unwrap();
  assert!(rules.contains_key("recall_ms"));
  for added in [
    "recall_times_days",
    "answer_reserve_ms",
    "short_before_ms",
    "answer_before_ms",
    "rank_rows",
    "rank_turn",
    "reads_waiting",
    "read_keep_ms",
    "read_wait_ms",
    "read_retry_ms",
  ] {
    assert!(!rules.contains_key(added), "{added}");
  }
}

#[tokio::test]
async fn a_client_reads_the_health_answer_of_a_brain_whose_rules_differ_from_its_own() {
  let served = Served::new().await;
  let mut answer: serde_json::Value = reqwest::Client::new()
    .get(format!("{}/health", served.base))
    .bearer_auth(TOKEN)
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
  let recall = answer["recall"].clone();
  let rules = answer["rules"].as_object_mut().unwrap();
  rules.insert("a_later_rule".to_owned(), 1.into());
  assert!(rules.remove("recall_ms").is_some());
  assert!(rules.remove("score_unranked").is_some());
  let weights = rules["score_reranked"].as_object_mut().unwrap();
  weights.insert("a_later_signal".to_owned(), 1.into());
  assert!(weights.remove("cosine").is_some());

  let health: Health = serde_json::from_value(answer).unwrap();

  assert!(!recall.is_null());
  assert_eq!(serde_json::to_value(health.recall).unwrap(), recall);
}

#[tokio::test]
async fn a_brain_naming_no_gateway_is_neither_unranked_nor_words_only() {
  let served = Served::ruled(Rules {
    recall_ms: 60_000,
    ..Rules::default()
  })
  .await;
  let client = &served.client;
  let brain = brain_of(client).await;
  client.memory_add(brain, &memory("The orchard gate sticks.", 5, &[])).await.unwrap();
  for _ in 0..5 {
    client.recall(brain, &ask(&[], "orchard", None)).await.unwrap();
  }
  // A refused ask is not counted.
  assert!(client.recall(brain + 1, &ask(&[], "orchard", None)).await.is_err());
  let health = client.health().await.unwrap().recall.unwrap();
  assert_eq!((health.state, health.recalls), (RecallState::Well, 5), "{health:?}");
  assert_eq!((health.late, health.unranked, health.words_only), (0, 0, 0), "{health:?}");
}

#[tokio::test]
async fn a_row_a_session_was_handed_takes_no_place_in_the_searched_share() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_of(client).await;
  let room = subject("room", "room:a");
  let owe = async |places: [&str; 4]| {
    let mut ids = Vec::new();
    for place in places {
      let rule = NewMemory {
        kind: "rule".to_owned(),
        ..memory(&format!("Members may ask about the {place}."), 5, std::slice::from_ref(&room))
      };
      ids.push(client.memory_add(brain, &rule).await.unwrap().id);
    }
    ids
  };
  let mut notes = Vec::new();
  for n in 0..6 {
    let note = memory(&format!("The kiln log {n} is kept by the door."), 5, &[]);
    notes.push(client.memory_add(brain, &note).await.unwrap().id);
  }
  let step = RecallAsk {
    room: Some(room.clone()),
    session_key: Some("session-a".to_owned()),
    record: None,
    step: Some(true),
    ..ask(&[], "kiln", Some(90))
  };

  let mut handed: Vec<i64> = Vec::new();
  let mut found = Vec::new();
  for places in [["shed", "well", "barn", "gate"], ["yard", "loft", "pond", "lane"]] {
    let rules = owe(places).await;
    let recall = client.recall(brain, &step).await.unwrap();
    let owed: Vec<i64> = recall.chosen.iter().filter(|c| c.must).map(|c| c.memory_id).collect();
    assert_eq!(owed, rules, "{:?}", recall.chosen);
    let rest: Vec<i64> = recall.chosen.iter().filter(|c| !c.must).map(|c| c.memory_id).collect();
    assert!(!rest.is_empty(), "{:?}", recall.chosen);
    assert!(rest.iter().all(|id| notes.contains(id) && !handed.contains(id)), "{:?}", recall.chosen);
    handed.extend(&rest);
    found.push(rest.len());
  }
  assert_eq!(found[0], found[1]);
}
