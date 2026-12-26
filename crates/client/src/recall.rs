//! A turn's recall and a session's fold, what an injection comes to, and what a brain learns, consolidates and
//! compares (docs/design.md in the brain's repository).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::wire::Labels;
use crate::{Memory, Schedule, Standing, SubjectKey};
use crate::{NodeRef, NodeWant};

/// A turn, as recall reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecallAsk {
  /// The room the turn is in.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub room: Option<SubjectKey>,
  /// Everyone who spoke this turn.
  #[serde(default)]
  pub speakers: Vec<SubjectKey>,
  /// The words of the turn.
  #[serde(default)]
  pub words: String,
  /// What the situation is about beside the room and the speakers, such as its item and its repository.
  #[serde(default)]
  pub subjects: Vec<SubjectKey>,
  /// Phrases naming what is being done, each matched to the concept a learning keyed by the same stems.
  #[serde(default)]
  pub concepts: Vec<String>,
  /// The session the block goes to, whose marks and opening moment narrow it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub session_key: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub session_opened_at: Option<i64>,
  /// The brain's own budget where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub budget_tokens: Option<i64>,
  /// Whether the hand-out is recorded as uses and marks; true where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub record: Option<bool>,
  /// Whether the ask is a step of a turn under way: the searched part alone, less the rows the session was
  /// handed, ending none; false where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub step: Option<bool>,
  /// Instructions alone, or everything but them; both where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub only: Option<Only>,
  /// Whether the answer says how each row came and which the budget left out; with `record` false alone.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub explain: Option<bool>,
  /// Whether the words are a message someone sent or a step of work under way, which the reading that follows
  /// the answer is told; a step where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub moment: Option<Moment>,
}

/// What a recall's words are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Moment {
  Message,
  Step,
}

/// Which half of a recall an ask takes: the instructions (what a holder left, rules and situation rows), or
/// everything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Only {
  Instructions,
  Memories,
}

/// How a row came to a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Trail {
  pub memory_id: i64,
  /// The steps from a matched node or named subject; null where none leads to the row.
  pub hops: Option<i64>,
  /// The matched nodes and named subjects it came by, then the matters crossed to it.
  pub through: Vec<NodeRef>,
}

/// What an explained recall says beside its block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Explained {
  /// The trail of each row chosen, in the order chosen.
  pub chosen: Vec<Trail>,
  /// The trail of each row the budget left out.
  pub left_out: Vec<Trail>,
}

/// Which part of the block a memory was chosen for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RecallPart {
  /// Stands on every turn of the room.
  Core,
  /// Chosen by score.
  Searched,
}

/// One memory recall chose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecallChoice {
  pub memory_id: i64,
  #[serde(rename = "type")]
  pub kind: String,
  pub part: RecallPart,
  /// Its relevance to the turn's words.
  pub score: f64,
  /// Its cosine with the turn's words embedded, where it was among the rows nearest them; null elsewhere.
  #[serde(default)]
  pub vector_similarity: Option<f64>,
  /// Its ACT-R activation, by which the searched part is ordered and thresholded; null for a core row and
  /// for a row the walk from the turn's cues does not reach.
  #[serde(default)]
  pub activation: Option<f64>,
  /// The score the reranker gave it; null where it was not reranked.
  #[serde(default)]
  pub rerank_score: Option<f64>,
  /// Owed to a named subject, so handed out whatever its activation and the budget say.
  #[serde(default)]
  pub must: bool,
  /// Handed to this session before in this version, so the block carries its mark and not its text.
  pub marked: bool,
  /// Picked by the reading that followed an earlier ask of the session, or, of an explained ask, this one.
  #[serde(default)]
  pub read: bool,
  pub token_count: i64,
}

