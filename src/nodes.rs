//! The move of standing memories onto nodes (docs/design.md, 「Moving memories onto nodes」): the classifier asked
//! twenty rows at a time for the situations, matters and people each is about, and its answers kept in a
//! proposal file, a line each, that `apply` reads. Nothing is written to the store here. The administrator's
//! command; the service never runs it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use bmo_brain_client::HttpClient;
use futures_util::StreamExt;
use regex::Regex;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::base::ClassifierConfig;
use crate::gateway;
use crate::naming;
use crate::store::Store;
use crate::store::moves::{Movable, Proposal, ProposedNode, ProposedRow, ProposedSame};

const SITUATION: &str = "situation";
const MATTER: &str = "matter";

/// The situation of a row whose note names a topic and no situation: its matter is what brings it.
const TOPIC: &str = "s0";
const TOPIC_WORDS: &str = "A particular topic comes up.";

/// The rows of one ask.
const BATCH: usize = 20;
/// The answer's ceiling, well over what twenty rows take.
const ANSWER_TOKENS: i64 = 12_000;
const PATIENCE: Duration = Duration::from_secs(900);
/// The most situations a brain's vocabulary is brought down to.
const FRAMES_MOST: usize = 60;
/// The candidate frames one consolidating ask reads.
const FRAMES_READ: usize = 200;
/// The matters each row puts forward, and the most one ask offers.
const MATTERS_EACH: usize = 4;
const MATTERS_OFFERED: usize = 60;
/// The most characters of a memory an ask carries.
const TEXT_SHOWN: usize = 700;
/// The most characters of a note asked for a standing wish, which may stand late among other things.
const WISH_SHOWN: usize = 1500;

static ITEM: LazyLock<Regex> =
  LazyLock::new(|| Regex::new(r"(?i)\b(?:job|item)\s?#(\d{1,6})\b").expect("the pattern reads"));

const FRAMES: &str = "An AI agent keeps memories, each with a note of when it is needed. Name the broad \
situations those notes happen in. A situation is one general frame such as 'Someone asks me to do something', \
'I report that work has ended' or 'I am about to change code'. It names no person, no product, no thing and no \
topic: who and what are kept apart. Reuse a frame already listed where it fits and do not list it again; add a \
new one only where none does. Answer JSON: {\"frames\": [\"...\"]}, new frames only, in English.";

const CONSOLIDATE: &str = "Below are candidate situation frames of an AI agent's memory. Bring them down to a \
short list of distinct, general frames: merge those that mean nearly the same, generalise those that name a \
person, product, thing or topic, and drop none of their meaning. Answer JSON: {\"frames\": [{\"text\": \"one \
English sentence\", \"phrasings\": [\"short ways the situation is said or happens, 2 in English and 3 in \
Korean, as a person would type them in a chat\"]}]}.";

const ROWS: &str = "You tie each memory of an AI agent to small nodes, so that it comes to mind when one of \
them does. The memory's words are never changed.\n\
- situations: the listed frames in which the memory is NEEDED, by id, none to two. A memory that says when it \
is needed, a rule, or an instruction gets at least one. A plain fact, record or piece of knowledge gets none \
unless it tells how to act in a situation.\n\
- matters: what the memory is about, none to two: a project, product, service, repository, subject area or kind \
of work, as a short noun phrase. Keep it coarse, so that dozens of memories share it: the system, not one of its \
features, bugs or events. Reuse an offered matter by id wherever it covers the memory; name a new one in \
new_matters only where none does, and give it an id n1, n2... Never a person, a room, you yourself or a \
sentence. A note of when a memory is needed that only names a topic gives that topic as a matter.\n\
- ends: only for a memory of something still open (a promise, a follow-up, a state, a plan): the frames whose \
coming about ends it. Usually none.\n\
- always: true only for an instruction that must be followed on every turn whatever it is about (how to speak, \
what never to do). When the instruction is about a topic or a situation, false.\n\
- people: ids of offered people the memory is about or whose asking it waits on. Only offered ids.\n\
- type: only where the row asks for it: \"rule\" (something to do or not to do, and any row holding a standing \
wish of a person or a room among other things: how someone is addressed, how or where to report, which room to \
name), \"state\" (how things stand now, which will change, and no such wish) or \"fact\".\n\
Answer JSON: {\"new_matters\": [{\"id\": \"n1\", \"text\": \"English noun phrase\", \"phrasings\": [\"2 to 4 \
short ways to say it, in English and Korean\"]}], \"rows\": [{\"id\": 123, \"situations\": [\"s1\"], \
\"matters\": [\"m2\"], \"ends\": [], \"always\": false, \"people\": [], \"type\": null}]}. One entry in rows for \
every memory given.";

