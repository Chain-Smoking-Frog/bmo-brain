//! A person who writes under several keys (docs/boundary-api.md, 「Joining a person's keys」): every brain that
//! knows one of them holds one subject, found by each, a second call changes nothing, and a brain that knows none
//! is left as it was.

use crate::support;

use bmo_brain_client::{
  BrainClient, BrainKind, Declaration, DeclaredMemory, EventsQuery, JoinedRows, Learning, MemoriesQuery,
  MemoryStatus, NewBrain, NewMemory, NewSubject, PeopleQuery, PersonJoin, RecallAsk, SimilarAsk, Source,
  Standing, SubjectKey, SubjectsQuery,
};
use support::{CONSOLE_TOKEN, Served, brain_for, refused};

fn joining(keys: &[&str]) -> PersonJoin {
  PersonJoin {
    keys: keys.iter().map(|key| (*key).to_owned()).collect(),
  }
}

fn person(key: &str) -> SubjectKey {
  SubjectKey {
    kind: "person".to_owned(),
    key: key.to_owned(),
  }
}

/// A learning of the writer's own word, about nobody yet.
fn learned(text: &str) -> Learning {
  Learning {
    kind: "fact".to_owned(),
    text: text.to_owned(),
    subjects: vec![],
    importance: None,
    source: Source::Own,
    confirms: vec![],
    strengthens: None,
    replaces: vec![],
    grounds: vec![],
    concepts: vec![],
    valid_from: None,
    schedule: None,
    situations: vec![],
    matters: vec![],
    ends: vec![],
    key: None,
    layer_id: None,
    actor_name: "writer-a".to_owned(),
    labels: Default::default(),
    internal_only: None,
    shared: None,
    locked: None,
    standing: None,
    fixed: None,
    session_key: None,
    probe: None,
  }
}

async fn brain(served: &Served, agent: &str) -> i64 {
  let body = NewBrain {
    account_key: "account-a".to_owned(),
    agent_key: agent.to_owned(),
    name: None,
    kind: Some(BrainKind::Agent),
    listed: None,
  };
  served.client.brain_add(&body).await.unwrap().id
}

async fn remember(served: &Served, brain_id: i64, text: &str, keys: &[&str]) -> i64 {
  let body = NewMemory {
    kind: "fact".to_owned(),
    text: text.to_owned(),
    subjects: keys.iter().map(|key| person(key)).collect(),
    actor_name: "writer-a".to_owned(),
    ..Default::default()
  };
  served.client.memory_add(brain_id, &body).await.unwrap().id
}

/// The subjects a brain lists under one key, each by its own key and description.
async fn under(served: &Served, brain_id: i64, key: &str) -> Vec<(i64, String, String)> {
  let query = SubjectsQuery {
    kind: Some("person".to_owned()),
    key: Some(key.to_owned()),
    ..Default::default()
  };
  let page = served.client.subjects(brain_id, &query).await.unwrap();
  page
    .items
    .into_iter()
    .map(|subject| (subject.id, subject.key, subject.description))
    .collect()
}

async fn about(served: &Served, brain_id: i64, subject_id: i64) -> Vec<i64> {
  let query = MemoriesQuery {
    subject_id: Some(subject_id),
    ..Default::default()
  };
  let mut ids: Vec<i64> = served
    .client
    .memories(brain_id, &query)
    .await
    .unwrap()
    .items
    .into_iter()
    .map(|memory| memory.id)
    .collect();
  ids.sort_unstable();
  ids
}

async fn changed(served: &Served) -> usize {
  let events = served.client.events(&EventsQuery::default()).await.unwrap().items;
  events.into_iter().filter(|event| event.kind == "subject.changed").count()
}

#[tokio::test]
async fn a_join_makes_one_person_of_two_and_is_the_same_again() {
  let served = Served::new().await;
  let both = brain(&served, "agent-a").await;
  let one = brain(&served, "agent-b").await;
  let neither = brain(&served, "agent-c").await;
  let under_first = remember(&served, both, "Of the first.", &["100"]).await;
  let described = NewSubject {
    kind: "person".to_owned(),
    key: "200".to_owned(),
    description: "A writer.".to_owned(),
  };
  served.client.subject_add(both, &described).await.unwrap();
  let under_second = remember(&served, both, "Of the second.", &["200"]).await;
  let of_both = remember(&served, both, "Of the two.", &["100", "200"]).await;
  let alone = remember(&served, one, "Of the second alone.", &["200"]).await;
  remember(&served, neither, "Of another.", &["300"]).await;
  let told = changed(&served).await;

  let joined = served.client.person_join(&joining(&["100", "200"])).await.unwrap().joined;
  assert_eq!(
    joined,
    JoinedRows {
      subjects: 1,
      subject_links: 2,
      keys: 2
    }
  );
  assert_eq!(changed(&served).await, told + 2);
  let found = under(&served, both, "100").await;
  assert_eq!(under(&served, both, "200").await, found);
  assert_eq!(found, vec![(found[0].0, "100".to_owned(), "A writer.".to_owned())]);
  assert_eq!(about(&served, both, found[0].0).await, vec![under_first, under_second, of_both]);
  let words = SubjectsQuery {
    q: Some("200".to_owned()),
    ..Default::default()
  };
  let searched = served.client.subjects(both, &words).await.unwrap().items;
  assert_eq!(searched.into_iter().map(|subject| subject.id).collect::<Vec<_>>(), vec![found[0].0]);
  // A brain that knew one key alone keeps its subject, found by the other too.
  let kept = under(&served, one, "100").await;
  assert_eq!(under(&served, one, "200").await, kept);
  assert_eq!(kept[0].1, "200");
  assert_eq!(about(&served, one, kept[0].0).await, vec![alone]);
  assert!(under(&served, neither, "100").await.is_empty());
  assert!(under(&served, neither, "200").await.is_empty());

  let again = served.client.person_join(&joining(&["100", "200"])).await.unwrap().joined;
  assert_eq!(again, JoinedRows::default());
  assert_eq!(changed(&served).await, told + 2);
}