/// What a turn is handed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Recall {
  pub block: String,
  pub chosen: Vec<RecallChoice>,
  pub token_count: i64,
  pub budget_tokens: i64,
  /// The sum of the importance of the brain's unconsolidated episodes.
  pub unconsolidated_importance: i64,
  /// Whether that sum has reached the brain's threshold, so a consolidation is due.
  pub consolidation_due: bool,
  /// The rows chosen that this turn may have ended, tied as ending to a node it matched; recall closes none.
  #[serde(default)]
  pub ending: Vec<i64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub explain: Option<Explained>,
}

/// A session folded or handed off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Fold {
  pub session_key: String,
}

/// What a fold came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Folded {
  /// The marks cleared for the session.
  pub cleared_count: i64,
}

/// Which layers a persona rendering takes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PersonaQuery {
  /// Comma-separated layer names; every persona piece where none is given.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub layers: Option<String>,
}

/// Which room's rows the reading of the people takes in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PeopleQuery {
  /// A room's key, whose rows are taken in beside those about no room; the latter alone where none is given.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub room: Option<String>,
}

/// A person as an agent may call them in a room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AddressedPerson {
  /// The person's own key.
  pub key: String,
  /// The names words may call the person by.
  pub names: Vec<String>,
  /// The `name` rows that say what the person is called and how they are spoken to; none for a person known
  /// by name alone.
  pub lines: Vec<AddressLine>,
}

/// One `name` row saying how a person is addressed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AddressLine {
  pub id: i64,
  pub text: String,
}

/// Which room a subject's sheet takes in, and how many of its lines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SheetQuery {
  /// A subject of type `room`, whose names and facts about the subject the sheet takes in beside those about
  /// no room.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub room_id: Option<i64>,
  /// Every name and the first that many facts alone, at least one; the whole sheet where none is given.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// What an injection came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Injected {
  pub subjects_added: i64,
  pub layers_added: i64,
  pub memories_added: i64,
  pub memories_superseded: i64,
  /// Rows left out so that no order is revived or closed by a hold and nothing but an order is held back: a pending
  /// row of a live row's key, a row worded as an order this brain holds back, and a row that would be held back and is
  /// no `rule` or `situation`.
  #[serde(default)]
  pub memories_passed_over: i64,
}

/// The weight of each signal in the score of a row found by an ask that has a vector (docs/design.md,
/// 「Recall」).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ScoreWeights {
  pub constant: f64,
  /// Of the row's cosine with the words.
  pub cosine: f64,
  /// Of the reranker's score.
  pub rerank: f64,
  /// Of a row about a speaker.
  pub speaker: f64,
  /// Of a row bound to other rooms than the turn's.
  pub other_room: f64,
  /// Of a row of a repository the turn names.
  pub repository: f64,
  /// Of a row bound to other repositories.
  pub other_repository: f64,
  /// Of the importance over ten.
  pub importance: f64,
  /// Of the natural log of one more than the days since the row was written.
  pub age: f64,
  /// Of a past need of the row by a like ask.
  pub needed: f64,
  /// Of a past ask like this one having no need of it.
  pub passed: f64,
}

