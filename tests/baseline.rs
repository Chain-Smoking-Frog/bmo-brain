//! The schema's starting point (docs/design.md, 「The schema」): a blank database gets the baseline whole, an
//! install holding the last record before 1.0.0 is taken as it stands, one holding part of it is refused, and the
//! migrations after the baseline change no row beyond the imported closing labels, the word index of the rows
//! carrying a recall condition and the judgements of asks longer than a reading writes.

use crate::support::Bare;

use bmo_brain::store::{MIGRATOR, Store};
use sqlx::PgConnection;

const BASELINE: &str = include_str!("../migrations/0001_baseline.sql");

// The record every migrated database holds.
const MIGRATED: [(i64, &str); 16] = [
  (1, "baseline"),
  (2, "imported closing labels"),
  (3, "held by"),
  (4, "holder reach"),
  (5, "subject keys"),
  (6, "condition words"),
  (7, "fixed"),
  (8, "superseded by index"),
  (9, "unindexed words"),
  (10, "nodes"),
  (11, "asks"),
  (12, "unlisted brains"),
  (13, "recall pace"),
  (14, "schedules"),
  (17, "node conditions"),
  (18, "asks verified"),
];

// The record an install from before 1.0.0 holds once every migration of its last release ran.
const BEFORE: &[(i64, &str)] = &[
  (1, "brain"),
  (2, "caller records"),
  (3, "brains"),
  (4, "old members"),
  (5, "move reason"),
  (6, "outside brains"),
  (7, "memory conditions"),
  (8, "no strength"),
  (9, "memory words"),
  (10, "superseded at"),
  (11, "search misses"),
  (12, "memory vectors"),
  (13, "vector rejections"),
  (14, "org brains"),
  (15, "shared mark"),
];