const WISH: &str = "Each row below is a note an AI agent keeps about how things stand. Some notes also hold a \
standing wish of a person or a room that the agent must keep following in later turns: how someone is to be \
addressed, how long or in what form to answer, how or where to report, what not to do there. A record of what \
was done, open work, numbers or a one-time order is no standing wish. Answer JSON: {\"standing\": [ids of the \
rows that hold a standing wish]}.";

const SAME: &str = "Each pair below holds two memories an AI agent keeps. Answer which pairs say the same thing: \
each says everything the other says, with the same people, numbers, dates and outcome. A pair where one adds a \
detail, is newer about a changed thing, or is about another case is not the same. When in doubt, not the same. \
Answer JSON: {\"same\": [indexes of the pairs that are the same]}.";

/// One line of a proposal file.
#[derive(Serialize, Deserialize)]
#[serde(tag = "line", rename_all = "lowercase")]
enum Line {
  Run {
    run: String,
  },
  /// The frames one ask named for these rows' conditions.
  Found {
    brain: i64,
    ids: Vec<i64>,
    frames: Vec<String>,
  },
  Node(ProposedNode),
  /// The brain's situations are settled.
  Framed {
    brain: i64,
  },
  Row(ProposedRow),
  /// Pairs one ask compared, and which it judged the same.
  Compared {
    brain: i64,
    pairs: Vec<(i64, i64)>,
    same: Vec<(i64, i64)>,
  },
  Same(ProposedSame),
  Paired {
    brain: i64,
  },
}

/// A proposal file: what it holds, and the end it is appended at.
struct Journal {
  file: File,
  lines: Vec<Line>,
}

/// The lines of a proposal's text and the bytes of it that are whole lines.
fn read_lines(text: &str) -> Result<(Vec<Line>, usize), String> {
  let whole = text.rfind('\n').map_or(0, |at| at + 1);
  let lines = text[..whole]
    .lines()
    .filter(|line| !line.trim().is_empty())
    .map(|line| serde_json::from_str(line).map_err(|why| format!("a line does not read: {why}")))
    .collect::<Result<Vec<Line>, String>>()?;
  Ok((lines, whole))
}

impl Journal {
  /// The file opened where a run stopped, a torn last line cut off.
  fn open(path: &Path) -> Result<Self, String> {
    let failed = |why: std::io::Error| format!("{}: {why}", path.display());
    let text = match std::fs::read_to_string(path) {
      Ok(text) => text,
      Err(why) if why.kind() == std::io::ErrorKind::NotFound => String::new(),
      Err(why) => return Err(failed(why)),
    };
    let (lines, whole) = read_lines(&text)?;
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path).map_err(failed)?;
    file.set_len(whole as u64).map_err(failed)?;
    Ok(Self { file, lines })
  }

  /// Lines written together, so a run cut off keeps all of one ask's answer or a torn end.
  fn write(&mut self, lines: Vec<Line>) -> Result<(), String> {
    let mut out = String::new();
    for line in &lines {
      out.push_str(&serde_json::to_string(line).map_err(|why| why.to_string())?);
      out.push('\n');
    }
    self.file.write_all(out.as_bytes()).map_err(|why| format!("the proposal: {why}"))?;
    self.lines.extend(lines);
    Ok(())
  }

  fn nodes(&self, brain: i64) -> impl Iterator<Item = &ProposedNode> {
    self.lines.iter().filter_map(move |line| match line {
      Line::Node(node) if node.brain == brain => Some(node),
      _ => None,
    })
  }
}

/// What a proposal file holds for `apply`, with its run's name.
pub fn read_proposal(path: &Path) -> Result<(String, Proposal), String> {
  let text = std::fs::read_to_string(path).map_err(|why| format!("{}: {why}", path.display()))?;
  let (lines, _) = read_lines(&text)?;
  let mut run = None;
  let mut proposal = Proposal::default();
  for line in lines {
    match line {
      Line::Run { run: name } => run = Some(name),
      Line::Node(node) => proposal.nodes.push(node),
      Line::Row(row) => proposal.rows.push(row),
      Line::Same(same) => proposal.same.push(same),
      _ => {}
    }
  }
  let run = run.ok_or_else(|| format!("{}: names no run", path.display()))?;
  Ok((run, proposal))
}

struct Model<'a> {
  http: HttpClient,
  config: &'a ClassifierConfig,
}

/// An answer's JSON, out of a code fence where it stands in one.
fn unfenced(content: &str) -> &str {
  let content = content.trim();
  match (content.find('{'), content.rfind('}')) {
    (Some(start), Some(end)) if start < end => &content[start..=end],
    _ => content,
  }
}