/// The rules, key by key as the configuration writes them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "snake_case")]
pub struct Rules {
  /// The token budget of a recall block where the ask names none.
  pub budget_tokens: i64,
  /// The share of the budget the searched part may take whatever the core and the owed rows spent, from 0 to 1.
  pub searched_share: f64,
  /// Of an ask whose words have a vector: the rows nearest them in meaning that may be scored, and as many
  /// nearest their last pieces.
  pub recall_nearest: i64,
  /// Of such an ask: the most rows scored, and given the reranker.
  pub score_candidates: i64,
  /// Of such an ask: the score a row of the searched part has at least.
  pub recall_floor: f64,
  /// Of such an ask: the most rows of the searched part.
  pub recall_rows: i64,
  /// The score's weights where the reranker scored the rows.
  pub score_reranked: ScoreWeights,
  /// The score's weights where it did not.
  pub score_unranked: ScoreWeights,
  /// Of an ask with a vector: the most rows, first by score, the reading that follows the answer judges where
  /// no other ask waits in line as it begins.
  pub read_rows_quiet: i64,
  /// The same where another ask waits.
  pub read_rows_busy: i64,
  /// The most rows of one question of that reading, its questions asked at once.
  pub read_batch: i64,
  /// The most characters of a row's text a question carries.
  pub read_chars: i64,
  /// The most an explained ask's reading is waited for, in milliseconds.
  pub read_ms: i64,
  /// The most asks read at once; an ask past them waits in line.
  pub reads_at_once: i64,
  /// The most asks in line, the oldest past it given up.
  #[serde(skip_serializing)]
  pub reads_waiting: i64,
  /// How long, in milliseconds, an ask may wait in line and still be read.
  #[serde(skip_serializing)]
  pub read_keep_ms: i64,
  /// The most one question of a reading from the line is waited for, in milliseconds.
  #[serde(skip_serializing)]
  pub read_wait_ms: i64,
  /// How long, in milliseconds, after a question failed it is asked again.
  #[serde(skip_serializing)]
  pub read_retry_ms: i64,
  /// For how long, in milliseconds, an ask of the same words and subjects takes a whole reading's result.
  pub read_reuse_ms: i64,
  /// The newest asks read, of each brain, whose vectors are held for the asks like them.
  pub asks_kept: i64,
  /// The newest asks a check verified rows of, of each brain, held beside those.
  #[serde(skip_serializing)]
  pub checks_kept: i64,
  /// The cosine with a past ask from which what it needed, and had no need of, counts for or against a row.
  pub past_floor: f64,
  /// What a likeness past `past_floor` is multiplied by before its weight.
  pub past_scale: f64,
  /// The cosine with a past ask from which a row it needed is brought to be scored with the rows near the words.
  pub past_close: f64,
  /// The most past asks one tending checks, the newest of those not yet checked.
  pub check_asks: i64,
  /// The rows nearest a checked ask's words, under each way of embedding them, that are put to the model.
  pub check_nearest: i64,
  /// The cosine of two nodes' phrasings from which a tending asks whether they are one.
  pub node_merge_similarity: f64,
  /// The time a recall keeps to, in milliseconds: the reranker is waited for only within what is left of it.
  pub recall_ms: i64,
  /// BM25's `k1`: how far a matched stem's weight saturates with a row's length in recall's relevance.
  pub bm25_k1: f64,
  /// BM25's `b`: how much a row's length relative to the brain's mean weighs on a matched stem.
  pub bm25_b: f64,
  /// How many rows nearest a search's words in meaning join its candidates.
  pub vector_candidates: i64,
  /// The rank offset `k` of Reciprocal Rank Fusion.
  pub rrf_k: f64,
  /// The share of recall's walk that restarts at the turn's seeds at each step, above 0 and at most 1.
  pub ppr_restart: f64,
  /// The residual per link below which recall's walk leaves a node unexpanded, above 0.
  pub ppr_epsilon: f64,
  /// ACT-R's decay `d`: how fast a use's part in a row's activation falls with its age in days.
  pub actr_decay: f64,
  /// The activation a row of the searched part has at least.
  pub actr_threshold: f64,
  /// The most rows past the threshold, the first of their order, the reranker is given.
  pub rerank_candidates: i64,
  /// Of an ask with a vector: the most rows, first by score, the reranker is asked about within the recall.
  #[serde(skip_serializing)]
  pub rank_rows: i64,
  /// The most rows of one ask of the reranker, the asks made one after another.
  #[serde(skip_serializing)]
  pub rank_turn: i64,
  /// The least drop between two neighbouring scores of the reranker at which the searched part is cut.
  pub rerank_cliff: f64,
  /// The weight, lambda, recall's selection gives a row's relevance against its overlap with the rows already in.
  pub mmr_lambda: f64,
  /// The most facts of one speaker's sheet the core of a block carries; the rest reach a turn only through
  /// the searched part.
  pub core_fact_cap: i64,
  /// How many moments of use a row keeps, its newest.
  pub hit_times_kept: i64,
  /// The span of one session, in milliseconds: the window around a tag in the consolidation order.
  pub same_session_ms: i64,
  /// The most misses of its searches by words a brain keeps, the newest.
  pub misses_kept: i64,
  /// How many days the times of a recall are kept. This and the other numbers `/health` leaves out: a client of
  /// an earlier release refuses a key it does not know.
  #[serde(skip_serializing)]
  pub recall_times_days: i64,
  /// How long before `recall_ms` the waits for the words' vector and the reranker end, in milliseconds.
  #[serde(skip_serializing)]
  pub answer_reserve_ms: i64,
  /// How long before `recall_ms` a recall with no answer yet begins a short one, in milliseconds.
  #[serde(skip_serializing)]
  pub short_before_ms: i64,
  /// How long before `recall_ms` what a recall has is sent, in milliseconds.
  #[serde(skip_serializing)]
  pub answer_before_ms: i64,
  /// For how long after a version was superseded a reading says what the previous value was.
  pub previous_value_days: i64,
  /// The cosine at which a node's words and another's are near enough to be asked about before a second node is
  /// made.
  pub node_similarity: f64,
  /// The cosine at which a turn's piece and a node's phrasing match, so the rows tied to the node are reached.
  pub node_match: f64,
  /// The lower cosine at which an instruction tied to the node attaches.
  pub node_instruction: f64,
  /// How many steps recall crosses from a matched row to rows sharing a matter with it.
  pub node_hops: i64,
  /// The share of the brain's live rows above which a stem, held by more than three, is a common one.
  pub common_stem_share: f64,
  /// The importance at which an unconsolidated episode tags its room's episodes written around it.
  pub tag_importance: i64,
  /// The sum of importance of unconsolidated episodes that triggers a consolidation.
  pub consolidation_threshold: i64,
  /// How many days a live rumor stands neither used nor written before its rank in recall fades.
  pub rumor_fade_days: i64,
  /// The weight whose natural log is added to a faded rumor's activation.
  pub rumor_fade_weight: f64,
  /// The cosine at which two live rows about one subject are a duplicate candidate.
  pub duplicate_similarity: f64,
  /// The Jaccard overlap of their stems at which two live rows about one subject are a duplicate candidate.
  pub duplicate_word_share: f64,
  /// The newest rows of one subject compared for duplicate candidates.
  pub duplicate_rows_per_subject: i64,
  /// The cosine at which two of the owner's orders about one person or room may contradict each other. The
  /// health answer leaves it and the next one out: a client from before them refuses a rule it does not know.
  #[serde(skip_serializing)]
  pub conflict_similarity: f64,
  /// The Jaccard overlap of their stems at which two of the owner's orders about one person or room may
  /// contradict each other.
  #[serde(skip_serializing)]
  pub conflict_word_share: f64,
}