// What the migrations after the closing labels add to the laid schema: the holder's key on a memory row, its
// fixed flag, the indexes that read one holder's rows, the rows one row replaced and the rows with no words yet, the table keeping each holder's reach, the table of a
// subject's further keys and whether a brain is listed (the migrations state them). A database laid from the baseline alone, or installed
// before it and left as it stands, is compared with those additions standing, because the migrations after them
// are what every path ends with.
fn with_additions(laid: &str) -> String {
  let added = laid
    .to_owned()
    .replace("brains.id bigint", &format!("{ASKS}, brains.id bigint"))
    .replace("CREATE UNIQUE INDEX brains_account", &format!("{ASKS_INDEXES}, CREATE UNIQUE INDEX brains_account"))
    .replace("subjects.created_at bigint NO ", &format!("subjects.created_at bigint NO , {TENDINGS}"))
    .replace(
      "brains.kind text NO 'agent'::text, ",
      "brains.kind text NO 'agent'::text, brains.listed boolean NO true, ",
    )
    .replace(
      "memories.shared boolean NO false, memory_subjects",
      "memories.shared boolean NO false, memories.held_by text YES , memories.fixed boolean NO false, \
       memories.node boolean NO false, memories.schedule jsonb YES , memory_links.memory_id bigint NO , memory_links.node_id bigint NO , \
       memory_links.relation text NO , memory_links.declared text YES , memory_links.moved boolean NO false, memory_subjects",
    )
    .replace(
      "search_counts.brain_id bigint",
      "node_moves.run_id text NO , node_moves.memory_id bigint NO , node_moves.before jsonb NO , \
       node_moves.at bigint NO , node_phrasings.node_id bigint NO , node_phrasings.text text NO , \
       node_phrasings.model text YES , node_phrasings.vector ARRAY YES , search_counts.brain_id bigint",
    )
    .replace(
      "CREATE UNIQUE INDEX search_counts_pkey",
      "CREATE INDEX node_moves_by_memory ON public.node_moves USING btree (memory_id), \
       CREATE INDEX node_moves_by_run ON public.node_moves USING btree (run_id), \
       CREATE UNIQUE INDEX node_phrasings_pkey ON public.node_phrasings USING btree (node_id, text), \
       CREATE UNIQUE INDEX search_counts_pkey",
    )
    .replace(
      "handouts.at bigint NO , ",
      "handouts.at bigint NO , holder_reaches.held_by text NO , holder_reaches.kind text NO , \
       holder_reaches.account_key text NO , holder_reaches.agent_key text YES , \
       holder_reaches.declared_at bigint NO , ",
    )
    .replace(
      "CREATE UNIQUE INDEX layers_brain_id_name_key",
      "CREATE UNIQUE INDEX holder_reaches_pkey ON public.holder_reaches USING btree (held_by), \
       CREATE UNIQUE INDEX layers_brain_id_name_key",
    )
    .replace(
      "subjects.id bigint",
      "subject_keys.subject_id bigint NO , subject_keys.brain_id bigint NO , subject_keys.type text NO , \
       subject_keys.key text NO , subjects.id bigint",
    )
    .replace(
      "CREATE UNIQUE INDEX subjects_brain_id_type_key_key",
      "CREATE INDEX subject_keys_by_subject ON public.subject_keys USING btree (subject_id), \
       CREATE UNIQUE INDEX subject_keys_pkey ON public.subject_keys USING btree (brain_id, type, key), \
       CREATE UNIQUE INDEX subjects_brain_id_type_key_key",
    )
    .replace(
      "CREATE INDEX memories_by_layer",
      "CREATE INDEX memories_by_holder ON public.memories USING btree (held_by, brain_id, id) \
       WHERE (held_by IS NOT NULL), CREATE INDEX memories_by_layer",
    )
    .replace(
      "CREATE INDEX memories_by_type",
      "CREATE INDEX memories_by_superseded ON public.memories USING btree (superseded_by) \
       WHERE (superseded_by IS NOT NULL), CREATE INDEX memories_by_type",
    )
    .replace(
      "CREATE INDEX memory_subjects_by_subject",
      "CREATE INDEX memories_unindexed ON public.memories USING btree (brain_id) WHERE (words IS NULL), \
       CREATE INDEX memory_links_by_node ON public.memory_links USING btree (node_id), \
       CREATE UNIQUE INDEX memory_links_pkey ON public.memory_links USING btree (memory_id, node_id, relation), \
       CREATE INDEX memory_subjects_by_subject",
    )
    .replace(
      "search_counts.brain_id bigint",
      &format!("{PAIR_VERDICTS}, {RECALL_PACE}, {SCHEDULING}, search_counts.brain_id bigint"),
    )
    .replace("holder_reaches.declared_at bigint NO , ", &format!("holder_reaches.declared_at bigint NO , {HOLIDAY_YEARS}, "))
    .replace(
      "CREATE UNIQUE INDEX search_counts_pkey",
      &format!("{PAIR_INDEXES}, {RECALL_INDEXES}, {SCHEDULING_INDEXES}, CREATE UNIQUE INDEX search_counts_pkey"),
    )
    .replace(
      "CREATE UNIQUE INDEX layers_brain_id_name_key",
      &format!("{HOLIDAY_INDEXES}, CREATE UNIQUE INDEX layers_brain_id_name_key"),
    ) + ", " + TENDING_INDEXES;
  added
    .replace("memories.recall_condition text YES , ", "")
    .replace("memories.release_condition text YES , ", "")
    .replace(
      "schedule_anchors.unit",
      "retired_conditions.memory_id bigint NO , retired_conditions.recall_condition text YES , \
       retired_conditions.release_condition text YES , schedule_anchors.unit",
    )
    .replace(
      "CREATE UNIQUE INDEX schedule_anchors_pkey",
      "CREATE UNIQUE INDEX retired_conditions_pkey ON public.retired_conditions USING btree (memory_id), \
       CREATE UNIQUE INDEX schedule_anchors_pkey",
    )
}

// The columns and indexes of the tables the asks migration makes, as `shape` writes them.
const ASKS: &str = "asks.id bigint NO , asks.brain_id bigint NO , asks.at bigint NO , asks.words text NO , asks.moment text NO 'step'::text, asks.subject_ids ARRAY NO , asks.only_part text YES , asks.session_key text NO , asks.model text YES , asks.vectors ARRAY YES , asks.needed ARRAY NO '{}'::bigint[], asks.passed ARRAY NO '{}'::bigint[], asks.handed ARRAY NO , asks.waiting ARRAY YES , asks.complete boolean NO false, asks.checked_at bigint YES , asks.verified ARRAY NO '{}'::bigint[]";
const PAIR_VERDICTS: &str =
  "pair_verdicts.first_id bigint NO , pair_verdicts.second_id bigint NO , pair_verdicts.verdict text NO ";