impl Model<'_> {
  async fn ask<T: DeserializeOwned>(&self, system: &str, words: &str) -> Result<T, String> {
    let config = self.config;
    let address = gateway::address(&config.address, "/v1/chat/completions");
    let ask = json!({
      "model": config.model,
      "messages": [{ "role": "system", "content": system }, { "role": "user", "content": words }],
      "max_tokens": config.max_tokens.max(ANSWER_TOKENS),
      "temperature": 0,
      "response_format": { "type": "json_object" },
      "chat_template_kwargs": { "enable_thinking": false },
    });
    let answer =
      gateway::post(&self.http, &address, config.unit_key.as_deref(), &config.key_file, None, &ask).await?;
    let status = answer.status();
    if !status.is_success() {
      let said = answer.text().await.unwrap_or_default();
      return Err(gateway::refusal(&address, status, gateway::sentence(&said).as_deref()));
    }
    let body: Value = answer
      .json()
      .await
      .map_err(|why| format!("{address}: the answer does not read: {why}"))?;
    if body["choices"][0]["finish_reason"] == "length" {
      return Err("the answer was cut at its ceiling".to_owned());
    }
    let content = body["choices"][0]["message"]["content"]
      .as_str()
      .ok_or_else(|| format!("{address}: the answer holds no message"))?;
    // Read as a value first, where a field a model wrote twice keeps its last instead of failing the answer.
    serde_json::from_str::<Value>(unfenced(content))
      .and_then(serde_json::from_value)
      .map_err(|why| format!("the answer is not the JSON asked: {why}"))
  }
}

#[derive(Deserialize)]
struct Frames {
  frames: Vec<String>,
}

#[derive(Deserialize)]
struct Settled {
  frames: Vec<Frame>,
}

#[derive(Deserialize)]
struct Frame {
  text: String,
  #[serde(default)]
  phrasings: Vec<String>,
}

#[derive(Deserialize)]
struct Answered {
  #[serde(default)]
  new_matters: Vec<NewMatter>,
  #[serde(default)]
  rows: Vec<Value>,
}

#[derive(Deserialize)]
struct NewMatter {
  id: String,
  text: String,
  #[serde(default)]
  phrasings: Vec<String>,
}

#[derive(Deserialize)]
struct Judged {
  id: i64,
  #[serde(default)]
  situations: Vec<String>,
  #[serde(default)]
  matters: Vec<String>,
  #[serde(default)]
  ends: Vec<String>,
  #[serde(default)]
  always: bool,
  #[serde(default)]
  people: Vec<String>,
  #[serde(default, rename = "type")]
  kind: Option<String>,
}

#[derive(Deserialize)]
struct Wishing {
  /// Each an id, which now and then comes back as a string.
  #[serde(default)]
  standing: Vec<Value>,
}

#[derive(Deserialize)]
struct Alike {
  #[serde(default)]
  same: Vec<usize>,
}

fn short(words: &str) -> String {
  words.chars().take(TEXT_SHOWN).collect::<String>().replace('\n', " ")
}

fn clipped(words: &str) -> Option<String> {
  let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
  (!words.is_empty()).then(|| words.chars().take(300).collect())
}

fn folded(words: &str) -> String {
  words.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn instruction(row: &Movable) -> bool {
  row.held || row.kind == "rule" || row.kind == SITUATION
}

/// The matters of a brain with the vector of each of their phrasings.
#[derive(Default)]
struct Matters {
  nodes: Vec<(ProposedNode, Vec<Vec<f32>>)>,
}

fn words_of(node: &ProposedNode) -> Vec<String> {
  std::iter::once(node.text.clone()).chain(node.phrasings.iter().cloned()).collect()
}

fn cosine(a: &[f32], b: &[f32]) -> f64 {
  let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
  let length = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
  let by = length(a) * length(b);
  if by > 0.0 { f64::from(dot / by) } else { 0.0 }
}

impl Matters {
  async fn add(&mut self, store: &Store, node: ProposedNode) -> Result<(), String> {
    let vectors = store.embed_texts(&words_of(&node)).await?;
    self.nodes.push((node, vectors));
    Ok(())
  }

  /// The matter that says these words already, or stands as near as two ways of saying one node.
  fn saying(&self, store: &Store, words: &[String], vectors: &[Vec<f32>]) -> Option<String> {
    let folded_words: Vec<String> = words.iter().map(|w| folded(w)).collect();
    let same = self
      .nodes
      .iter()
      .find(|(node, _)| words_of(node).iter().any(|w| folded_words.contains(&folded(w))));
    if let Some((node, _)) = same {
      return Some(node.name.clone());
    }
    let first = vectors.first()?;
    self
      .nodes
      .iter()
      .map(|(node, mine)| (node, mine.iter().map(|v| cosine(v, first)).fold(0.0, f64::max)))
      .filter(|(_, near)| *near >= store.rules.node_similarity)
      .max_by(|a, b| a.1.total_cmp(&b.1))
      .map(|(node, _)| node.name.clone())
  }

  /// The matters nearest any of these rows.
  fn offered(&self, store: &Store, ids: &[i64]) -> Vec<&ProposedNode> {
    let mut all = Vec::new();
    let mut span = Vec::with_capacity(self.nodes.len());
    for (_, vectors) in &self.nodes {
      span.push((all.len(), all.len() + vectors.len()));
      all.extend(vectors.iter().cloned());
    }
    let likeness = store.row_likeness(ids, &all);
    let mut best: BTreeMap<usize, f64> = BTreeMap::new();
    for like in likeness.values() {
      let mut near: Vec<(usize, f64)> = span
        .iter()
        .enumerate()
        .map(|(at, (from, to))| (at, like[*from..*to].iter().copied().fold(0.0, f64::max)))
        .collect();
      near.sort_by(|a, b| b.1.total_cmp(&a.1));
      for (at, score) in near.into_iter().take(MATTERS_EACH) {
        let held = best.entry(at).or_insert(score);
        *held = held.max(score);
      }
    }
    let mut ranked: Vec<(usize, f64)> = best.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranked.into_iter().take(MATTERS_OFFERED).map(|(at, _)| &self.nodes[at].0).collect()
  }
}

/// What a run of `propose` came to.
#[derive(Clone, Debug, Default)]
pub struct Came {
  pub situations: usize,
  pub matters: usize,
  pub rows: usize,
  /// Rows the classifier gave no answer that reads.
  pub unanswered: usize,
  /// Instructions given neither a situation nor every turn, so left as they stand.
  pub unframed: usize,
  pub pairs: usize,
  pub merges: usize,
  pub failures: Vec<String>,
}

struct Proposer<'a> {
  store: &'a Store,
  model: Model<'a>,
  journal: Journal,
  came: Came,
}

