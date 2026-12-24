//! A fixed row (docs/design.md, 「Versions」): no version, merge, status move, learning or brain file's row of
//! its key changes or closes it, and no turn's words end it, while it is still handed out, confirmed and
//! approved. Any writer fixes a live row and the console's caller alone lifts the fix; a brain file carries it.

use crate::support;

use bmo_brain_client::{
  BrainClient, BrainKind, ClientFailure, Confirmations, Declaration, DeclaredMemory, ExportQuery, Learning,
  MemoriesQuery, Memory, MemoryFix, MemoryMerge, MemoryMove, MemoryStatus, MemoryVersion, NewBrain,
  NewMemory, RecallAsk, Source, Standing,
};
use support::{Account, CONSOLE_TOKEN, Served, labels, refused};

fn memory(text: &str) -> NewMemory {
  NewMemory {
    kind: "fact".to_owned(),
    text: text.to_owned(),
    actor_name: "writer-a".to_owned(),
    ..NewMemory::default()
  }
}

fn fixed_memory(text: &str) -> NewMemory {
  NewMemory {
    fixed: Some(true),
    ..memory(text)
  }
}

fn learning(text: &str) -> Learning {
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
    recall_condition: None,
    release_condition: None,
    schedule: None,
    situations: vec![],
    matters: vec![],
    ends: vec![],
    session_key: None,
    probe: None,
    key: None,
    layer_id: None,
    actor_name: "writer-a".to_owned(),
    labels: labels(&[]),
    locked: None,
    internal_only: None,
    shared: None,
    standing: None,
    fixed: None,
  }
}

fn version(text: &str) -> MemoryVersion {
  MemoryVersion {
    text: Some(text.to_owned()),
    actor_name: "writer-a".to_owned(),
    ..MemoryVersion::default()
  }
}

fn moved_to(status: MemoryStatus, text: Option<&str>) -> MemoryMove {
  MemoryMove {
    status,
    at: None,
    actor_name: "writer-a".to_owned(),
    reason: None,
    text: text.map(str::to_owned),
    standing: None,
  }
}

fn by(standing: Option<Standing>) -> MemoryFix {
  MemoryFix {
    actor_name: "writer-a".to_owned(),
    standing,
  }
}

/// A client calling as the console relays an administrator's screen: the console's token and the role.
fn console(served: &Served) -> BrainClient {
  let mut headers = reqwest::header::HeaderMap::new();
  headers.insert("Owner-Role", reqwest::header::HeaderValue::from_static("administrator"));
  let http = reqwest::Client::builder().default_headers(headers).build().unwrap();
  served.with_token(CONSOLE_TOKEN).with_http(http)
}

async fn marked(served: &Served) -> usize {
  served.event_kinds().await.iter().filter(|kind| *kind == "memory.marked").count()
}

async fn brain(client: &BrainClient, kind: BrainKind, account: &str, agent: &str) -> i64 {
  client
    .brain_add(&NewBrain {
      account_key: account.to_owned(),
      agent_key: agent.to_owned(),
      name: None,
      kind: Some(kind),
      listed: None,
    })
    .await
    .unwrap()
    .id
}

async fn every_row(client: &BrainClient, brain_id: i64) -> Vec<Memory> {
  client
    .memories(
      brain_id,
      &MemoriesQuery {
        record: Some(false),
        ..MemoriesQuery::default()
      },
    )
    .await
    .unwrap()
    .items
}

fn refusal_of<T: std::fmt::Debug>(answer: bmo_brain_client::Answer<T>) -> String {
  match answer {
    Err(ClientFailure::Answered {
      status: 409,
      answer: Some(answer),
    }) => {
      assert_eq!(answer.code, "conflict");
      answer.error
    }
    other => panic!("a conflict was due, and the call came to {other:?}"),
  }
}