const TENDINGS: &str = "tendings.id bigint NO , tendings.brain_id bigint NO , tendings.started_at bigint NO , tendings.ended_at bigint YES , tendings.counts jsonb NO '{}'::jsonb, tendings.compared_through bigint YES , tendings.through_ask bigint NO 0";
const ASKS_INDEXES: &str = "CREATE INDEX asks_by_session ON public.asks USING btree (brain_id, session_key), CREATE INDEX asks_by_time ON public.asks USING btree (brain_id, at), CREATE UNIQUE INDEX asks_pkey ON public.asks USING btree (id)";
const PAIR_INDEXES: &str = "CREATE INDEX pair_verdicts_by_second ON public.pair_verdicts USING btree (second_id), CREATE UNIQUE INDEX pair_verdicts_pkey ON public.pair_verdicts USING btree (first_id, second_id)";
const RECALL_PACE: &str = "recall_changes.xid xid8 NO pg_current_xact_id(), recall_changes.brain_id bigint NO , recall_changes.row_id bigint NO , recall_times.id bigint NO , recall_times.brain_id bigint NO , recall_times.at bigint NO , recall_times.purpose text NO , recall_times.total_ms bigint NO , recall_times.reading_ms bigint NO , recall_times.embedding_ms bigint NO , recall_times.ranking_ms bigint NO , recall_times.choosing_ms bigint NO , recall_times.to_rank integer NO , recall_times.ranked integer NO , recall_times.by_meaning boolean YES , recall_times.outcome text NO ";
const RECALL_INDEXES: &str = "CREATE INDEX recall_changes_by_brain ON public.recall_changes USING btree (brain_id, xid), CREATE INDEX recall_times_by_time ON public.recall_times USING btree (at), CREATE UNIQUE INDEX recall_times_pkey ON public.recall_times USING btree (id)";
const HOLIDAY_YEARS: &str = "holiday_years.country text NO , holiday_years.year integer NO , holiday_years.days jsonb NO , holiday_years.updated_at bigint NO ";
const HOLIDAY_INDEXES: &str =
  "CREATE UNIQUE INDEX holiday_years_pkey ON public.holiday_years USING btree (country, year)";
const SCHEDULING: &str = "schedule_anchors.unit text NO , schedule_anchors.key text NO , schedule_anchors.schedule jsonb NO , schedule_anchors.lasts jsonb YES , schedule_anchors.updated_at bigint NO , schedule_signals.id text NO , schedule_signals.event text NO , schedule_signals.subjects jsonb NO '[]'::jsonb, schedule_signals.at bigint NO , schedule_signals.heard_at bigint NO , schedule_signals.agent_key text YES , schedule_tellings.lineage_id bigint NO , schedule_tellings.turn text NO , schedule_tellings.nth integer NO , schedule_tellings.at bigint NO , schedule_tellings.state text NO , schedule_tellings.missed integer NO 0, schedule_tellings.unconfirmed boolean NO false, schedule_tellings.attempts integer NO 0, schedule_tellings.retry_at bigint NO 0, schedule_tellings.failure text YES , schedule_tellings.told_at bigint YES , schedules.lineage_id bigint NO , schedules.brain_id bigint NO , schedules.seed bigint NO , schedules.schedule jsonb NO , schedules.rules jsonb NO , schedules.settled_at bigint NO , schedules.cursor bigint NO , schedules.read_at bigint NO , schedules.told jsonb NO '{}'::jsonb, schedules.done jsonb NO '{}'::jsonb, schedules.open jsonb YES , schedules.next_turn text YES , schedules.next_at bigint YES , schedules.again_at bigint YES , schedules.standing text NO ";
const SCHEDULING_INDEXES: &str = "CREATE UNIQUE INDEX schedule_anchors_pkey ON public.schedule_anchors USING btree (unit, key), CREATE INDEX schedule_signals_by_event ON public.schedule_signals USING btree (event, at), CREATE UNIQUE INDEX schedule_signals_pkey ON public.schedule_signals USING btree (id), CREATE INDEX schedule_tellings_owed ON public.schedule_tellings USING btree (retry_at) WHERE (state = 'owed'::text), CREATE UNIQUE INDEX schedule_tellings_pkey ON public.schedule_tellings USING btree (lineage_id, turn, nth), CREATE INDEX schedules_by_again ON public.schedules USING btree (again_at) WHERE (again_at IS NOT NULL), CREATE INDEX schedules_by_brain ON public.schedules USING btree (brain_id, next_at, lineage_id), CREATE INDEX schedules_by_next ON public.schedules USING btree (next_at) WHERE (next_at IS NOT NULL), CREATE UNIQUE INDEX schedules_pkey ON public.schedules USING btree (lineage_id)";
const TENDING_INDEXES: &str = "CREATE INDEX tendings_by_brain ON public.tendings USING btree (brain_id, started_at), CREATE UNIQUE INDEX tendings_pkey ON public.tendings USING btree (id)";