impl Proposer<'_> {
  fn concurrency(&self) -> usize {
    self.model.config.concurrency.max(1)
  }

  async fn brain(&mut self, brain: i64, rows: &[Movable], own: &[String]) -> Result<(), String> {
    // Read first, so a mistyped key stops the brain before anything is asked.
    let people = self.store.person_names(brain, own).await.map_err(|why| why.to_string())?;
    if people.self_unfound {
      eprintln!(
        "brain {brain}: no person was taken for the agent itself; name one with --self <person key>"
      );
    }
    self.frame(brain, rows).await?;
    self.judge(brain, rows, &people.names).await?;
    self.pair(brain, rows).await
  }

  /// The situations a brain's conditions happen in, settled once.
  async fn frame(&mut self, brain: i64, rows: &[Movable]) -> Result<(), String> {
    let settled = self
      .journal
      .lines
      .iter()
      .any(|line| matches!(line, Line::Framed { brain: b } if *b == brain));
    if settled {
      return Ok(());
    }
    let mut frames: Vec<String> = Vec::new();
    let mut read: HashSet<i64> = HashSet::new();
    for line in &self.journal.lines {
      if let Line::Found {
        brain: b,
        ids,
        frames: found,
      } = line
        && *b == brain
      {
        read.extend(ids);
        frames.extend(found.iter().cloned());
      }
    }
    let conditioned: Vec<&Movable> =
      rows.iter().filter(|row| row.condition.is_some() && !read.contains(&row.id)).collect();
    let batches: Vec<&[&Movable]> = conditioned.chunks(BATCH).collect();
    for window in batches.chunks(self.concurrency()) {
      let listed = frames.iter().take(FRAMES_READ).map(String::as_str).collect::<Vec<_>>().join("\n");
      let asks = window.iter().map(|batch| {
        let notes: String = batch
          .iter()
          .map(|row| format!("- {}\n", short(row.condition.as_deref().unwrap_or_default())))
          .collect();
        let words = format!("Listed frames:\n{listed}\n\nNotes:\n{notes}");
        let model = &self.model;
        async move { model.ask::<Frames>(FRAMES, &words).await }
      });
      let answers: Vec<_> = futures_util::stream::iter(asks).buffered(window.len()).collect().await;
      for (batch, answer) in window.iter().zip(answers) {
        match answer {
          Ok(answer) => {
            let mut new: Vec<String> = answer.frames.iter().filter_map(|f| clipped(f)).collect();
            new.retain(|one| !frames.iter().any(|held| folded(held) == folded(one)));
            frames.extend(new.iter().cloned());
            self.journal.write(vec![Line::Found {
              brain,
              ids: batch.iter().map(|row| row.id).collect(),
              frames: new,
            }])?;
          }
          Err(why) => self.came.failures.push(format!("brain {brain}: frames: {why}")),
        }
      }
      eprintln!("brain {brain}: {} frames found", frames.len());
    }
    self.settle(brain, frames).await
  }

  /// The candidate frames brought down to the brain's situations, those that stand in the store kept.
  async fn settle(&mut self, brain: i64, mut frames: Vec<String>) -> Result<(), String> {
    let standing = self.store.standing_nodes(brain).await.map_err(|why| why.to_string())?;
    let standing: Vec<&ProposedNode> = standing.iter().filter(|node| node.kind == SITUATION).collect();
    let mut settled: Vec<Frame> = Vec::new();
    while !frames.is_empty() {
      let mut next = Vec::new();
      let chunks = frames.chunks(FRAMES_READ).count();
      for chunk in frames.chunks(FRAMES_READ) {
        let most = (FRAMES_MOST / chunks).max(10);
        let words = format!(
          "At most {most} frames. Frames already standing, which you do not repeat:\n{}\n\nCandidates:\n{}",
          standing.iter().map(|node| node.text.as_str()).collect::<Vec<_>>().join("\n"),
          chunk.join("\n")
        );
        let answer: Settled = self.model.ask(CONSOLIDATE, &words).await?;
        next.extend(answer.frames);
      }
      if chunks == 1 {
        settled = next;
        break;
      }
      if next.len() >= frames.len() {
        return Err(format!("brain {brain}: {} candidate frames were not brought down", frames.len()));
      }
      frames = next.into_iter().map(|frame| frame.text).collect();
    }
    let mut lines: Vec<Line> = standing.iter().map(|node| Line::Node((*node).clone())).collect();
    if !standing.iter().any(|node| node.text == TOPIC_WORDS) {
      lines.push(Line::Node(ProposedNode {
        brain,
        name: TOPIC.to_owned(),
        kind: SITUATION.to_owned(),
        text: TOPIC_WORDS.to_owned(),
        phrasings: Vec::new(),
      }));
    }
    let mut said: HashSet<String> = standing.iter().map(|node| folded(&node.text)).collect();
    for (at, frame) in settled.into_iter().enumerate() {
      let Some(text) = clipped(&frame.text) else {
        continue;
      };
      if said.insert(folded(&text)) {
        lines.push(Line::Node(ProposedNode {
          brain,
          name: format!("s{}", at + 1),
          kind: SITUATION.to_owned(),
          text,
          phrasings: frame.phrasings.iter().filter_map(|one| clipped(one)).take(6).collect(),
        }));
      }
    }
    lines.push(Line::Framed { brain });
    self.journal.write(lines)
  }

  /// Every row not yet judged, asked twenty at a time; what an ask left unanswered is asked once more.
  async fn judge(
    &mut self,
    brain: i64,
    rows: &[Movable],
    names: &[(String, String)],
  ) -> Result<(), String> {
    let situations: Vec<ProposedNode> =
      self.journal.nodes(brain).filter(|node| node.kind == SITUATION).cloned().collect();
    let system = format!(
      "{ROWS}\n\nSituations:\n{}",
      situations
        .iter()
        .filter(|node| node.text != TOPIC_WORDS)
        .map(|node| format!("{}: {}", node.name, node.text))
        .collect::<Vec<_>>()
        .join("\n")
    );
    let mut matters = Matters::default();
    let standing = self.store.standing_nodes(brain).await.map_err(|why| why.to_string())?;
    let kept: Vec<ProposedNode> =
      self.journal.nodes(brain).filter(|node| node.kind == MATTER).cloned().collect();
    for node in standing.into_iter().filter(|node| node.kind == MATTER) {
      if !kept.iter().any(|one| one.name == node.name) {
        self.journal.write(vec![Line::Node(node.clone())])?;
        matters.add(self.store, node).await?;
      }
    }
    for node in kept {
      matters.add(self.store, node).await?;
    }

    for pass in 0..2 {
      let done: HashSet<i64> = self
        .journal
        .lines
        .iter()
        .filter_map(|line| match line {
          Line::Row(row) if row.brain == brain => Some(row.memory),
          _ => None,
        })
        .collect();
      let left: Vec<&Movable> = rows.iter().filter(|row| !done.contains(&row.id)).collect();
      if pass == 1 && !left.is_empty() {
        eprintln!("brain {brain}: {} rows asked again", left.len());
      }
      // A second asking is of smaller batches, so one row that breaks an answer takes few with it.
      let batches: Vec<&[&Movable]> = left.chunks(if pass == 0 { BATCH } else { BATCH / 4 }).collect();
      let mut judged = 0;
      for window in batches.chunks(self.concurrency()) {
        let asks: Vec<(String, HashMap<String, String>)> =
          window.iter().map(|batch| self.asked(batch, names, &matters)).collect();
        let answers: Vec<_> = futures_util::stream::iter(asks.iter().map(|(words, _)| {
          let model = &self.model;
          let system = &system;
          async move { model.ask::<Answered>(system, words).await }
        }))
        .buffered(window.len())
        .collect()
        .await;
        for ((batch, (_, people)), answer) in window.iter().zip(&asks).zip(answers) {
          match answer {
            Ok(answer) => self.keep(brain, batch, people, &situations, &mut matters, answer).await?,
            Err(why) => self.came.failures.push(format!("brain {brain}: rows: {why}")),
          }
          judged += batch.len();
        }
        eprintln!("brain {brain}: {judged}/{} rows asked, {} matters", left.len(), matters.nodes.len());
      }
    }
    let done: HashSet<i64> = self
      .journal
      .lines
      .iter()
      .filter_map(|line| match line {
        Line::Row(row) if row.brain == brain => Some(row.memory),
        _ => None,
      })
      .collect();
    self.came.unanswered += rows.iter().filter(|row| !done.contains(&row.id)).count();
    Ok(())
  }

  /// One ask's words, and the person each offered id stands for.
  fn asked(
    &self,
    batch: &[&Movable],
    names: &[(String, String)],
    matters: &Matters,
  ) -> (String, HashMap<String, String>) {
    let ids: Vec<i64> = batch.iter().map(|row| row.id).collect();
    let mut words = String::from("Offered matters:\n");
    for node in matters.offered(self.store, &ids) {
      words.push_str(&format!("{}: {}\n", node.name, node.text));
    }
    let mut people: HashMap<String, String> = HashMap::new();
    let mut rows = String::new();
    for row in batch {
      let said = format!("{} {}", row.text, row.condition.as_deref().unwrap_or_default());
      let mut offered = BTreeSet::new();
      for (key, name) in names {
        let has = row.subjects.iter().any(|(kind, k)| kind == "person" && k == key);
        if !has && name.chars().count() > 1 && naming::says(&said, name) {
          let at = people
            .iter()
            .find(|(_, k)| *k == key)
            .map(|(at, _)| at.clone())
            .unwrap_or_else(|| format!("p{}", people.len() + 1));
          people.insert(at.clone(), key.clone());
          offered.insert(format!("{at} ({name})"));
        }
      }
      let mut one = json!({ "id": row.id, "kind": row.kind, "memory": short(&row.text) });
      if let Some(condition) = &row.condition {
        one["needed_when"] = json!(short(condition));
      }
      if let Some(condition) = &row.ending_condition {
        one["ends_when"] = json!(short(condition));
      }
      let about: Vec<String> = row.subjects.iter().map(|(kind, key)| format!("{kind} {key}")).collect();
      if !about.is_empty() {
        one["about"] = json!(about);
      }
      if instruction(row) {
        one["instruction"] = json!(true);
      }
      if row.kind == SITUATION && !row.held {
        one["give_type"] = json!(true);
      }
      if !offered.is_empty() {
        one["offered_people"] = json!(offered);
      }
      rows.push_str(&one.to_string());
      rows.push('\n');
    }
    words.push_str(&format!("\nMemories:\n{rows}"));
    (words, people)
  }

  /// One answer kept: the new matters its kept rows name, and each row whose ids all stand.
  async fn keep(
    &mut self,
    brain: i64,
    batch: &[&Movable],
    people: &HashMap<String, String>,
    situations: &[ProposedNode],
    matters: &mut Matters,
    answer: Answered,
  ) -> Result<(), String> {
    let mut renamed: HashMap<String, String> = HashMap::new();
    let mut lines = Vec::new();
    let mut fresh = matters.nodes.len();
    for new in answer.new_matters {
      let Some(text) = clipped(&new.text) else {
        continue;
      };
      let node = ProposedNode {
        brain,
        name: format!("m{}", fresh + 1),
        kind: MATTER.to_owned(),
        text,
        phrasings: new.phrasings.iter().filter_map(|one| clipped(one)).take(5).collect(),
      };
      let words = words_of(&node);
      let vectors = self.store.embed_texts(&words).await?;
      match matters.saying(self.store, &words, &vectors) {
        Some(name) => {
          renamed.insert(new.id, name);
        }
        None => {
          renamed.insert(new.id, node.name.clone());
          lines.push(Line::Node(node.clone()));
          matters.nodes.push((node, vectors));
          fresh += 1;
        }
      }
    }
    let known: HashSet<&str> = matters.nodes.iter().map(|(node, _)| node.name.as_str()).collect();
    let framed: HashSet<&str> = situations.iter().map(|node| node.name.as_str()).collect();
    let topic = situations.iter().find(|node| node.text == TOPIC_WORDS).map(|node| node.name.as_str());
    let answered: Vec<Judged> =
      answer.rows.into_iter().filter_map(|value| serde_json::from_value(value).ok()).collect();
    let wishing = self.wishing(batch, &answered).await;
    let mut kept = HashSet::new();
    for mut judged in answered {
      if wishing.contains(&judged.id) {
        judged.kind = Some("rule".to_owned());
      }
      let Some(row) = batch.iter().find(|row| row.id == judged.id) else {
        continue;
      };
      let Some(mut line) = row_line(brain, row, judged, &renamed, &known, &framed, people) else {
        continue;
      };
      settle_waiting(row, &mut line, topic);
      if kept.insert(row.id) {
        if instruction(row) && line.situations.is_empty() && !line.always {
          self.came.unframed += 1;
        }
        self.came.rows += 1;
        lines.push(Line::Row(line));
      }
    }
    self.journal.write(lines)
  }

  /// Of the situation rows judged a state or a fact, those holding a standing wish, which count as rules: asked
  /// apart, the one ask over all of a row's nodes passing such a wish over among other things.
  async fn wishing(&mut self, batch: &[&Movable], answered: &[Judged]) -> HashSet<i64> {
    let asked: Vec<&Movable> = batch
      .iter()
      .copied()
      .filter(|row| row.kind == SITUATION && !row.held)
      .filter(|row| {
        answered
          .iter()
          .any(|one| one.id == row.id && matches!(one.kind.as_deref(), Some("state" | "fact")))
      })
      .collect();
    if asked.is_empty() {
      return HashSet::new();
    }
    let words: String = asked
      .iter()
      .map(|row| {
        let note: String = row.text.chars().take(WISH_SHOWN).collect();
        format!("{}\n", json!({ "id": row.id, "note": note }))
      })
      .collect();
    match self.model.ask::<Wishing>(WISH, &words).await {
      Ok(came) => came
        .standing
        .iter()
        .filter_map(|one| one.as_i64().or_else(|| one.as_str()?.trim().parse().ok()))
        .collect(),
      // Unanswered, each counts as holding one: a row that keeps its type loses no turn.
      Err(why) => {
        self.came.failures.push(format!("standing wishes: {why}"));
        asked.iter().map(|row| row.id).collect()
      }
    }
  }

  /// The close pairs asked about, and those judged the same gathered around one row each.
  async fn pair(&mut self, brain: i64, rows: &[Movable]) -> Result<(), String> {
    if self
      .journal
      .lines
      .iter()
      .any(|line| matches!(line, Line::Paired { brain: b } if *b == brain))
    {
      return Ok(());
    }
    let judged: HashSet<i64> = rows.iter().map(|row| row.id).collect();
    let mut compared: HashSet<(i64, i64)> = HashSet::new();
    let mut same: Vec<(i64, i64)> = Vec::new();
    for line in &self.journal.lines {
      if let Line::Compared {
        brain: b,
        pairs,
        same: alike,
      } = line
        && *b == brain
      {
        compared.extend(pairs);
        same.extend(alike);
      }
    }
    let all = self.store.mergeable_pairs(brain).await.map_err(|why| why.to_string())?;
    let held: HashMap<i64, &Movable> = all.iter().flat_map(|(a, b)| [(a.id, a), (b.id, b)]).collect();
    let pairs: Vec<&(Movable, Movable)> = all
      .iter()
      .filter(|(a, b)| {
        judged.contains(&a.id) && judged.contains(&b.id) && !compared.contains(&(a.id, b.id))
      })
      .collect();
    let batches: Vec<_> = pairs.chunks(BATCH).collect();
    for window in batches.chunks(self.concurrency()) {
      let asks = window.iter().map(|batch| {
        let words: String = batch
          .iter()
          .enumerate()
          .map(|(at, (a, b))| format!("{at}\nA: {}\nB: {}\n", short(&a.text), short(&b.text)))
          .collect();
        let model = &self.model;
        async move { model.ask::<Alike>(SAME, &words).await }
      });
      let answers: Vec<_> = futures_util::stream::iter(asks).buffered(window.len()).collect().await;
      for (batch, answer) in window.iter().zip(answers) {
        match answer {
          Ok(answer) => {
            let ids: Vec<(i64, i64)> = batch.iter().map(|(a, b)| (a.id, b.id)).collect();
            let alike: Vec<(i64, i64)> =
              answer.same.iter().filter_map(|at| ids.get(*at).copied()).collect();
            same.extend(&alike);
            self.journal.write(vec![Line::Compared {
              brain,
              pairs: ids,
              same: alike,
            }])?;
          }
          Err(why) => self.came.failures.push(format!("brain {brain}: pairs: {why}")),
        }
      }
    }
    self.came.pairs += pairs.len();
    let mut lines: Vec<Line> = gathered(&same, &held)
      .into_iter()
      .map(|(keep, members)| {
        self.came.merges += members.len();
        Line::Same(ProposedSame {
          brain,
          keep,
          memories: members.iter().filter_map(|id| Some((*id, held.get(id)?.was()))).collect(),
        })
      })
      .collect();
    lines.push(Line::Paired { brain });
    self.journal.write(lines)
  }
}

