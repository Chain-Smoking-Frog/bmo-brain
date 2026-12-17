//! A fixed row (docs/design.md, 「Versions」): no version, merge, status move, learning or brain file's row of
//! its key changes or closes it, and no turn's words end it, while it is still handed out, confirmed and
//! approved.

use crate::support;

use bmo_brain_client::{
  BrainClient, BrainKind, ClientFailure, Confirmations, ExportQuery, Learning, MemoriesQuery, Memory,
  MemoryMerge, MemoryMove, MemoryStatus, MemoryVersion, NewBrain, NewMemory, RecallAsk, Source, Standing,
};
use support::{Served, labels, refused};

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

async fn brain(client: &BrainClient, kind: BrainKind, account: &str, agent: &str) -> i64 {
  client
    .brain_add(&NewBrain {
      account_key: account.to_owned(),
      agent_key: agent.to_owned(),
      name: None,
      kind: Some(kind),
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
async fn a_turns_words_end_no_fixed_row_and_a_confirmation_is_recorded_on_it() {
  let served = Served::new().await;
  let client = &served.client;
  let brain = brain(client, BrainKind::Agent, "account-a", "agent-a").await;
  let ending = |fixed| NewMemory {
    release_condition: Some("orchard fence painted".to_owned()),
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
      },
    )
    .await
    .unwrap();
  assert_eq!(turn.released, [loose.id]);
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
}