// The record's table as the migrator makes it.
const RECORD: &str = "CREATE TABLE _sqlx_migrations (version BIGINT PRIMARY KEY, description TEXT NOT NULL, \
  installed_on TIMESTAMPTZ NOT NULL DEFAULT now(), success BOOLEAN NOT NULL, checksum BYTEA NOT NULL, \
  execution_time BIGINT NOT NULL)";

// Every column and index of the public schema but the record's, in one line.
async fn shape(db: &mut PgConnection) -> String {
  let columns: String = sqlx::query_scalar(
    "SELECT string_agg(table_name || '.' || column_name || ' ' || data_type || ' ' || is_nullable || ' ' || \
     COALESCE(column_default, ''), ', ' ORDER BY table_name, ordinal_position) \
     FROM information_schema.columns WHERE table_schema = 'public' AND table_name <> '_sqlx_migrations'",
  )
  .fetch_one(&mut *db)
  .await
  .unwrap();
  let indexes: String = sqlx::query_scalar(
    "SELECT string_agg(indexdef, ', ' ORDER BY indexname) FROM pg_indexes \
     WHERE schemaname = 'public' AND tablename <> '_sqlx_migrations'",
  )
  .fetch_one(&mut *db)
  .await
  .unwrap();
  format!("{columns}\n{indexes}")
}

async fn recorded(db: &mut PgConnection) -> Vec<(i64, String)> {
  sqlx::query_as("SELECT version, description FROM _sqlx_migrations ORDER BY version")
    .fetch_all(&mut *db)
    .await
    .unwrap()
}

fn migrated() -> Vec<(i64, String)> {
  MIGRATED
    .iter()
    .map(|(version, description)| (*version, (*description).to_owned()))
    .collect()
}

// A database holding the baseline's schema and a brain, recorded as an install from before 1.0.0 that ran
// the first `through` migrations of its last release.
async fn installed(through: usize) -> Bare {
  let bare = Bare::blank().await;
  let mut db = bare.connect().await;
  sqlx::raw_sql(BASELINE).execute(&mut db).await.unwrap();
  sqlx::raw_sql(RECORD).execute(&mut db).await.unwrap();
  for (version, description) in &BEFORE[..through] {
    sqlx::query(
      "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
       VALUES ($1, $2, TRUE, '\\x00', 1)",
    )
    .bind(version)
    .bind(description)
    .execute(&mut db)
    .await
    .unwrap();
  }
  sqlx::query(
    "INSERT INTO brains (account_key, agent_key, name, created_at) VALUES ('account-a', 'agent-a', 'a', 1)",
  )
  .execute(&mut db)
  .await
  .unwrap();
  bare
}