#[tokio::test]
async fn the_key_of_a_merged_subject_still_finds_the_person_where_the_join_does_not_name_it() {
  let served = Served::new().await;
  let id = brain(&served, "agent-a").await;
  remember(&served, id, "Of the first.", &["100"]).await;
  served.client.person_join(&joining(&["100", "200"])).await.unwrap();
  let third = remember(&served, id, "Of the third.", &["300"]).await;

  // "200" moves with the merged subject, so its own key is the one newly recorded.
  let joined = served.client.person_join(&joining(&["300", "200"])).await.unwrap().joined;
  assert_eq!((joined.subjects, joined.keys), (1, 1));
  let found = under(&served, id, "300").await;
  assert_eq!(found[0].1, "300");
  for key in ["100", "200"] {
    assert_eq!(under(&served, id, key).await, found);
  }
  assert!(about(&served, id, found[0].0).await.contains(&third));
}

#[tokio::test]
async fn a_learning_a_recall_and_a_likeness_under_either_key_reach_the_one_person() {
  let served = Served::new().await;
  let id = brain(&served, "agent-a").await;
  let first = remember(&served, id, "Keeps a garden of roses.", &["100"]).await;
  served.client.person_join(&joining(&["100", "200"])).await.unwrap();
  let subject = under(&served, id, "100").await[0].0;

  let learning = Learning {
    subjects: vec![person("200")],
    ..learned("Waters the orchids at dawn.")
  };
  let written = served.client.learn(id, &learning).await.unwrap().written.unwrap();
  assert_eq!(written.subjects.iter().map(|linked| linked.id).collect::<Vec<_>>(), vec![subject]);
  assert_eq!(under(&served, id, "200").await.len(), 1);

  let ask = RecallAsk {
    speakers: vec![person("200")],
    words: "hello".to_owned(),
    ..Default::default()
  };
  let handed: Vec<i64> = served
    .client
    .recall(id, &ask)
    .await
    .unwrap()
    .chosen
    .into_iter()
    .map(|choice| choice.memory_id)
    .collect();
  assert!(handed.contains(&first) && handed.contains(&written.id), "{handed:?}");

  let ask = SimilarAsk {
    text: "Something else entirely.".to_owned(),
    subjects: vec![person("200")],
    limit: None,
    as_of: None,
  };
  let likes: Vec<i64> = served
    .client
    .similar(id, &ask)
    .await
    .unwrap()
    .memories
    .into_iter()
    .map(|memory| memory.id)
    .collect();
  assert!(likes.contains(&first), "{likes:?}");
}

#[tokio::test]
async fn an_org_brain_takes_a_persons_word_under_two_of_their_keys_as_their_own() {
  let served = Served::new().await;
  let body = NewBrain {
    account_key: "company-a".to_owned(),
    agent_key: "unit-a".to_owned(),
    name: None,
    kind: Some(BrainKind::Org),
    listed: None,
  };
  let unit = served.client.brain_add(&body).await.unwrap().id;
  let first = NewMemory {
    kind: "fact".to_owned(),
    text: "Sits by the window.".to_owned(),
    subjects: vec![person("100")],
    actor_name: "writer-a".to_owned(),
    shared: Some(true),
    standing: Some(Standing::Head),
    ..Default::default()
  };
  served.client.memory_add(unit, &first).await.unwrap();
  served.client.person_join(&joining(&["100", "200"])).await.unwrap();

  let learning = Learning {
    subjects: vec![person("100"), person("200")],
    shared: Some(true),
    standing: Some(Standing::Person),
    ..learned("Prefers mail to calls.")
  };
  let written = served.client.learn(unit, &learning).await.unwrap().written.unwrap();
  assert_eq!((written.kind.as_str(), written.status), ("fact", MemoryStatus::Active));
}