impl Default for Rules {
  fn default() -> Self {
    Self {
      budget_tokens: 1_800,
      searched_share: 1.0 / 3.0,
      recall_nearest: 100,
      score_candidates: 100,
      recall_floor: -2.0,
      recall_rows: 10,
      score_reranked: ScoreWeights {
        constant: -2.593,
        cosine: 2.802,
        rerank: 0.359,
        speaker: 0.509,
        other_room: -1.070,
        repository: 0.422,
        other_repository: -0.617,
        importance: 2.113,
        age: -0.483,
        needed: 1.259,
        passed: -0.631,
      },
      score_unranked: ScoreWeights {
        constant: -7.633,
        cosine: 9.409,
        rerank: 0.0,
        speaker: 0.510,
        other_room: -0.979,
        repository: 1.030,
        other_repository: -0.436,
        importance: 1.614,
        age: -0.486,
        needed: 1.346,
        passed: -0.613,
      },
      read_rows_quiet: 50,
      read_rows_busy: 40,
      read_batch: 5,
      read_chars: 320,
      read_ms: 20_000,
      reads_at_once: 8,
      reads_waiting: 3_000,
      read_keep_ms: 12 * 60 * 60 * 1_000,
      read_wait_ms: 900_000,
      read_retry_ms: 2_000,
      read_reuse_ms: 24 * 60 * 60 * 1_000,
      asks_kept: 5_000,
      checks_kept: 1_000,
      past_floor: 0.45,
      past_scale: 5.0,
      past_close: 0.75,
      check_asks: 150,
      check_nearest: 110,
      node_merge_similarity: 0.85,
      recall_ms: 1_000,
      bm25_k1: 1.2,
      bm25_b: 0.75,
      vector_candidates: 40,
      rrf_k: 60.0,
      ppr_restart: 0.5,
      ppr_epsilon: 1e-4,
      actr_decay: 0.5,
      actr_threshold: 0.0,
      rerank_candidates: 40,
      rank_rows: 48,
      rank_turn: 8,
      rerank_cliff: 0.3,
      mmr_lambda: 0.7,
      core_fact_cap: 8,
      hit_times_kept: 64,
      same_session_ms: 60 * 60 * 1_000,
      misses_kept: 5_000,
      recall_times_days: 30,
      answer_reserve_ms: 300,
      short_before_ms: 150,
      answer_before_ms: 50,
      previous_value_days: 30,
      node_similarity: 0.8,
      node_match: 0.66,
      node_instruction: 0.52,
      node_hops: 2,
      common_stem_share: 0.05,
      tag_importance: 8,
      consolidation_threshold: 150,
      rumor_fade_days: 30,
      rumor_fade_weight: 0.5,
      duplicate_similarity: 0.88,
      duplicate_word_share: 0.6,
      duplicate_rows_per_subject: 400,
      conflict_similarity: 0.55,
      conflict_word_share: 0.2,
    }
  }
}