#[tokio::test]
async fn a_blank_database_gets_the_baseline_whole() {
  let bare = Bare::blank().await;
  Store::over(bare.pool().await).migrate().await.unwrap();
  let mut db = bare.connect().await;
  assert_eq!(recorded(&mut db).await, migrated());
  let floor: i64 = sqlx::query_scalar("SELECT pruned_through FROM event_floor")
    .fetch_one(&mut db)
    .await
    .unwrap();
  assert_eq!(floor, 0);

  let laid = Bare::blank().await;
  let mut plain = laid.connect().await;
  sqlx::raw_sql(BASELINE).execute(&mut plain).await.unwrap();
  assert_eq!(shape(&mut db).await, with_additions(&shape(&mut plain).await));
}

#[tokio::test]
async fn an_install_at_the_last_release_before_the_baseline_only_has_its_record_rewritten() {
  let bare = installed(BEFORE.len()).await;
  let mut db = bare.connect().await;
  let before = shape(&mut db).await;

  Store::over(bare.pool().await).migrate().await.unwrap();
  assert_eq!(recorded(&mut db).await, migrated());
  assert_eq!(shape(&mut db).await, with_additions(&before));
  let brains: Vec<String> =
    sqlx::query_scalar("SELECT agent_key FROM brains").fetch_all(&mut db).await.unwrap();
  assert_eq!(brains, ["agent-a"]);

  // A second start finds the baseline recorded and changes nothing.
  Store::over(bare.pool().await).migrate().await.unwrap();
  assert_eq!(recorded(&mut db).await, migrated());
  assert_eq!(shape(&mut db).await, with_additions(&before));
}

#[tokio::test]
async fn an_install_short_of_the_last_release_before_the_baseline_is_refused() {
  let bare = installed(7).await;
  let refused = Store::over(bare.pool().await).migrate().await.unwrap_err();
  assert!(refused.contains("through version 7"), "{refused}");
  let mut db = bare.connect().await;
  assert_eq!(recorded(&mut db).await.len(), 7);
}

// Every column of every memory, the labels apart, and the labels, ordered by id.
async fn memories(db: &mut PgConnection) -> (Vec<String>, Vec<serde_json::Value>) {
  // The row as it stood before the migration, its labels, its word index, the holder's key and the fixed flag
  // aside: later migrations give every row those two, null and false on every row written before them.
  let rest: Vec<String> = sqlx::query_scalar(
    "SELECT (to_jsonb(m) - 'labels' - 'held_by' - 'words' - 'fixed' - 'node' - 'schedule' - 'recall_condition' \
     - 'release_condition')::text FROM memories m WHERE to_jsonb(m)->>'node' IS DISTINCT FROM 'true' ORDER BY id",
  )
  .fetch_all(&mut *db)
  .await
  .unwrap();
  let labels: Vec<serde_json::Value> = sqlx::query_scalar(
    "SELECT labels FROM memories m WHERE to_jsonb(m)->>'node' IS DISTINCT FROM 'true' ORDER BY id",
  )
  .fetch_all(&mut *db)
  .await
  .unwrap();
  (rest, labels)
}