#[tokio::test]
async fn no_write_changes_or_closes_a_fixed_row() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  let kept = client.memory_add(brain, &fixed_memory("The gate stays shut.")).await.unwrap();
  let loose = client.memory_add(brain, &memory("The gate is often shut.")).await.unwrap();
  assert!(kept.fixed);
  assert!(!loose.fixed);

  let answers = [
    refusal_of(client.memory_version(brain, kept.id, &version("The gate is open.")).await),
    refusal_of(
      client
        .memory_merge(
          brain,
          &MemoryMerge {
            memory_ids: vec![loose.id, kept.id],
            kind: "fact".to_owned(),
            text: "merged".to_owned(),
            actor_name: "writer-a".to_owned(),
            ..MemoryMerge::default()
          },
        )
        .await,
    ),
    refusal_of(client.memory_move(brain, kept.id, &moved_to(MemoryStatus::Invalidated, None)).await),
    refusal_of(
      client
        .memory_move(brain, kept.id, &moved_to(MemoryStatus::Done, Some("It ended.")))
        .await,
    ),
    refusal_of(
      client
        .memory_move(brain, kept.id, &moved_to(MemoryStatus::Retracted, Some("Not so.")))
        .await,
    ),
    refusal_of(
      client
        .learn(
          brain,
          &Learning {
            strengthens: Some(kept.id),
            ..learning("The gate stays shut at night.")
          },
        )
        .await,
    ),
    refusal_of(
      client
        .learn(
          brain,
          &Learning {
            replaces: vec![loose.id, kept.id],
            ..learning("The gate is open.")
          },
        )
        .await,
    ),
    refusal_of(
      client
        .learn(
          brain,
          &Learning {
            source: Source::Inferred,
            replaces: vec![kept.id],
            ..learning("The gate is open.")
          },
        )
        .await,
    ),
    refusal_of(
      client
        .learn(
          brain,
          &Learning {
            source: Source::Told,
            replaces: vec![kept.id],
            ..learning("The gate is open.")
          },
        )
        .await,
    ),
  ];
  for answer in answers {
    assert!(answer.contains(&format!("Memory {} is fixed", kept.id)), "{answer}");
    assert!(answer.contains("in the console"), "{answer}");
  }

  // Each refused write left nothing behind: the two rows, both still active and as written.
  let rows = every_row(client, brain).await;
  assert_eq!(rows.len(), 2, "{rows:?}");
  for row in rows {
    assert_eq!(row.status, MemoryStatus::Active, "{row:?}");
  }
  assert_eq!(client.memory(brain, kept.id).await.unwrap().text, "The gate stays shut.");
}

#[tokio::test]
async fn a_members_proposal_replaces_no_fixed_row() {
  let served = Served::new().await;
  let client = &served.client;
  let unit = brain(client, BrainKind::Org, "company-a", "unit-a").await;
  let kept = NewMemory {
    standing: Some(Standing::Head),
    ..fixed_memory("Badges are worn.")
  };
  let kept = client.memory_add(unit, &kept).await.unwrap();

  let proposal = Learning {
    standing: Some(Standing::Member),
    replaces: vec![kept.id],
    ..learning("Badges are optional.")
  };
  let answer = refusal_of(client.learn(unit, &proposal).await);
  assert!(answer.contains(&format!("Memory {} is fixed", kept.id)), "{answer}");
  assert_eq!(every_row(client, unit).await.len(), 1);
}

#[tokio::test]
async fn a_turns_words_end_no_row_and_a_confirmation_is_recorded_on_it() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  let ending = |fixed| NewMemory {
    release_condition: Some("orchard fence painted".to_owned()),
    schedule: None,
    fixed: Some(fixed),
    ..memory("Paint the orchard fence.")
  };
  let kept = client.memory_add(brain, &ending(true)).await.unwrap();
  let loose = client.memory_add(brain, &ending(false)).await.unwrap();

  let turn = client
    .recall(
      brain,
      &RecallAsk {
        room: None,
        speakers: vec![],
        words: "orchard fence painted".to_owned(),
        subjects: vec![],
        concepts: vec![],
        session_key: None,
        session_opened_at: None,
        budget_tokens: None,
        record: Some(false),
        step: None,
        only: None,
        explain: None,
        moment: None,
      },
    )
    .await
    .unwrap();
  assert_eq!(client.memory(brain, loose.id).await.unwrap().status, MemoryStatus::Active);
  assert!(turn.chosen.iter().any(|choice| choice.memory_id == kept.id), "{:?}", turn.chosen);
  assert_eq!(client.memory(brain, kept.id).await.unwrap().status, MemoryStatus::Active);

  client
    .confirmations_record(
      brain,
      &Confirmations {
        memory_ids: vec![kept.id],
        actor_name: "writer-a".to_owned(),
        at: Some(5),
      },
    )
    .await
    .unwrap();
  assert_eq!(client.memory(brain, kept.id).await.unwrap().last_confirmed_at, Some(5));
}

#[tokio::test]
async fn a_fixed_proposal_is_approved_and_moves_no_other_way() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  let proposal = NewMemory {
    status: Some(MemoryStatus::Pending),
    ..fixed_memory("Guests sign in.")
  };
  let proposal = client.memory_add(brain, &proposal).await.unwrap();
  refusal_of(client.memory_move(brain, proposal.id, &moved_to(MemoryStatus::Invalidated, None)).await);

  let approved = client
    .memory_move(brain, proposal.id, &moved_to(MemoryStatus::Active, None))
    .await
    .unwrap();
  assert_eq!((approved.status, approved.fixed), (MemoryStatus::Active, true));
  refusal_of(client.memory_move(brain, proposal.id, &moved_to(MemoryStatus::Done, None)).await);
}