/// Where a learning came from, which decides whether it stands as a fact on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
  /// The person said it about themselves.
  Own,
  /// The owner stated or instructed it.
  Owner,
  /// Someone said it about someone else.
  Told,
  /// The agent concluded it.
  Inferred,
}

impl Source {
  /// Whether a learning from this source is heard rather than known: written as a rumor, closing nothing.
  pub fn is_heard(self) -> bool {
    matches!(self, Self::Told | Self::Inferred)
  }
}

/// One thing the agent learned, with its judgement against the live memories like it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Learning {
  #[serde(rename = "type")]
  pub kind: String,
  pub text: String,
  #[serde(default)]
  pub subjects: Vec<SubjectKey>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub importance: Option<i64>,
  pub source: Source,
  /// Live memories this merely repeats: confirmed, and nothing written where nothing else is judged.
  #[serde(default)]
  pub confirms: Vec<i64>,
  /// The live memory this says more fully: a new version of it is written.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub strengthens: Option<i64>,
  /// Live memories this contradicts: closed before the new row is written, unless the source is heard.
  #[serde(default)]
  pub replaces: Vec<i64>,
  /// The episodes this rests on, linked as subjects of type `episode`.
  #[serde(default)]
  pub grounds: Vec<i64>,
  /// What it is about, a phrase each, tied to the matter node of that phrase; a strengthening that names none
  /// keeps those its row carried.
  #[serde(default)]
  pub concepts: Vec<String>,
  /// When it began holding; now where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub valid_from: Option<i64>,
  /// The promise the memory written makes.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub schedule: Option<Schedule>,
  /// The situations that bring it to mind.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub situations: Vec<NodeWant>,
  /// The matters that bring it to mind, beside those `concepts` names.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub matters: Vec<NodeWant>,
  /// The situations whose coming about ends it.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub ends: Vec<NodeWant>,
  /// The session writing it, for which the row written is marked as handed out.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub session_key: Option<String>,
  /// The words a later turn needing the row written is expected to say, asked of the brain at once.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub probe: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub key: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub layer_id: Option<i64>,
  pub actor_name: String,
  #[serde(default)]
  pub labels: Labels,
  /// In an org brain, whether no lower unit overrides its topic; false where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub locked: Option<bool>,
  /// In an org brain, whether it is kept from a room where someone outside the company sits; true where none
  /// is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub internal_only: Option<bool>,
  /// In an org brain, whether it is a memory about a person that may be known inside the organisation; false
  /// where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub shared: Option<bool>,
  /// Who writes into an org brain; `member` where none is given.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub standing: Option<Standing>,
  /// Whether the row written, a strengthening's new version too, may not be overwritten; false where none is
  /// given. In an org brain a head alone fixes a row.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub fixed: Option<bool>,
}