#[tokio::test]
async fn the_migrations_after_the_baseline_change_no_row_beyond_the_imported_closing_labels() {
  let bare = Bare::blank().await;
  let mut db = bare.connect().await;
  let baseline = MIGRATOR.iter().next().unwrap();
  sqlx::raw_sql(BASELINE).execute(&mut db).await.unwrap();
  sqlx::raw_sql(RECORD).execute(&mut db).await.unwrap();
  sqlx::query(
    "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
     VALUES ($1, $2, TRUE, $3, 1)",
  )
  .bind(baseline.version)
  .bind(baseline.description.as_ref())
  .bind(baseline.checksum.as_ref())
  .execute(&mut db)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO brains (account_key, agent_key, name, created_at) VALUES ('account-a', 'agent-a', 'a', 1)",
  )
  .execute(&mut db)
  .await
  .unwrap();
  for (status, labels) in [
    (
      "done",
      r#"{"done_text": "It ended.", "down_reason": "spent", "down_at": "5", "slug": "row-a"}"#,
    ),
    ("invalidated", r#"{"down_reason": "spent", "down_at": "5"}"#),
    ("active", r#"{"slug": "row-c", "source": "writer-a"}"#),
    ("superseded", r#"{"done_text": "It ended.", "source": "writer-a"}"#),
  ] {
    sqlx::query(
      "INSERT INTO memories (brain_id, type, text, status, lineage_id, valid_from, importance, actor_name, labels, \
       created_at, reason) SELECT id, 'check', 'A check', $1, 0, 1, 5, 'writer-a', $2::jsonb, 1, 'why' FROM brains",
    )
    .bind(status)
    .bind(labels)
    .execute(&mut db)
    .await
    .unwrap();
  }
  // Every row indexed, and one of them carrying a condition its index was made without.
  sqlx::query(
    "UPDATE memories SET words = '{check}', \
     recall_condition = CASE WHEN status = 'active' THEN 'the gate is open' END",
  )
  .execute(&mut db)
  .await
  .unwrap();
  let (rest, _) = memories(&mut db).await;

  Store::over(bare.pool().await).migrate().await.unwrap();
  assert_eq!(recorded(&mut db).await, migrated());
  let (after, labels) = memories(&mut db).await;
  assert_eq!(after, rest);
  let indexed: Vec<bool> =
    sqlx::query_scalar("SELECT words IS NOT NULL FROM memories WHERE NOT node ORDER BY id")
      .fetch_all(&mut db)
      .await
      .unwrap();
  assert_eq!(indexed, [true, true, false, true]);
  // The condition's words are kept, and the row it stood on is tied to a situation node saying them.
  let kept: Vec<String> = sqlx::query_scalar("SELECT recall_condition FROM retired_conditions")
    .fetch_all(&mut db)
    .await
    .unwrap();
  let tied: Vec<String> = sqlx::query_scalar(
    "SELECT n.text FROM memory_links l JOIN memories n ON n.id = l.node_id WHERE l.relation = 'calls'",
  )
  .fetch_all(&mut db)
  .await
  .unwrap();
  assert_eq!((kept, tied), (vec!["the gate is open".to_owned()], vec!["the gate is open".to_owned()]));
  assert_eq!(
    labels,
    [
      serde_json::json!({ "slug": "row-a" }),
      serde_json::json!({}),
      serde_json::json!({ "slug": "row-c", "source": "writer-a" }),
      serde_json::json!({ "source": "writer-a" }),
    ]
  );
}

#[tokio::test]
async fn a_situation_row_of_before_becomes_a_rule_and_none_is_tied_to_every_turn() {
  let bare = Bare::blank().await;
  let mut db = bare.connect().await;
  let baseline = MIGRATOR.iter().next().unwrap();
  sqlx::raw_sql(BASELINE).execute(&mut db).await.unwrap();
  sqlx::raw_sql(RECORD).execute(&mut db).await.unwrap();
  sqlx::query(
    "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
     VALUES ($1, $2, TRUE, $3, 1)",
  )
  .bind(baseline.version)
  .bind(baseline.description.as_ref())
  .bind(baseline.checksum.as_ref())
  .execute(&mut db)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO brains (account_key, agent_key, name, created_at) VALUES ('account-a', 'agent-a', 'a', 1)",
  )
  .execute(&mut db)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO memories (brain_id, type, text, status, lineage_id, valid_from, importance, actor_name, labels, \
     created_at, recall_condition) SELECT id, 'situation', t.text, t.status, 0, 1, 5, 'writer-a', '{}', 1, \
     t.condition FROM brains, (VALUES ('Open the gate.', 'active', 'a cart arrives'), \
     ('Keep it shut.', 'active', NULL), ('Ring once.', 'superseded', NULL)) AS t(text, status, condition)",
  )
  .execute(&mut db)
  .await
  .unwrap();

  Store::over(bare.pool().await).migrate().await.unwrap();

  let types: Vec<(bool, String)> =
    sqlx::query_as("SELECT DISTINCT node, type FROM memories ORDER BY node, type")
      .fetch_all(&mut db)
      .await
      .unwrap();
  assert_eq!(types, [(false, "rule".to_owned()), (true, "situation".to_owned())]);
  let tied: Vec<String> = sqlx::query_scalar(
    "SELECT n.text FROM memory_links l JOIN memories n ON n.id = l.node_id WHERE l.relation = 'calls'",
  )
  .fetch_all(&mut db)
  .await
  .unwrap();
  assert_eq!(tied, ["a cart arrives"]);
}