#[tokio::test]
async fn a_declared_row_about_a_joined_key_stands_as_declared() {
  let served = Served::new().await;
  let id = brain(&served, "agent-a").await;
  remember(&served, id, "Of the first.", &["100"]).await;
  remember(&served, id, "Of the second.", &["200"]).await;
  let declaration = Declaration {
    held_by: "unit-a".to_owned(),
    memories: vec![DeclaredMemory {
      key: "unit-a.line".to_owned(),
      kind: "tip".to_owned(),
      text: "Greet them.".to_owned(),
      subjects: vec![person("200")],
      ..Default::default()
    }],
    within: None,
  };
  served.client.declare(&declaration).await.unwrap();
  served.client.person_join(&joining(&["100", "200"])).await.unwrap();

  let again = served.client.declare(&declaration).await.unwrap();
  assert_eq!((again.written, again.closed), (0, 0));
}

#[tokio::test]
async fn a_join_of_one_key_of_a_key_twice_or_by_the_console_is_refused() {
  let served = Served::new().await;
  let bad = (400, "bad-request".to_owned());
  assert_eq!(refused(served.client.person_join(&joining(&["100"])).await), bad);
  assert_eq!(refused(served.client.person_join(&joining(&["100", "100"])).await), bad);
  assert_eq!(refused(served.client.person_join(&joining(&["100", " "])).await), bad);
  let many: Vec<String> = (0..51).map(|key| key.to_string()).collect();
  assert_eq!(refused(served.client.person_join(&PersonJoin { keys: many }).await), bad);
  let console = served.with_token(CONSOLE_TOKEN);
  assert_eq!(refused(console.person_join(&joining(&["100", "200"])).await).0, 403);
}

/// A live row of one type about these subjects.
async fn noted(client: &BrainClient, brain: i64, kind: &str, text: &str, subjects: &[SubjectKey]) -> i64 {
  let memory = NewMemory {
    kind: kind.to_owned(),
    text: text.to_owned(),
    actor_name: "writer-a".to_owned(),
    subjects: subjects.to_vec(),
    ..Default::default()
  };
  client.memory_add(brain, &memory).await.unwrap().id
}

/// Each person of the reading as their key, the names they are called by and the ids of their lines.
async fn addressed(
  client: &BrainClient,
  brain: i64,
  room: Option<&str>,
) -> Vec<(String, Vec<String>, Vec<i64>)> {
  let asked = PeopleQuery {
    room: room.map(str::to_owned),
  };
  let people = client.people(brain, &asked).await.unwrap();
  people
    .into_iter()
    .map(|person| (person.key, person.names, person.lines.iter().map(|line| line.id).collect()))
    .collect()
}

fn entry(key: &str, names: &[&str], lines: &[i64]) -> (String, Vec<String>, Vec<i64>) {
  (key.to_owned(), names.iter().map(|name| (*name).to_owned()).collect(), lines.to_vec())
}

#[tokio::test]
async fn the_people_of_a_room_are_read_by_every_name_with_no_row_of_another_room_and_without_the_agent() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain_for(client, "agent-a").await;
  let [first, second, third, agent, fourth] = ["1", "2", "3", "4", "5"].map(person);
  let elsewhere = SubjectKey {
    kind: "room".to_owned(),
    key: "9".to_owned(),
  };

  noted(client, brain, "name", "김 가람", std::slice::from_ref(&first)).await;
  let styled =
    noted(client, brain, "name", "Call them '보리 누나', casually.", std::slice::from_ref(&first)).await;
  let bound = [third.clone(), elsewhere.clone()];
  let hidden = noted(client, brain, "name", "In this room they are \"대장님\".", &bound).await;
  noted(client, brain, "fact", "Keeps bees.", &bound).await;
  noted(client, brain, "name", "보리", std::slice::from_ref(&second)).await;
  noted(client, brain, "name", "보리 🌱 / Tester", std::slice::from_ref(&third)).await;
  noted(client, brain, "name", "agent-a", std::slice::from_ref(&agent)).await;
  noted(client, brain, "name", "Answers to \"마루\".", std::slice::from_ref(&agent)).await;

  // A given name that ends as an honorific does.
  noted(client, brain, "name", "김다형", std::slice::from_ref(&fourth)).await;

  // The name the two persons share is answered for both.
  let styled_person = entry("1", &["보리 누나", "보리", "김 가람", "가람"], &[styled]);
  let full = entry("5", &["김다형", "김다", "다형"], &[]);
  let outside = vec![
    styled_person.clone(),
    entry("3", &["보리"], &[]),
    entry("2", &["보리"], &[]),
    full.clone(),
  ];
  assert_eq!(addressed(client, brain, None).await, outside);
  assert_eq!(addressed(client, brain, Some("7")).await, outside, "a room never written to");

  // Of two lines equally important, the one about whom more is known leads.
  let there = vec![
    entry("3", &["보리", "대장님", "대장"], &[hidden]),
    styled_person,
    entry("2", &["보리"], &[]),
    full,
  ];
  assert_eq!(addressed(client, brain, Some("9")).await, there);

  assert_eq!(refused(client.people(brain + 100, &PeopleQuery::default()).await).0, 404);
}