/// What a learning came to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Learned {
  pub confirmed_count: i64,
  pub invalidated_ids: Vec<i64>,
  /// The version written, as a first version or over the memory strengthened; null where only confirmed.
  pub written: Option<Memory>,
  /// Whether the row written is a new version of an existing memory.
  pub versioned: bool,
  /// What the learning's probe came to; null where it asked none or wrote no row.
  #[serde(default)]
  pub probe: Option<Probed>,
  /// The live orders on the topic of the one the owner gave, about the same person or room, closest first;
  /// empty for any other learning.
  #[serde(default)]
  pub related_orders: Vec<Order>,
}

/// An order with when it was first given and how it was worded, across its versions and the orders merged
/// into it: a version that words it otherwise is written later than the order was given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Order {
  #[serde(flatten)]
  pub memory: Memory,
  /// When its first wording began to hold.
  pub given_at: i64,
  /// Its wordings, oldest first: the first and the newest nine of the others.
  pub wordings: Vec<Wording>,
}

/// One wording of an order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Wording {
  /// When it began to hold, as its writer gave it.
  pub at: i64,
  /// When this brain wrote it down; later than `at` where its writer dated it back or a brain file brought it.
  pub written_at: i64,
  pub text: String,
}

/// Whether a probe's words bring up the row a learning wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Probed {
  pub found: bool,
  /// Its place among the rows the probe's recall chose, from one; null where not found.
  pub rank: Option<i64>,
  /// Why the probe could not be asked, the row standing as written; absent where it was.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub error: Option<String>,
}

/// A candidate memory, whose likes the write judgement reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SimilarAsk {
  pub text: String,
  #[serde(default)]
  pub subjects: Vec<SubjectKey>,
  /// Ten where none is given, at most fifty.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
  /// A moment: the rows that held then, in place of the live ones.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub as_of: Option<i64>,
}

/// A candidate asked against the memories another agent's brain shares.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharedSimilarAsk {
  #[serde(flatten)]
  pub ask: SimilarAsk,
  /// The room's key, none for an ask in no room.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub room: Option<String>,
}

/// A turn asked of the memories another agent's brain shares.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharedRecallAsk {
  #[serde(flatten)]
  pub ask: RecallAsk,
  /// The brain of the agent whose turn it is, under which the session's hand-outs are marked.
  pub reader_brain_id: i64,
}

/// Which episodes a consolidation reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnconsolidatedQuery {
  /// Sixty where none is given, at most five hundred.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// An unconsolidated episode as a consolidation reads it: the memory, and why it stands where it does in the
/// order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnconsolidatedEpisode {
  #[serde(flatten)]
  pub memory: Memory,
  /// The expected value of consolidating it: gain × (1 + need).
  pub priority: f64,
  /// Its importance × (1 + its novelty against the live rows about its subjects).
  pub gain: f64,
  /// The sum over its subjects of ln(1 + the use of the live rows about that subject).
  pub need: f64,
  /// The tag it is read out after, or null where it stands at its own place.
  pub tagged_by: Option<i64>,
}