/// The rows judged the same, each group around the one kept: the longest of its first pair, another joining only
/// by a pair with it.
fn gathered(same: &[(i64, i64)], held: &HashMap<i64, &Movable>) -> BTreeMap<i64, Vec<i64>> {
  let mut groups: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
  let mut placed: HashSet<i64> = HashSet::new();
  for (a, b) in same {
    let (Some(first), Some(second)) = (held.get(a), held.get(b)) else {
      continue;
    };
    let (longer, shorter) = if first.text.len() >= second.text.len() { (*a, *b) } else { (*b, *a) };
    let (keep, other) = match (groups.contains_key(a), groups.contains_key(b)) {
      (true, false) => (*a, *b),
      (false, true) => (*b, *a),
      (false, false) => (longer, shorter),
      (true, true) => continue,
    };
    if placed.contains(&other) || !groups.contains_key(&keep) && placed.contains(&keep) {
      continue;
    }
    groups.entry(keep).or_insert_with(|| vec![keep]).push(other);
    placed.extend([keep, other]);
  }
  groups
}

/// A row's line from what the classifier said of it; none where it names a node or a person not offered.
fn row_line(
  brain: i64,
  row: &Movable,
  judged: Judged,
  renamed: &HashMap<String, String>,
  matters: &HashSet<&str>,
  situations: &HashSet<&str>,
  people: &HashMap<String, String>,
) -> Option<ProposedRow> {
  let framed = |names: Vec<String>| -> Option<Vec<String>> {
    let names: BTreeSet<String> = names.into_iter().collect();
    names
      .iter()
      .all(|name| situations.contains(name.as_str()))
      .then(|| names.into_iter().collect())
  };
  let about: BTreeSet<String> =
    judged.matters.iter().map(|name| renamed.get(name).unwrap_or(name).clone()).collect();
  if !about.iter().all(|name| matters.contains(name.as_str())) {
    return None;
  }
  let keys = judged
    .people
    .iter()
    // An id may come back with the name it was offered with.
    .map(|at| people.get(at.split_whitespace().next().unwrap_or_default()).cloned())
    .collect::<Option<BTreeSet<String>>>()?;
  let said = format!("{} {}", row.text, row.condition.as_deref().unwrap_or_default());
  let items: BTreeSet<String> = ITEM.captures_iter(&said).map(|found| found[1].to_owned()).collect();
  Some(ProposedRow {
    brain,
    memory: row.id,
    was: row.was(),
    situations: framed(judged.situations)?,
    matters: about.into_iter().collect(),
    ends: framed(judged.ends)?,
    always: judged.always && instruction(row),
    people: keys.into_iter().collect(),
    items: items.into_iter().collect(),
    kind: judged
      .kind
      .filter(|kind| row.kind == SITUATION && ["rule", "state", "fact"].contains(&kind.as_str())),
  })
}