#[tokio::test]
async fn a_learning_fixes_the_row_it_writes_and_an_earlier_one_is_written_behind_it() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  let written = client
    .learn(
      brain,
      &Learning {
        fixed: Some(true),
        ..learning("No fires indoors.")
      },
    )
    .await
    .unwrap()
    .written
    .unwrap();
  assert!(written.fixed);

  let loose = client.memory_add(brain, &memory("Doors close.")).await.unwrap();
  let fuller = client
    .learn(
      brain,
      &Learning {
        strengthens: Some(loose.id),
        fixed: Some(true),
        ..learning("Doors close behind you.")
      },
    )
    .await
    .unwrap()
    .written
    .unwrap();
  assert!(fuller.fixed);
  assert!(!client.memory(brain, loose.id).await.unwrap().fixed);

  // What began before the fixed row closes nothing: it is written behind it, and the fixed row stands.
  let older = client
    .learn(
      brain,
      &Learning {
        replaces: vec![written.id],
        valid_from: Some(written.valid_from - 1),
        ..learning("Fires were allowed indoors.")
      },
    )
    .await
    .unwrap()
    .written
    .unwrap();
  assert_eq!((older.status, older.superseded_by), (MemoryStatus::Superseded, Some(written.id)));
  assert_eq!(client.memory(brain, written.id).await.unwrap().status, MemoryStatus::Active);
}

#[tokio::test]
async fn a_brain_files_row_of_a_fixed_rows_key_is_refused() {
  let served = Served::new().await;
  let client = &served.client;
  let source = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  let target = brain(client, BrainKind::Agent, "account-a", "agent-b").await;
  let keyed = |text: &str| NewMemory {
    key: Some("rules:gate".to_owned()),
    ..memory(text)
  };
  client.memory_add(source, &keyed("The gate is open.")).await.unwrap();
  client.memory_add(source, &memory("A row of no key.")).await.unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();
  let kept = NewMemory {
    fixed: Some(true),
    ..keyed("The gate stays shut.")
  };
  let kept = client.memory_add(target, &kept).await.unwrap();

  let answer = refusal_of(client.inject(target, file).await);
  assert!(answer.contains(&format!("Memory {} is fixed", kept.id)), "{answer}");
  let rows = every_row(client, target).await;
  assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), [kept.id]);
  assert_eq!(rows[0].text, "The gate stays shut.");
}

#[tokio::test]
async fn an_org_brain_takes_a_fix_from_a_head_alone() {
  let served = Served::new().await;
  let client = &served.client;
  let unit = brain(client, BrainKind::Org, "company-a", "unit-a").await;
  let asked = |standing| NewMemory {
    standing: Some(standing),
    ..fixed_memory("Badges are worn.")
  };
  let member = client.memory_add(unit, &asked(Standing::Member)).await;
  assert_eq!(refused(member), (403, "forbidden".to_owned()));
  assert!(client.memory_add(unit, &asked(Standing::Head)).await.unwrap().fixed);

  let loose = NewMemory {
    standing: Some(Standing::Head),
    ..memory("Lights go out.")
  };
  let loose = client.memory_add(unit, &loose).await.unwrap();
  let member = client.memory_fix(unit, loose.id, &by(Some(Standing::Member))).await;
  assert_eq!(refused(member), (403, "forbidden".to_owned()));
  assert!(client.memory_fix(unit, loose.id, &by(Some(Standing::Head))).await.unwrap().fixed);
}

#[tokio::test]
async fn any_writer_fixes_a_row_where_it_stands_and_the_consoles_caller_alone_lifts_the_fix() {
  let account = Account::new().await;
  let served = Served::keyed(&account.address).await;
  let client = &served.client;
  let brain = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  account.knows("key-a", "unit-a", &[&format!("editor brain/brain:{brain}")]);
  let key = served.with_token("key-a");
  let row = client.memory_add(brain, &memory("The gate stays shut.")).await.unwrap();

  let fixed = key.memory_fix(brain, row.id, &by(None)).await.unwrap();
  assert_eq!((fixed.id, fixed.fixed), (row.id, true));
  // A fix already standing is answered as it stands, by the service's token and the console's alike.
  assert!(client.memory_fix(brain, row.id, &by(None)).await.unwrap().fixed);
  assert!(console(&served).memory_fix(brain, row.id, &by(None)).await.unwrap().fixed);
  assert_eq!(marked(&served).await, 1);
  refusal_of(client.memory_version(brain, row.id, &version("The gate is open.")).await);

  let forbidden = (403, "forbidden".to_owned());
  assert_eq!(refused(client.memory_unfix(brain, row.id).await), forbidden);
  assert_eq!(refused(key.memory_unfix(brain, row.id).await), forbidden);
  assert_eq!(refused(served.with_token(CONSOLE_TOKEN).memory_unfix(brain, row.id).await), forbidden);
  assert!(client.memory(brain, row.id).await.unwrap().fixed);

  let freed = console(&served).memory_unfix(brain, row.id).await.unwrap();
  assert_eq!((freed.id, freed.fixed), (row.id, false));
  assert_eq!(marked(&served).await, 2);

  // The console relays the screen under its own key, which holds the console bundle as no tool's key does.
  account.knows("key-web", "web", &["viewer brain/console:bundle"]);
  client.memory_fix(brain, row.id, &by(None)).await.unwrap();
  assert!(!served.with_token("key-web").memory_unfix(brain, row.id).await.unwrap().fixed);
  assert_eq!(every_row(client, brain).await.len(), 1);
  client.memory_version(brain, row.id, &version("The gate is open.")).await.unwrap();
}