/// An ask by words that answered no row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchMiss {
  pub id: i64,
  pub brain_id: i64,
  pub at: i64,
  /// Which ask it was: `recall`, `similar` or `memories`.
  pub route: String,
  /// The words as asked.
  pub words: String,
  /// The stems the words became.
  pub stems: Vec<String>,
}

/// Which of a brain's misses to read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MissesQuery {
  /// The last id seen; the page continues past it, older.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// A brain's count of its asks by words and of those that found nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchCount {
  pub brain_id: i64,
  pub asks: i64,
  pub misses: i64,
}

/// Whether a consolidation is due, as a recall says it, read alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsolidationState {
  /// The sum of the importance of the brain's unconsolidated episodes.
  pub unconsolidated_importance: i64,
  /// How many unconsolidated episodes the brain holds.
  pub unconsolidated_count: i64,
  /// The sum at which a consolidation is due: the rules' consolidation threshold.
  pub threshold: i64,
  /// Whether the sum has reached the threshold.
  pub consolidation_due: bool,
  /// How many rows of the brain were written after the moment asked as `since`; absent where none was asked.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub written_since: Option<i64>,
}

/// What a reading of the consolidation state is asked with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsolidationQuery {
  /// A moment, in epoch milliseconds: the answer also counts the rows written after it.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub since: Option<i64>,
}

/// Which duplicate candidates a reading answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DuplicatesQuery {
  /// Fifty where none is given, at most five hundred.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
}

/// Which order conflict candidates a reading answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConflictsQuery {
  /// Fifty where none is given, at most five hundred.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<i64>,
  /// The pairs settled so, both orders live, in place of those still to judge.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub verdict: Option<OrderVerdict>,
}

/// Pairs of rows a reader judged to say two different things, so no later reading offers them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PairsApart {
  /// Each pair as its two memory ids.
  pub pairs: Vec<[i64; 2]>,
}

/// Two of the owner's live orders about one person or room that may contradict each other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConflictCandidate {
  /// The order given first.
  pub first: Order,
  pub second: Order,
  /// The people and rooms the two share.
  pub subject_ids: Vec<i64>,
  /// Their vectors' cosine; null where either holds no vector of the current model.
  pub vector_similarity: Option<f64>,
  /// The Jaccard overlap of their stems.
  pub word_share: f64,
  /// Whether the owner was told of the pair and one of the two has since been approved, unfixed, worded anew or
  /// replaced.
  #[serde(default)]
  pub reopened: bool,
}

/// What two orders that may contradict each other were judged to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OrderVerdict {
  /// Both can be kept.
  Together,
  /// They contradict each other, and their owner was told.
  Told,
}

impl OrderVerdict {
  pub fn named(name: &str) -> Option<Self> {
    [Self::Together, Self::Told].into_iter().find(|verdict| verdict.name() == name)
  }

  pub fn name(self) -> &'static str {
    match self {
      Self::Together => "together",
      Self::Told => "told",
    }
  }
}

/// Pairs of orders judged alike, so that no later reading offers them while neither order changes. `told` is taken
/// only of a pair both live, with an order held back or fixed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConflictsSettled {
  /// Each pair as its two memory ids.
  pub pairs: Vec<[i64; 2]>,
  pub verdict: OrderVerdict,
}

/// A pair of live rows about one subject that may say one thing, with why it stands as a candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateCandidate {
  /// The older row.
  pub first: Memory,
  /// The newer row.
  pub second: Memory,
  /// The subjects the two share.
  pub subject_ids: Vec<i64>,
  /// Their vectors' cosine; null where either holds no vector of the current model.
  pub vector_similarity: Option<f64>,
  /// The Jaccard overlap of their stems.
  pub word_share: f64,
  /// Whether a tending left the pair for the agent to judge.
  #[serde(default)]
  pub open: bool,
}

/// Episodes a consolidation read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Consolidated {
  pub episode_ids: Vec<i64>,
}