/// An instruction, or a row saying when it is needed, given no situation: with a matter, tied to it under the
/// topic's situation; with none, left as it stands, since tied by less it could be left out where it was given
/// before. An older situation row judged a fact or a state that says no such time is no instruction.
fn settle_waiting(row: &Movable, line: &mut ProposedRow, topic: Option<&str>) {
  let recounted = !row.held && matches!(line.kind.as_deref(), Some("fact" | "state"));
  let bound = row.condition.is_some() || instruction(row) && !recounted;
  if !line.situations.is_empty() || line.always || !bound {
    return;
  }
  match topic {
    Some(topic) if !line.matters.is_empty() => line.situations.push(topic.to_owned()),
    _ => {
      line.matters.clear();
      line.ends.clear();
      line.kind = None;
    }
  }
}

/// What a run of `propose` was told.
#[derive(Clone, Debug)]
pub struct Run {
  pub brains: Vec<i64>,
  pub limit: Option<usize>,
  /// The person keys that are the agent itself, never offered as whom a memory is about.
  pub own: Vec<String>,
}

/// The proposal of the brains named written into the file, going on from where it stopped.
pub async fn propose(
  store: &Store,
  classifier: &ClassifierConfig,
  run: &Run,
  out: &Path,
) -> Result<Came, String> {
  let http = HttpClient::builder()
    .no_proxy()
    .timeout(PATIENCE)
    .build()
    .map_err(|why| format!("no HTTP client: {why}"))?;
  let mut proposer = Proposer {
    store,
    model: Model {
      http,
      config: classifier,
    },
    journal: Journal::open(out)?,
    came: Came::default(),
  };
  if !proposer.journal.lines.iter().any(|line| matches!(line, Line::Run { .. })) {
    let name = format!("nodes-{}", crate::store::now());
    proposer.journal.write(vec![Line::Run { run: name }])?;
  }
  for brain in &run.brains {
    let mut rows = store.movable(*brain, run.limit).await.map_err(|why| why.to_string())?;
    // A run gone on with reads the rows it read before, those applied since left out.
    rows.sort_by_key(|row| row.id);
    eprintln!("brain {brain}: {} rows", rows.len());
    if rows.is_empty() {
      continue;
    }
    if let Err(why) = proposer.brain(*brain, &rows, &run.own).await {
      proposer.came.failures.push(format!("brain {brain}: left unfinished: {why}"));
    }
  }
  let mut came = proposer.came;
  for line in &proposer.journal.lines {
    if let Line::Node(node) = line {
      if node.kind == SITUATION {
        came.situations += 1;
      } else {
        came.matters += 1;
      }
    }
  }
  Ok(came)
}