#[tokio::test]
async fn a_closed_row_and_a_held_row_take_no_fix() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  let closed = client.memory_add(brain, &memory("Water the plants.")).await.unwrap();
  client.memory_move(brain, closed.id, &moved_to(MemoryStatus::Done, None)).await.unwrap();
  let answer = refusal_of(client.memory_fix(brain, closed.id, &by(None)).await);
  assert!(answer.contains("is done"), "{answer}");
  refusal_of(console(&served).memory_unfix(brain, closed.id).await);

  client
    .declare(&Declaration {
      within: None,
      held_by: "holder-a".to_owned(),
      memories: vec![DeclaredMemory {
        key: "when".to_owned(),
        kind: "tip".to_owned(),
        text: "Use it so.".to_owned(),
        ..DeclaredMemory::default()
      }],
    })
    .await
    .unwrap();
  let held = every_row(client, brain).await.into_iter().find(|row| row.held_by.is_some()).unwrap();
  let answer = refusal_of(client.memory_fix(brain, held.id, &by(None)).await);
  assert!(answer.contains("holder-a"), "{answer}");
}

#[tokio::test]
async fn a_brain_file_carries_a_fix_and_a_file_of_an_older_shape_reads_unfixed() {
  let served = Served::new().await;
  let client = &served.client;
  let source = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  let keyed = |text: &str| NewMemory {
    key: Some("rules:gate".to_owned()),
    ..memory(text)
  };
  let kept = NewMemory {
    fixed: Some(true),
    ..keyed("The gate stays shut.")
  };
  client.memory_add(source, &kept).await.unwrap();
  client.memory_add(source, &memory("A row of no fix.")).await.unwrap();
  let file = client.export(source, &ExportQuery::default()).await.unwrap();

  let empty = brain(client, BrainKind::Agent, "account-a", "agent-b").await;
  client.inject(empty, file.clone()).await.unwrap();
  let fixes = |rows: Vec<Memory>| rows.into_iter().map(|row| (row.text, row.fixed)).collect::<Vec<_>>();
  assert_eq!(
    fixes(every_row(client, empty).await),
    [("The gate stays shut.".to_owned(), true), ("A row of no fix.".to_owned(), false)]
  );

  // Over a live row of the same words and no fix, the file's fixed row is a version of its own.
  let same = brain(client, BrainKind::Agent, "account-a", "agent-c").await;
  let loose = client.memory_add(same, &keyed("The gate stays shut.")).await.unwrap();
  assert_eq!(client.inject(same, file.clone()).await.unwrap().memories_superseded, 1);
  let rows = every_row(client, same).await;
  let live = rows.iter().find(|row| row.status == MemoryStatus::Active && row.key.is_some()).unwrap();
  assert!(live.fixed && live.supersedes == [loose.id], "{live:?}");

  let older = brain(client, BrainKind::Agent, "account-a", "agent-d").await;
  client.inject(older, of_shape_five(&file)).await.unwrap();
  assert!(every_row(client, older).await.iter().all(|row| !row.fixed));
}

/// The file as a shape-5 brain wrote it: no `fixed` column.
fn of_shape_five(file: &[u8]) -> Vec<u8> {
  let path = std::env::temp_dir().join(format!("brain-shape-five-{}.sqlite", std::process::id()));
  std::fs::write(&path, file).unwrap();
  let database = rusqlite::Connection::open(&path).unwrap();
  database
    .execute_batch("ALTER TABLE memories DROP COLUMN fixed; UPDATE brain_file SET shape = 5;")
    .unwrap();
  database.close().unwrap();
  let older = std::fs::read(&path).unwrap();
  std::fs::remove_file(&path).unwrap();
  older
}
