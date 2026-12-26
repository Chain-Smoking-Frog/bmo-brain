//! A database of a test's own on the suite's server (`docs/tests.md`): the migrations run once per test binary
//! into a template, and each test is handed a copy of it, which the server makes in a fraction of the time a
//! migration takes, or a blank database where the test migrates its own. A database is dropped when its test is
//! done, and the test fails if it cannot be.

use std::str::FromStr;

use bmo_app_testing::postgres::{Databases, address_of, drop_apart, test_address};
use bmo_brain::store::MIGRATOR;
use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions, Connection, PgConnection};

static DATABASES: Databases = Databases::new("bmo_brain_test_tmpl_", "bmo_brain_test_copy_");

/// The options that open `database` on the suite's server.
pub fn options(database: &str) -> PgConnectOptions {
  PgConnectOptions::from_str(&test_address())
    .expect("the test server's address reads")
    .database(database)
    .disable_statement_logging()
}

/// A database of the test's own, dropped when the guard goes; the test fails if it cannot be.
pub struct Scratch {
  name: String,
}

impl Scratch {
  /// A copy of this binary's migrated, empty template.
  pub async fn copy() -> Scratch {
    let name = DATABASES
      .copy(|template| async move {
        let mut db = PgConnection::connect_with(&options(&template)).await.expect("the template answers");

        MIGRATOR.run(&mut db).await.expect("the template migrates");
        db.close().await.expect("the template's connection closes");
      })
      .await;

    Scratch { name }
  }

  /// A database with nothing in it, not even the migrations' record.
  pub async fn blank() -> Scratch {
    Scratch {
      name: DATABASES.blank().await,
    }
  }

  /// The options that open the database.
  pub fn options(&self) -> PgConnectOptions {
    options(&self.name)
  }

  /// The database's address, as a caller handed one opens it.
  pub fn address(&self) -> String {
    address_of(&self.name)
  }

  /// A connection to the database.
  pub async fn connect(&self) -> PgConnection {
    PgConnection::connect_with(&self.options()).await.expect("the database answers")
  }
}

impl Drop for Scratch {
  fn drop(&mut self) {
    if let Err(error) = drop_apart(std::mem::take(&mut self.name), None)
      && !std::thread::panicking()
    {
      panic!("the scratch database is dropped: {error}");
    }
  }
}
